// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Small outbound HTTP/1.1 client (AI endpoints, web search): one request per
//! connection, http or https (system-independent Mozilla roots), JSON in and out.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use serde_json::Value as J;

/// Largest answer read (a chat answer or search results are far smaller).
const MAX_BODY: usize = 8 * 1024 * 1024;

struct Target {
    tls: bool,
    host: String,
    port: u16,
    /// path with query, starting with '/'
    path: String,
}

fn parse(url: &str) -> Result<Target> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        bail!("Adresse muss mit http:// oder https:// beginnen: {url}");
    };
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) if rest[i..].starts_with('?') => (&rest[..i], format!("/{}", &rest[i..])),
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() || authority.contains('@') {
        bail!("Ungültige Adresse: {url}");
    }
    let default_port = if tls { 443 } else { 80 };
    let port_of = |p: &str| p.parse::<u16>().with_context(|| format!("Ungültiger Port in {url}"));
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        // [::1] or [::1]:8080
        let (h, after) = v6.split_once(']').ok_or_else(|| anyhow!("Ungültige Adresse: {url}"))?;
        match after.strip_prefix(':') {
            Some(p) => (h.to_string(), port_of(p)?),
            None if after.is_empty() => (h.to_string(), default_port),
            None => bail!("Ungültige Adresse: {url}"),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), port_of(p)?),
            None => (authority.to_string(), default_port),
        }
    };
    Ok(Target { tls, host, port, path })
}

/// Mozilla's roots plus the certificates of `ca` (PEM file, e.g. an intranet CA
/// or the system's bundle). Entries that do not parse are skipped (a system
/// bundle may hold certificates rustls does not take); the file must yield at
/// least one. Built once per file and kept until the file changes.
pub(crate) fn tls_config(ca: Option<&Path>) -> Result<Arc<rustls::ClientConfig>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Cache = Mutex<HashMap<Option<std::path::PathBuf>, (Option<std::time::SystemTime>, Arc<rustls::ClientConfig>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let key = ca.map(Path::to_path_buf);
    let stamp = ca.and_then(|c| std::fs::metadata(c).and_then(|m| m.modified()).ok());
    let cache = CACHE.get_or_init(Default::default);
    if let Some((s, cfg)) = cache.lock().unwrap().get(&key) {
        if *s == stamp {
            return Ok(cfg.clone());
        }
    }
    let cfg = build_tls_config(ca)?;
    cache.lock().unwrap().insert(key, (stamp, cfg.clone()));
    Ok(cfg)
}

fn build_tls_config(ca: Option<&Path>) -> Result<Arc<rustls::ClientConfig>> {
    use rustls::pki_types::pem::PemObject;
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(ca) = ca {
        let certs: Vec<_> = rustls::pki_types::CertificateDer::pem_file_iter(ca)
            .with_context(|| format!("CA-Zertifikat {} nicht lesbar (PEM erwartet)", ca.display()))?
            .filter_map(|c| c.ok())
            .collect();
        let (added, _skipped) = roots.add_parsable_certificates(certs);
        if added == 0 {
            bail!("CA-Zertifikat {}: kein brauchbares Zertifikat gefunden (PEM erwartet)", ca.display());
        }
    }
    Ok(Arc::new(
        rustls::ClientConfig::builder_with_provider(crate::tls::provider())
            .with_safe_default_protocol_versions()
            .expect("ring supports the default TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ))
}

/// Options of a request: `timeout` covers the whole exchange, `ca` adds a trusted CA (PEM).
#[derive(Clone, Copy)]
pub struct Opts<'a> {
    pub timeout: Duration,
    pub ca: Option<&'a Path>,
}

impl Opts<'_> {
    pub fn timeout(timeout: Duration) -> Opts<'static> {
        Opts { timeout, ca: None }
    }
}

/// Connects to `t` and sends `req`; the connection task is pushed to `conns`
/// so the caller can end it (a timeout must not leave it running).
/// With `addrs` the connection goes to exactly these (already checked)
/// addresses, else the host name is resolved by the system.
async fn send(t: &Target, addrs: Option<&[SocketAddr]>, req: hyper::Request<Full<Bytes>>, ca: Option<&Path>, conns: &mut Vec<tokio::task::JoinHandle<()>>) -> Result<hyper::Response<hyper::body::Incoming>> {
    let tcp = match addrs {
        Some(a) => tokio::net::TcpStream::connect(a).await,
        None => tokio::net::TcpStream::connect((t.host.as_str(), t.port)).await,
    }
    .with_context(|| format!("{}:{} nicht erreichbar", t.host, t.port))?;
    if t.tls {
        let name = rustls::pki_types::ServerName::try_from(t.host.clone()).map_err(|_| anyhow!("Ungültiger Hostname: {}", t.host))?;
        let stream = tokio_rustls::TlsConnector::from(tls_config(ca)?).connect(name, tcp).await.with_context(|| format!("TLS mit {} fehlgeschlagen", t.host))?;
        let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        conns.push(tokio::spawn(async move { let _ = conn.await; }));
        Ok(send.send_request(req).await?)
    } else {
        let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp)).await?;
        conns.push(tokio::spawn(async move { let _ = conn.await; }));
        Ok(send.send_request(req).await?)
    }
}

