// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! HTTPS/WSS for the server (`--tls-cert`/`--tls-key`, `[Server] TlsCert/TlsKey`).
//!
//! A listener for `axum::serve` that does the TLS handshake (rustls, ring),
//! several handshakes at a time so one slow client cannot hold up the others;
//! and a probe that recognises an ElagER answering over TLS (start checks).

use anyhow::{Context, Result};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;

/// Longest a client may take for the handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Handshakes running at once; further connections wait in the kernel's queue.
const MAX_HANDSHAKES: usize = 256;
/// Handshakes of one address at once; more are closed right away, so one
/// client holding connections open cannot lock the others out.
const MAX_HANDSHAKES_PER_IP: usize = 8;

pub fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Server configuration from a PEM certificate chain and PEM private key.
pub fn server_config(cert: &Path, key: &Path) -> Result<Arc<rustls::ServerConfig>> {
    let certs = CertificateDer::pem_file_iter(cert)
        .and_then(|i| i.collect::<Result<Vec<_>, _>>())
        .with_context(|| format!("TLS-Zertifikat {} nicht lesbar (PEM erwartet)", cert.display()))?;
    if certs.is_empty() {
        anyhow::bail!("TLS-Zertifikat {}: kein Zertifikat (PEM) gefunden", cert.display());
    }
    let key = PrivateKeyDer::from_pem_file(key)
        .with_context(|| format!("TLS-Schlüssel {} nicht lesbar (PEM, PKCS#8/RSA/EC erwartet)", key.display()))?;
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("TLS-Zertifikat und Schlüssel passen nicht zusammen")?;
    // WebSockets need the HTTP/1.1 upgrade
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

pub struct TlsListener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<(SocketAddr, Option<TlsStream<TcpStream>>)>,
    per_ip: std::collections::HashMap<std::net::IpAddr, usize>,
}

/// Key for the per-address cap: IPv6 clients get a whole /64, so one host
/// cannot step around the cap by rotating addresses.
fn ip_key(ip: std::net::IpAddr) -> std::net::IpAddr {
    match ip {
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.into(),
            None => std::net::Ipv6Addr::from(u128::from(v6) & !((1u128 << 64) - 1)).into(),
        },
        v4 => v4,
    }
}

impl TlsListener {
    pub fn new(tcp: TcpListener, cfg: Arc<rustls::ServerConfig>) -> Self {
        TlsListener { tcp, acceptor: TlsAcceptor::from(cfg), handshakes: JoinSet::new(), per_ip: Default::default() }
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                r = self.tcp.accept(), if self.handshakes.len() < MAX_HANDSHAKES => match r {
                    Ok((s, addr)) => {
                        let n = self.per_ip.entry(ip_key(addr.ip())).or_default();
                        if *n >= MAX_HANDSHAKES_PER_IP {
                            drop(s);
                            continue;
                        }
                        *n += 1;
                        let acc = self.acceptor.clone();
                        self.handshakes.spawn(async move {
                            match tokio::time::timeout(HANDSHAKE_TIMEOUT, acc.accept(s)).await {
                                Ok(Ok(io)) => (addr, Some(io)),
                                Ok(Err(e)) => {
                                    tracing::debug!("TLS-Handshake mit {addr} fehlgeschlagen: {e}");
                                    (addr, None)
                                }
                                Err(_) => (addr, None),
                            }
                        });
                    }
                    Err(e) => {
                        if !matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset) {
                            tracing::error!("accept: {e}");
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                    }
                },
                Some(done) = self.handshakes.join_next(), if !self.handshakes.is_empty() => {
                    let Ok((addr, io)) = done else { continue };
                    if let Some(n) = self.per_ip.get_mut(&ip_key(addr.ip())) {
                        *n -= 1;
                        if *n == 0 {
                            self.per_ip.remove(&ip_key(addr.ip()));
                        }
                    }
                    if let Some(io) = io {
                        return (io, addr);
                    }
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

/// Accepts any certificate: only for [`probe`], which asks the own machine
/// whether ElagER answers there and sends nothing secret.
#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// `GET /` over TLS to `addr` (own machine); the start page, if any answers.
pub fn probe(addr: SocketAddr) -> Option<String> {
    use std::io::{Read, Write};
    let p = provider();
    let cfg = rustls::ClientConfig::builder_with_provider(p.clone())
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert(p)))
        .with_no_client_auth();
    let name = ServerName::IpAddress(addr.ip().into());
    let conn = rustls::ClientConnection::new(Arc::new(cfg), name).ok()?;
    let tcp = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
    tcp.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    tcp.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut s = rustls::StreamOwned::new(conn, tcp);
    s.write_all(format!("GET / HTTP/1.0\r\nHost: {addr}\r\n\r\n").as_bytes()).ok()?;
    let mut buf = Vec::new();
    let _ = s.take(256 * 1024).read_to_end(&mut buf);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Self-signed test pair, made with
    /// `openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 36500 -subj /CN=localhost`.
    const CERT: &str = include_str!("../tests/data/tls-test-cert.pem");
    const KEY: &str = include_str!("../tests/data/tls-test-key.pem");

    #[tokio::test]
    async fn serves_https_and_probe_sees_it() {
        let dir = tempfile::tempdir().unwrap();
        let (c, k) = (dir.path().join("c.pem"), dir.path().join("k.pem"));
        std::fs::write(&c, CERT).unwrap();
        std::fs::write(&k, KEY).unwrap();
        // wrong pairs and missing files are named
        assert!(server_config(&k, &k).unwrap_err().to_string().contains("kein Zertifikat"));
        assert!(server_config(&dir.path().join("x"), &k).is_err());
        let cfg = server_config(&c, &k).unwrap();

        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        let app = axum::Router::new().route("/", axum::routing::get(|| async { "<title>ElagER</title>" }));
        tokio::spawn(async move { axum::serve(TlsListener::new(tcp, cfg), app).await.unwrap() });
        // clients that never finish their handshake do not block others, not even
        // when one address holds more than its share
        // (from 127.0.0.2, so the probe from 127.0.0.1 is another address)
        let mut stuck = Vec::new();
        let n = if cfg!(target_os = "linux") { MAX_HANDSHAKES_PER_IP + 4 } else { 1 };
        for _ in 0..n {
            let sock = tokio::net::TcpSocket::new_v4().unwrap();
            if cfg!(target_os = "linux") {
                sock.bind("127.0.0.2:0".parse().unwrap()).unwrap();
            }
            stuck.push(sock.connect(addr).await.unwrap());
        }
        let page = tokio::task::spawn_blocking(move || probe(addr)).await.unwrap().unwrap();
        assert!(page.contains("<title>ElagER</title>"), "{page}");
    }
}