/// A request to `t` with Host and our neutral User-Agent (no cookies, no credentials).
fn builder(t: &Target, method: &str) -> hyper::http::request::Builder {
    let host = if t.host.contains(':') { format!("[{}]", t.host) } else { t.host.clone() };
    let host_header = if (t.tls && t.port == 443) || (!t.tls && t.port == 80) { host } else { format!("{host}:{}", t.port) };
    hyper::Request::builder().method(method).uri(&t.path).header("host", host_header).header("user-agent", USER_AGENT)
}

/// The User-Agent of all outbound requests.
pub const USER_AGENT: &str = concat!("ElageR/", env!("CARGO_PKG_VERSION"));

/// One request; returns status and body.
pub async fn request(method: &str, url: &str, headers: &[(&str, String)], body: Option<Vec<u8>>, o: Opts<'_>) -> Result<(u16, Bytes)> {
    let headers: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    let (status, _, bytes) = exchange(method, url, &headers, body.unwrap_or_default(), o).await?;
    Ok((status, bytes))
}

/// One request with the response headers too (the transport of the Claude API
/// SDK, `aichat::claude`, reads e.g. `retry-after` and `request-id`).
pub async fn exchange(method: &str, url: &str, headers: &[(String, String)], body: Vec<u8>, o: Opts<'_>) -> Result<(u16, Vec<(String, String)>, Bytes)> {
    let t = parse(url)?;
    let timeout = o.timeout;
    // the connection task is ended with the request (a timeout must not leave the
    // remote side generating for nobody)
    let mut conns = Vec::new();
    let conns_slot = &mut conns;
    let fut = async {
        let mut req = builder(&t, method);
        for (k, v) in headers {
            // Host and User-Agent are ours
            if k.eq_ignore_ascii_case("host") || k.eq_ignore_ascii_case("user-agent") {
                continue;
            }
            req = req.header(k.as_str(), v.as_str());
        }
        let req = req.body(Full::new(Bytes::from(body)))?;
        let resp = send(&t, None, req, o.ca, conns_slot).await?;
        let status = resp.status().as_u16();
        let head: Vec<(String, String)> = resp.headers().iter().filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string()))).collect();
        let bytes = Limited::new(resp.into_body(), MAX_BODY).collect().await.map_err(|e| anyhow!("Antwort nicht lesbar: {e}"))?.to_bytes();
        Ok::<_, anyhow::Error>((status, head, bytes))
    };
    let r = tokio::time::timeout(timeout, fut).await;
    for c in conns {
        c.abort();
    }
    r.map_err(|_| anyhow!("Keine Antwort von {} nach {} s", t.host, timeout.as_secs()))?
}

/// Most redirects a download follows.
pub const MAX_REDIRECTS: usize = 5;

/// A file fetched with [`download`].
#[derive(Debug)]
pub struct Download {
    /// the address the file finally came from (after redirects)
    pub url: String,
    /// `Content-Type` as sent (lower case, without parameters)
    pub content_type: Option<String>,
    /// `Content-Disposition` as sent
    pub disposition: Option<String>,
    pub bytes: Vec<u8>,
}

/// The answer of a download is larger than allowed (aborted while streaming).
#[derive(Debug)]
pub struct TooLarge {
    pub max: usize,
}

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Die Datei ist zu groß (höchstens {} MB) – Download abgebrochen", self.max >> 20)
    }
}

impl std::error::Error for TooLarge {}

/// Normalises a download address: http(s) only, no credentials, no fragment;
/// spaces and non-ASCII characters percent-encoded.
pub fn download_url(raw: &str) -> Result<url::Url> {
    let raw = raw.trim();
    let mut u = url::Url::parse(raw).map_err(|_| anyhow!("Ungültige Adresse: {raw}"))?;
    if !matches!(u.scheme(), "http" | "https") {
        bail!("Nur http- und https-Adressen können heruntergeladen werden (nicht „{}:“)", u.scheme());
    }
    if !u.username().is_empty() || u.password().is_some() {
        bail!("Adressen mit Zugangsdaten werden nicht heruntergeladen (keine Weitergabe von Benutzer/Passwort)");
    }
    if u.host_str().is_none_or(str::is_empty) {
        bail!("Ungültige Adresse (kein Rechner): {raw}");
    }
    u.set_fragment(None);
    Ok(u)
}

/// GET of a file: http or https only, at most [`MAX_REDIRECTS`] redirects (each
/// checked like the first address), `o.timeout` for the whole download, at most
/// `max` bytes (a larger `Content-Length` is refused at once, a body growing
/// past it is aborted while streaming: [`TooLarge`]). Sends no cookies and no
/// credentials, only our User-Agent. Answers other than 2xx are errors.
///
/// Without `allow_internal` every address a host name resolves to must be
/// public ([`is_internal`]: loopback, private, link-local, CGNAT, ULA,
/// multicast … refused), and the connection goes to exactly the checked
/// addresses (no second lookup that DNS rebinding could change); on every
/// redirect again.
pub async fn download(url: &str, max: usize, o: Opts<'_>, allow_internal: bool) -> Result<Download> {
    let mut u = download_url(url)?;
    let host = u.host_str().unwrap_or_default().to_string();
    let timeout = o.timeout;
    let mut conns = Vec::new();
    let conns_slot = &mut conns;
    let fut = async {
        let mut hops = 0;
        loop {
            let t = parse(u.as_str())?;
            let addrs = if allow_internal { None } else { Some(public_addrs(&t.host, t.port).await?) };
            let req = builder(&t, "GET").header("accept", "application/pdf, */*;q=0.8").body(Full::new(Bytes::new()))?;
            let resp = send(&t, addrs.as_deref(), req, o.ca, conns_slot).await?;
            let status = resp.status();
            if status.is_redirection() && status != hyper::StatusCode::NOT_MODIFIED {
                let loc = resp
                    .headers()
                    .get(hyper::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| anyhow!("Weiterleitung (HTTP {}) ohne Ziel", status.as_u16()))?;
                hops += 1;
                if hops > MAX_REDIRECTS {
                    bail!("Zu viele Weiterleitungen (mehr als {MAX_REDIRECTS})");
                }
                let next = u.join(loc).map_err(|_| anyhow!("Ungültiges Weiterleitungsziel: {loc}"))?;
                u = download_url(next.as_str())?;
                continue;
            }
            if !status.is_success() {
                bail!("Die Adresse antwortet mit HTTP {}", status.as_u16());
            }
            let header = |h: hyper::header::HeaderName| resp.headers().get(h).and_then(|v| v.to_str().ok()).map(str::to_string);
            let content_type = header(hyper::header::CONTENT_TYPE).map(|c| c.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
            let disposition = header(hyper::header::CONTENT_DISPOSITION);
            if let Some(len) = header(hyper::header::CONTENT_LENGTH).and_then(|l| l.trim().parse::<u64>().ok()) {
                if len > max as u64 {
                    return Err(TooLarge { max }.into());
                }
            }
            let mut body = resp.into_body();
            let mut bytes = Vec::new();
            while let Some(frame) = body.frame().await {
                let frame = frame.map_err(|e| anyhow!("Download abgebrochen: {e}"))?;
                if let Ok(data) = frame.into_data() {
                    if bytes.len() + data.len() > max {
                        return Err(TooLarge { max }.into());
                    }
                    bytes.extend_from_slice(&data);
                }
            }
            return Ok::<_, anyhow::Error>(Download { url: u.to_string(), content_type, disposition, bytes });
        }
    };
    let r = tokio::time::timeout(timeout, fut).await;
    for c in conns {
        c.abort();
    }
    r.map_err(|_| anyhow!("Download von {host} nach {} s abgebrochen (Zeitlimit)", timeout.as_secs()))?
}

/// The download target lies in an internal network (see [`is_internal`]).
#[derive(Debug)]
pub struct Internal {
    pub host: String,
}

impl std::fmt::Display for Internal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Adressen im internen Netz darf nur die Verwaltung abrufen ({})", self.host)
    }
}

impl std::error::Error for Internal {}

/// An address that is not reachable on the public internet: loopback,
/// unspecified, private (RFC 1918), link-local (with 169.254.169.254),
/// CGNAT 100.64.0.0/10, 0.0.0.0/8, broadcast, multicast, ULA fc00::/7,
/// fe80::/10; IPv4-mapped IPv6 addresses as their IPv4 address.
pub fn is_internal(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback()
                || v.is_unspecified()
                || v.is_private()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xC0) == 64)
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_internal(IpAddr::V4(v4));
            }
            let first = v.segments()[0];
            v.is_loopback() || v.is_unspecified() || v.is_multicast() || (first & 0xFE00) == 0xFC00 || (first & 0xFFC0) == 0xFE80
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: host names resolved to these addresses and treated as public
    /// (the test servers all live on 127.0.0.1).
    pub static TEST_PUBLIC_HOSTS: std::cell::RefCell<Vec<(String, SocketAddr)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Resolves `host` and checks every address: all must be public.
async fn public_addrs(host: &str, port: u16) -> Result<Vec<SocketAddr>> {
    #[cfg(test)]
    if let Some(a) = TEST_PUBLIC_HOSTS.with(|h| h.borrow().iter().find(|(n, _)| n == host).map(|(_, a)| *a)) {
        return Ok(vec![a]);
    }
    let addrs: Vec<SocketAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::net::lookup_host((host, port)).await.with_context(|| format!("{host} nicht auflösbar"))?.collect(),
    };
    if addrs.is_empty() {
        bail!("{host} nicht auflösbar");
    }
    if addrs.iter().any(|a| is_internal(a.ip())) {
        return Err(Internal { host: host.to_string() }.into());
    }
    Ok(addrs)
}

/// The server's error text of a failed request: `error.message`, else the start of the body.
fn error_text(body: &[u8]) -> String {
    let v: Option<J> = serde_json::from_slice(body).ok();
    v.as_ref()
        .and_then(|v| v.pointer("/error/message").or_else(|| v.get("error")).or_else(|| v.get("message")))
        .and_then(|m| m.as_str().map(str::to_string))
        .unwrap_or_else(|| String::from_utf8_lossy(&body[..body.len().min(300)]).into_owned())
}

/// A request answered with a status other than 2xx; shown as `HTTP <status>: <text>`.
/// Kept as a type so callers can tell e.g. "model cannot read images" apart.
#[derive(Debug)]
pub struct HttpStatus {
    pub status: u16,
    /// the server's error text (see `error_text`)
    pub text: String,
}

impl std::fmt::Display for HttpStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {}: {}", self.status, self.text)
    }
}

impl std::error::Error for HttpStatus {}

/// POST JSON, expect JSON back (status 2xx).
pub async fn post_json(url: &str, headers: &[(&str, String)], body: &J, o: Opts<'_>) -> Result<J> {
    let mut h = vec![("content-type", "application/json".to_string()), ("accept", "application/json".to_string())];
    h.extend(headers.iter().cloned());
    let (status, bytes) = request("POST", url, &h, Some(serde_json::to_vec(body)?), o).await?;
    if !(200..300).contains(&status) {
        return Err(HttpStatus { status, text: error_text(&bytes) }.into());
    }
    serde_json::from_slice(&bytes).context("Antwort ist kein JSON")
}

/// GET, expect JSON back (status 2xx).
pub async fn get_json(url: &str, headers: &[(&str, String)], o: Opts<'_>) -> Result<J> {
    let mut h = vec![("accept", "application/json".to_string())];
    h.extend(headers.iter().cloned());
    let (status, bytes) = request("GET", url, &h, None, o).await?;
    if !(200..300).contains(&status) {
        return Err(HttpStatus { status, text: error_text(&bytes) }.into());
    }
    serde_json::from_slice(&bytes).context("Antwort ist kein JSON")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ca_files_skip_unusable_entries_and_are_cached() {
        let d = tempfile::tempdir().unwrap();
        let bad = d.path().join("bad.pem");
        std::fs::write(&bad, "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n").unwrap();
        assert!(format!("{:#}", tls_config(Some(&bad)).unwrap_err()).contains("kein brauchbares Zertifikat"));
        // the system bundle (when there is one), with a broken entry appended
        let Ok(bundle) = std::fs::read_to_string("/etc/ssl/certs/ca-certificates.crt") else { return };
        let mixed = d.path().join("mixed.pem");
        std::fs::write(&mixed, format!("{bundle}\n-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n")).unwrap();
        let a = tls_config(Some(&mixed)).unwrap();
        let b = tls_config(Some(&mixed)).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "built once");
    }

    #[test]
    fn urls_are_split() {
        let t = parse("http://ai.example:1234/v1/chat/completions").unwrap();
        assert!(!t.tls && t.host == "ai.example" && t.port == 1234 && t.path == "/v1/chat/completions");
        let t = parse("https://search.example/search?q=x").unwrap();
        assert!(t.tls && t.port == 443 && t.path == "/search?q=x");
        let t = parse("http://[::1]:8080").unwrap();
        assert!(t.host == "::1" && t.port == 8080 && t.path == "/");
        let t = parse("http://[::1]/v1").unwrap();
        assert!(t.host == "::1" && t.port == 80 && t.path == "/v1");
        let t = parse("http://h:1234?x=1").unwrap();
        assert!(t.host == "h" && t.port == 1234 && t.path == "/?x=1");
        assert!(parse("http://[::1]x/").is_err());
        assert!(parse("ftp://x").is_err());
        assert!(parse("http://user@host/").is_err());
    }
}
