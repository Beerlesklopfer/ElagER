// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! `elager open-url <link>`: the handler of `elager://` links on the workstation.
//!
//! An ElageR server in the network cannot start KiCad on the user's computer, so its
//! button "In KiCad öffnen" navigates to `elager://kicad?url=<https WebDAV URL of the
//! project file>`. The desktop hands that link to this command, which checks it
//! strictly (any web page can produce such a link), mounts the server's `/dav/` with
//! gvfs and starts the local KiCad with the file from the mount.
//!
//! Rules for a link: scheme `elager`, action `kicad`, exactly one parameter `url`;
//! the inner URL is `https`, its host is listed in `[KiCad] Server` of the local
//! ElageR.ini, its path lies below `/dav/` without dot segments, encoded slashes,
//! dots or percent signs, and names a `.kicad_pro`, `.kicad_sch` or `.kicad_pcb`.
//! KiCad gets the local file and nothing else; no shell is involved.

// the gvfs part is Linux-only until PR 2 (Windows, macOS)
#![cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]

use anyhow::{anyhow, bail, Result};
use percent_encoding::percent_decode_str;
use std::path::{Path, PathBuf};

/// File types a link may open.
pub const EXTENSIONS: [&str; 3] = ["kicad_pro", "kicad_sch", "kicad_pcb"];

/// Longest link accepted (browsers pass far shorter ones).
const MAX_LEN: usize = 4096;

/// Settings key of the allowlist (`[KiCad] Server=host;host:port`).
pub const ALLOW_SECTION: &str = "KiCad";
pub const ALLOW_KEY: &str = "Server";

/// A checked `elager://kicad?url=…` link.
#[derive(Debug, Clone, PartialEq)]
pub struct KicadLink {
    /// Host of the inner URL, lower case (IPv6 in brackets).
    pub host: String,
    /// Port of the inner URL; None for the default 443.
    pub port: Option<u16>,
    /// Percent-encoded path of the inner URL, e.g. `/dav/projects/Netzteil/Netzteil.kicad_pro`.
    pub path: String,
    /// Decoded path segments: `dav`, the shared folder, subfolders, the file.
    pub segments: Vec<String>,
}

impl KicadLink {
    /// `host[:port]` as written in the URL.
    pub fn authority(&self) -> String {
        match self.port {
            Some(p) => format!("{}:{p}", self.host),
            None => self.host.clone(),
        }
    }
    /// The file in gvfs form, `davs://host[:port]/dav/…`.
    pub fn davs_uri(&self) -> String {
        format!("davs://{}{}", self.authority(), self.path)
    }
    /// The WebDAV root of the server, `davs://host[:port]/dav/`, which gets mounted.
    pub fn davs_root(&self) -> String {
        format!("davs://{}/dav/", self.authority())
    }
    /// File name (last segment).
    pub fn file_name(&self) -> &str {
        self.segments.last().map(String::as_str).unwrap_or_default()
    }
}

fn plain_ascii(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_graphic())
}

/// Checks a link without looking at the allowlist. Errors are German, for the user.
pub fn parse_link(link: &str) -> Result<KicadLink> {
    let link = link.trim();
    if link.len() > MAX_LEN {
        bail!("Der Link ist zu lang");
    }
    if !plain_ascii(link) {
        bail!("Der Link enthält Leer-, Steuer- oder Nicht-ASCII-Zeichen");
    }
    let outer = url::Url::parse(link).map_err(|_| anyhow!("Kein gültiger Link"))?;
    if outer.scheme() != "elager" {
        bail!("Nur elager://-Links werden geöffnet");
    }
    if outer.host_str() != Some("kicad") || !outer.username().is_empty() || outer.password().is_some() || outer.port().is_some() {
        bail!("Unbekannte Aktion: nur elager://kicad?url=… wird unterstützt");
    }
    if !matches!(outer.path(), "" | "/") || outer.fragment().is_some() {
        bail!("Unbekannte Aktion: nur elager://kicad?url=… wird unterstützt");
    }
    let pairs: Vec<(String, String)> = outer.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    let inner = match pairs.as_slice() {
        [(k, v)] if k == "url" => v.clone(),
        _ => bail!("Der Link braucht genau einen Parameter url=…"),
    };
    parse_inner(&inner)
}

/// Checks the WebDAV URL inside the link.
fn parse_inner(raw: &str) -> Result<KicadLink> {
    if !plain_ascii(raw) || raw.contains('\\') {
        bail!("Die Projektadresse enthält unzulässige Zeichen");
    }
    let Some(rest) = raw.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")).map(|_| &raw[8..]) else {
        bail!("Die Projektadresse muss mit https:// beginnen");
    };
    let lower = raw.to_ascii_lowercase();
    // encoded dots, slashes, backslashes, NUL and double encoding: no reason in a project
    // path, only in tricks
    if ["%2e", "%2f", "%5c", "%00", "%25"].iter().any(|bad| lower.contains(bad)) {
        bail!("Die Projektadresse enthält kodierte Punkte, Schrägstriche oder Prozentzeichen");
    }
    let (authority, raw_path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => bail!("Die Projektadresse hat keinen Pfad"),
    };
    if authority.is_empty() || authority.contains('@') {
        bail!("Die Projektadresse darf keinen Benutzernamen enthalten");
    }
    if raw_path.contains(['?', '#']) {
        bail!("Die Projektadresse darf keine Abfrage (?) oder Sprungmarke (#) enthalten");
    }
    let u = url::Url::parse(raw).map_err(|_| anyhow!("Die Projektadresse ist keine gültige URL"))?;
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() || u.query().is_some() || u.fragment().is_some() {
        bail!("Die Projektadresse muss eine einfache https-Adresse sein");
    }
    let host = u.host_str().filter(|h| !h.is_empty()).ok_or_else(|| anyhow!("Die Projektadresse hat keinen Server"))?.to_ascii_lowercase();
    // the URL parser drops dot segments and rewrites some characters: the path must
    // come out exactly as written
    if u.path() != raw_path {
        bail!("Die Projektadresse enthält ./..-Abschnitte oder nicht normalisierte Zeichen");
    }
    let mut segments = Vec::new();
    for (i, seg) in raw_path.split('/').enumerate() {
        if i == 0 {
            continue; // before the leading slash
        }
        if seg.is_empty() {
            bail!("Die Projektadresse enthält leere Abschnitte (//) oder endet mit /");
        }
        let dec = percent_decode_str(seg).decode_utf8().map_err(|_| anyhow!("Die Projektadresse ist nicht UTF-8-kodiert"))?;
        if dec == "." || dec == ".." || dec.starts_with('.') {
            bail!("Die Projektadresse enthält versteckte oder ./..-Abschnitte");
        }
        if dec.chars().any(|c| c == '/' || c == '\\' || c.is_control()) {
            bail!("Die Projektadresse enthält unzulässige Zeichen");
        }
        segments.push(dec.into_owned());
    }
    if segments.first().map(String::as_str) != Some("dav") {
        bail!("Die Projektadresse muss unter /dav/ liegen");
    }
    if segments.len() < 3 {
        bail!("Die Projektadresse nennt keine Datei in einem Projektordner");
    }
    let file = segments.last().expect("checked length");
    let ext_ok = file
        .rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && EXTENSIONS.iter().any(|e| ext.eq_ignore_ascii_case(e)));
    if !ext_ok {
        bail!("Nur .kicad_pro-, .kicad_sch- und .kicad_pcb-Dateien werden geöffnet");
    }
    Ok(KicadLink { host, port: u.port(), path: raw_path.to_string(), segments })
}

/// One entry of `[KiCad] Server`: `host`, `host:port`, also written as `https://host/`.
/// Returns (host in lower case, port; None = 443), or None when it is no plain host.
pub fn allow_entry(entry: &str) -> Option<(String, Option<u16>)> {
    let mut e = entry.trim();
    if e.len() >= 8 && e[..8].eq_ignore_ascii_case("https://") {
        e = &e[8..];
    }
    let e = e.trim_end_matches('/');
    if e.is_empty() || !plain_ascii(e) || e.contains(['/', '@', '?', '#', '\\']) {
        return None;
    }
    let u = url::Url::parse(&format!("https://{e}/")).ok()?;
    if u.path() != "/" || !u.username().is_empty() {
        return None;
    }
    Some((u.host_str()?.to_ascii_lowercase(), u.port()))
}

/// The host of `link` is listed in the allowlist (entries as in `[KiCad] Server`).
pub fn host_allowed(allow: &[String], link: &KicadLink) -> bool {
    allow.iter().filter_map(|e| allow_entry(e)).any(|(h, p)| h == link.host && p == link.port)
}

// ------------------------------------------------------------------ gvfs mapping

/// A gvfs WebDAV mount as named below `$XDG_RUNTIME_DIR/gvfs`, e.g.
/// `dav:host=elager.lan,ssl=true,user=anna,prefix=%2Fdav`.
#[derive(Debug, PartialEq)]
pub struct GvfsDav {
    pub host: String,
    pub port: Option<u16>,
    /// Decoded mount prefix, `/` when the whole server is mounted.
    pub prefix: String,
}

/// Reads a gvfs mount directory name; only HTTPS WebDAV mounts (`dav:` with `ssl=true`).
/// Keys (`host`, `port`, `ssl`, `user`, `prefix`) are percent-encoded values; others are ignored.
pub fn parse_gvfs_name(name: &str) -> Option<GvfsDav> {
    let rest = name.strip_prefix("dav:")?;
    let (mut host, mut port, mut ssl, mut prefix) = (None, None, false, String::from("/"));
    for item in rest.split(',') {
        let (k, v) = item.split_once('=')?;
        let v = percent_decode_str(v).decode_utf8().ok()?.into_owned();
        match k {
            "host" => host = Some(v.to_ascii_lowercase()),
            "port" => port = Some(v.parse::<u16>().ok()?),
            "ssl" => ssl = v == "true",
            "prefix" => prefix = v,
            _ => {}
        }
    }
    if !ssl {
        return None;
    }
    Some(GvfsDav { host: host.filter(|h| !h.is_empty())?, port: port.filter(|p| *p != 443), prefix })
}

/// Where `link` lies in the mount directory `name`: (number of prefix segments, local path).
/// None when the mount is for another server or its prefix does not cover the file.
pub fn map_into_mount(gvfs_root: &Path, name: &str, link: &KicadLink) -> Option<(usize, PathBuf)> {
    let m = parse_gvfs_name(name)?;
    let host = link.host.trim_start_matches('[').trim_end_matches(']');
    if m.host.trim_start_matches('[').trim_end_matches(']') != host || m.port != link.port {
        return None;
    }
    let pre: Vec<&str> = m.prefix.split('/').filter(|s| !s.is_empty()).collect();
    if pre.len() >= link.segments.len() || pre.iter().zip(&link.segments).any(|(a, b)| a != b) {
        return None;
    }
    if pre.iter().any(|s| *s == "." || *s == "..") {
        return None;
    }
    let mut p = gvfs_root.join(name);
    p.extend(&link.segments[pre.len()..]);
    Some((pre.len(), p))
}

/// The local path of `link` among the mount directories `names` below `gvfs_root`;
/// the mount with the longest prefix wins.
pub fn find_in_mounts<I, S>(gvfs_root: &Path, names: I, link: &KicadLink) -> Option<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    names.into_iter().filter_map(|n| map_into_mount(gvfs_root, n.as_ref(), link)).max_by_key(|(n, _)| *n).map(|(_, p)| p)
}

/// The `local path:` line of `gio info` (run untranslated, LC_ALL=C.UTF-8).
pub fn parse_gio_local_path(out: &str) -> Option<PathBuf> {
    out.lines().find_map(|l| l.strip_prefix("local path: ")).map(|p| PathBuf::from(p.trim_end_matches(['\r', '\n'])))
}

/// gvfs FUSE directory of this user: `$XDG_RUNTIME_DIR/gvfs`, else `/run/user/<uid>/gvfs`.
#[cfg(unix)]
fn gvfs_root() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()) {
        Some(d) => d.join("gvfs"),
        // SAFETY: getuid has no preconditions.
        None => PathBuf::from(format!("/run/user/{}/gvfs", unsafe { libc::getuid() })),
    }
}

// ------------------------------------------------------------------ the command

/// `elager open-url <link>`: checks the link, mounts and opens KiCad. Errors are also
/// shown as a desktop notification (started by the browser, nobody sees stderr).
pub fn run(link: &str, ini: &crate::settings::ElagerIni) -> Result<()> {
    let r = open(link, ini);
    if let Err(e) = &r {
        notify("ElageR: KiCad-Link nicht geöffnet", &format!("{e:#}"), true);
    }
    r
}

fn open(link: &str, ini: &crate::settings::ElagerIni) -> Result<()> {
    let l = parse_link(link)?;
    let allow = ini.list(ALLOW_SECTION, ALLOW_KEY);
    if !host_allowed(&allow, &l) {
        bail!(
            "Der Server „{a}“ ist nicht freigegeben. KiCad-Links öffnet ElageR nur von Servern aus [{ALLOW_SECTION}] {ALLOW_KEY} in {p}. \
             Zum Freigeben dort eintragen:\n[{ALLOW_SECTION}]\n{ALLOW_KEY}={a}\n(mehrere mit ; getrennt)",
            a = l.authority(),
            p = ini.path.display()
        );
    }
    open_platform(&l)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_platform(l: &KicadLink) -> Result<()> {
    let root = gvfs_root();
    let local = match locate(&root, l) {
        Some(p) => p,
        None => {
            let note = format!("Projektordner auf {} wird eingebunden …", l.authority());
            eprintln!("{note}");
            notify("ElageR", &note, false);
            let mounted = mount(l);
            // a mount that appeared meanwhile (second click, file manager) is fine too
            let found = locate(&root, l);
            if let (Err(e), None) = (mounted, &found) {
                return Err(e);
            }
            found.ok_or_else(|| {
                anyhow!(
                    "{} ist eingebunden, aber {} ist dort nicht zu finden (Datei gelöscht, nicht freigegeben, oder läuft gvfs-fuse nicht?)",
                    l.davs_root(),
                    l.file_name()
                )
            })?
        }
    };
    let how = crate::kicadapp::launch(crate::kicadapp::Tool::Kicad, std::slice::from_ref(&local))
        .map_err(|e| anyhow!("KiCad nicht startbar: {e} (Pfad mit ELAGER_KICAD setzen)"))?;
    eprintln!("KiCad geöffnet ({how}): {}", local.display());
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
fn open_platform(_l: &KicadLink) -> Result<()> {
    bail!("KiCad-Links öffnet ElageR bisher nur unter Linux; bitte die WebDAV-Adresse von Hand einbinden")
}

/// The local file of `l` in an existing gvfs mount: asked from gio, else found by name.
/// Only paths inside this user's gvfs directory count.
#[cfg(all(unix, not(target_os = "macos")))]
fn locate(root: &Path, l: &KicadLink) -> Option<PathBuf> {
    let inside = |p: &PathBuf| p.starts_with(root) && p.is_file();
    let from_gio = std::process::Command::new("gio")
        .args(["info", "-a", "standard::type"])
        .arg(l.davs_uri())
        .env("LC_ALL", "C.UTF-8")
        .env("LANGUAGE", "C")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| parse_gio_local_path(&String::from_utf8_lossy(&o.stdout)));
    if let Some(p) = from_gio.filter(inside) {
        return Some(p);
    }
    let names: Vec<String> = std::fs::read_dir(root).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    find_in_mounts(root, &names, l).filter(inside)
}

/// `gio mount davs://host/dav/`: gvfs takes the password from the keyring (or fails
/// without asking, stdin is closed). Gives up after two minutes.
#[cfg(all(unix, not(target_os = "macos")))]
fn mount(l: &KicadLink) -> Result<()> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let uri = l.davs_root();
    // in the user's language: the message goes to the user
    let mut child = Command::new("gio")
        .args(["mount"])
        .arg(&uri)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("gio nicht startbar ({e}): Paket gvfs bzw. libglib2.0-bin installieren"))?;
    let until = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Einbinden von {uri} dauert zu lange (keine Antwort vom Server?)");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if status.success() {
        return Ok(());
    }
    let mut err = String::new();
    if let Some(mut s) = child.stderr.take() {
        use std::io::Read;
        let _ = s.read_to_string(&mut err);
    }
    bail!(
        "{uri} lässt sich nicht einbinden: {}\nEinmal in „Dateien“ → Andere Orte → Mit Server verbinden „{uri}“ öffnen, mit ElageR-Benutzer und Kennwort anmelden und „Passwort dauerhaft speichern“ wählen; danach öffnet der Link ohne Nachfrage.",
        err.trim().lines().last().unwrap_or("unbekannter Fehler")
    )
}

/// Desktop notification (Linux/BSD, best effort). Errors reach stderr through `main` as well.
fn notify(title: &str, body: &str, critical: bool) {
    if cfg!(any(windows, target_os = "macos")) {
        return;
    }
    let body: String = body.lines().take(8).collect::<Vec<_>>().join("\n");
    let _ = std::process::Command::new("notify-send")
        .args(["--app-name=ElageR", "--icon=elager"])
        .arg(if critical { "--urgency=critical" } else { "--urgency=low" })
        .arg("--")
        .arg(title)
        .arg(body)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "https://elager.lan/dav/projects/Netzteil/Netzteil.kicad_pro";

    fn link(inner: &str) -> String {
        let enc: String = url::form_urlencoded::byte_serialize(inner.as_bytes()).collect();
        format!("elager://kicad?url={enc}")
    }

    fn err(l: &str) -> String {
        parse_link(l).unwrap_err().to_string()
    }

    #[test]
    fn accepts_a_plain_link() {
        let l = parse_link(&link(GOOD)).unwrap();
        assert_eq!(l.host, "elager.lan");
        assert_eq!(l.port, None);
        assert_eq!(l.segments, ["dav", "projects", "Netzteil", "Netzteil.kicad_pro"]);
        assert_eq!(l.davs_uri(), "davs://elager.lan/dav/projects/Netzteil/Netzteil.kicad_pro");
        assert_eq!(l.davs_root(), "davs://elager.lan/dav/");
        assert_eq!(l.file_name(), "Netzteil.kicad_pro");
        // as the browser builds it with encodeURIComponent
        let js = "elager://kicad?url=https%3A%2F%2Felager.lan%2Fdav%2Fprojects%2FMein%2520Projekt%2FVerst%25C3%25A4rker.kicad_sch";
        let l = parse_link(js).unwrap();
        assert_eq!(l.segments, ["dav", "projects", "Mein Projekt", "Verstärker.kicad_sch"]);
        assert_eq!(l.path, "/dav/projects/Mein%20Projekt/Verst%C3%A4rker.kicad_sch");
        // all three types, any case of the extension, a port, host case folded
        for f in ["a.kicad_pro", "a.kicad_sch", "a.kicad_pcb", "a.KICAD_PCB"] {
            assert!(parse_link(&link(&format!("https://elager.lan/dav/p/{f}"))).is_ok(), "{f}");
        }
        let l = parse_link(&link("https://ELAGER.Lan:8443/dav/p/a.kicad_pro")).unwrap();
        assert_eq!((l.host.as_str(), l.port), ("elager.lan", Some(8443)));
        assert_eq!(l.authority(), "elager.lan:8443");
        // :443 is the default port
        assert_eq!(parse_link(&link("https://elager.lan:443/dav/p/a.kicad_pro")).unwrap().port, None);
        // trailing slash of the outer link
        assert!(parse_link(&format!("elager://kicad/?url={}", url::form_urlencoded::byte_serialize(GOOD.as_bytes()).collect::<String>())).is_ok());
    }

    #[test]
    fn refuses_other_schemes_and_actions() {
        let enc: String = url::form_urlencoded::byte_serialize(GOOD.as_bytes()).collect();
        for bad in [
            format!("https://kicad?url={enc}"),
            format!("elagerx://kicad?url={enc}"),
            format!("elager://shell?url={enc}"),
            format!("elager://KICAD?url={enc}"),
            format!("elager://user@kicad?url={enc}"),
            format!("elager://kicad:1/?url={enc}"),
            format!("elager://kicad/run?url={enc}"),
            format!("elager:kicad?url={enc}"),
            format!("elager://kicad?url={enc}#x"),
            format!("elager://kicad?url={enc}&url={enc}"),
            format!("elager://kicad?url={enc}&arg=--help"),
            format!("elager://kicad?file={enc}"),
            "elager://kicad".to_string(),
            "elager://kicad?url=".to_string(),
            "kein link".to_string(),
        ] {
            assert!(parse_link(&bad).is_err(), "{bad}");
        }
        assert!(err(&format!("elager://kicad?url={enc} x")).contains("Leer"));
        assert!(err(&"x".repeat(MAX_LEN + 1)).contains("zu lang"));
    }

    #[test]
    fn refuses_unsafe_inner_urls() {
        for bad in [
            "http://elager.lan/dav/p/a.kicad_pro",
            "file:///etc/passwd.kicad_pro",
            "smb://elager.lan/dav/p/a.kicad_pro",
            "davs://elager.lan/dav/p/a.kicad_pro",
            "https://user:pw@elager.lan/dav/p/a.kicad_pro",
            "https://user@elager.lan/dav/p/a.kicad_pro",
            "https:///dav/p/a.kicad_pro",
            "https://elager.lan",
            "https://elager.lan/",
            // not below /dav/
            "https://elager.lan/api/p/a.kicad_pro",
            "https://elager.lan/DAV/p/a.kicad_pro",
            "https://elager.lan/davx/p/a.kicad_pro",
            "https://elager.lan/dav/a.kicad_pro",
            // traversal in every spelling
            "https://elager.lan/dav/../etc/a.kicad_pro",
            "https://elager.lan/dav/p/../../a.kicad_pro",
            "https://elager.lan/dav/./p/a.kicad_pro",
            "https://elager.lan/dav/%2e%2e/p/a.kicad_pro",
            "https://elager.lan/dav/%2E%2E/p/a.kicad_pro",
            "https://elager.lan/dav/.%2e/p/a.kicad_pro",
            "https://elager.lan/dav/p%2f..%2fa/a.kicad_pro",
            "https://elager.lan/dav/p%2F..%2Fx/a.kicad_pro",
            "https://elager.lan/dav/p%5c..%5cx/a.kicad_pro",
            "https://elager.lan/dav/p\\..\\x/a.kicad_pro",
            "https://elager.lan/dav/%252e%252e/p/a.kicad_pro",
            "https://elager.lan/dav/p/a.kicad_pro%00.txt",
            "https://elager.lan/dav//p/a.kicad_pro",
            "https://elager.lan/dav/p/",
            // hidden entries
            "https://elager.lan/dav/p/.git/a.kicad_pro",
            "https://elager.lan/dav/p/.kicad_pro",
            // other file types, extra parts
            "https://elager.lan/dav/p/a.kicad_prl",
            "https://elager.lan/dav/p/a.sh",
            "https://elager.lan/dav/p/a.kicad_pro.sh",
            "https://elager.lan/dav/p/kicad_pro",
            "https://elager.lan/dav/p/a.kicad_pro?x=1",
            "https://elager.lan/dav/p/a.kicad_pro#x",
            "https://elager.lan/dav/p/a.kicad_pro/",
            // control characters, invalid UTF-8
            "https://elager.lan/dav/p/a%0a.kicad_pro",
            "https://elager.lan/dav/p/%ff.kicad_pro",
        ] {
            assert!(parse_link(&link(bad)).is_err(), "{bad}");
        }
        assert!(err(&link("http://elager.lan/dav/p/a.kicad_pro")).contains("https://"));
        assert!(err(&link("https://elager.lan/dav/p/a.sh")).contains(".kicad_pro"));
        assert!(err(&link("https://elager.lan/x/p/a.kicad_pro")).contains("/dav/"));
    }

    #[test]
    fn allowlist_matches_host_and_port() {
        let l = parse_link(&link(GOOD)).unwrap();
        let p = parse_link(&link("https://elager.lan:8443/dav/p/a.kicad_pro")).unwrap();
        let allow = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(host_allowed(&allow(&["elager.lan"]), &l));
        assert!(host_allowed(&allow(&["  ELAGER.LAN "]), &l));
        assert!(host_allowed(&allow(&["https://elager.lan/"]), &l));
        assert!(host_allowed(&allow(&["elager.lan:443"]), &l));
        assert!(host_allowed(&allow(&["other", "elager.lan"]), &l));
        assert!(!host_allowed(&allow(&[]), &l));
        assert!(!host_allowed(&allow(&["elager.lan.evil"]), &l));
        assert!(!host_allowed(&allow(&["lan"]), &l));
        assert!(!host_allowed(&allow(&["*"]), &l));
        assert!(!host_allowed(&allow(&["elager.lan:8443"]), &l));
        assert!(!host_allowed(&allow(&["elager.lan"]), &p));
        assert!(host_allowed(&allow(&["elager.lan:8443"]), &p));
        // a host listed with path or user does not count
        assert!(!host_allowed(&allow(&["elager.lan/dav"]), &l));
        assert!(!host_allowed(&allow(&["anna@elager.lan"]), &l));
        let evil = parse_link(&link("https://evil.example/dav/p/a.kicad_pro")).unwrap();
        assert!(!host_allowed(&allow(&["elager.lan"]), &evil));
        // IPv4 and IPv6
        let v4 = parse_link(&link("https://192.168.1.5/dav/p/a.kicad_pro")).unwrap();
        assert!(host_allowed(&allow(&["192.168.1.5"]), &v4));
        let v6 = parse_link(&link("https://[fd00::5]/dav/p/a.kicad_pro")).unwrap();
        assert_eq!(v6.host, "[fd00::5]");
        assert!(host_allowed(&allow(&["[fd00::5]"]), &v6));
        assert_eq!(allow_entry("Elager.LAN:8443"), Some(("elager.lan".into(), Some(8443))));
        for bad in ["", " ", "a b", "x/y", "a@b", "a?b", "https://", "host:99999"] {
            assert_eq!(allow_entry(bad), None, "{bad}");
        }
    }

    #[test]
    fn gvfs_names() {
        assert_eq!(
            parse_gvfs_name("dav:host=elager.lan,ssl=true,user=anna,prefix=%2Fdav"),
            Some(GvfsDav { host: "elager.lan".into(), port: None, prefix: "/dav".into() })
        );
        assert_eq!(
            parse_gvfs_name("dav:host=Elager.lan,port=8443,ssl=true"),
            Some(GvfsDav { host: "elager.lan".into(), port: Some(8443), prefix: "/".into() })
        );
        assert_eq!(parse_gvfs_name("dav:host=elager.lan,port=443,ssl=true").unwrap().port, None);
        assert_eq!(
            parse_gvfs_name("dav:host=elager.lan,ssl=true,prefix=%2Fdav%2Fprojects%2FMein%20Projekt").unwrap().prefix,
            "/dav/projects/Mein Projekt"
        );
        // plain HTTP, other backends, broken names
        assert_eq!(parse_gvfs_name("dav:host=elager.lan,ssl=false,prefix=%2Fdav"), None);
        assert_eq!(parse_gvfs_name("dav:host=elager.lan,prefix=%2Fdav"), None);
        assert_eq!(parse_gvfs_name("sftp:host=elager.lan,user=anna"), None);
        assert_eq!(parse_gvfs_name("smb-share:server=pdc,share=dav"), None);
        assert_eq!(parse_gvfs_name("dav:ssl=true,prefix=%2Fdav"), None);
        assert_eq!(parse_gvfs_name("dav:host=x,ssl=true,port=abc"), None);
        assert_eq!(parse_gvfs_name("dav:host=x,ssl=true,junk"), None);
    }

    #[test]
    fn gvfs_mapping() {
        let root = Path::new("/run/user/1000/gvfs");
        let l = parse_link(&link("https://elager.lan/dav/projects/Mein%20Projekt/Netzteil.kicad_pro")).unwrap();
        let top = "dav:host=elager.lan,ssl=true,user=anna,prefix=%2Fdav";
        assert_eq!(
            map_into_mount(root, top, &l),
            Some((1, root.join(top).join("projects").join("Mein Projekt").join("Netzteil.kicad_pro")))
        );
        // the whole server mounted, or the project folder itself
        let whole = "dav:host=elager.lan,ssl=true";
        assert_eq!(map_into_mount(root, whole, &l).unwrap().1, root.join(whole).join("dav/projects/Mein Projekt/Netzteil.kicad_pro"));
        let proj = "dav:host=elager.lan,ssl=true,user=anna,prefix=%2Fdav%2Fprojects%2FMein%20Projekt";
        assert_eq!(map_into_mount(root, proj, &l), Some((3, root.join(proj).join("Netzteil.kicad_pro"))));
        // a trailing slash in the prefix changes nothing
        let slash = "dav:host=elager.lan,ssl=true,prefix=%2Fdav%2F";
        assert_eq!(map_into_mount(root, slash, &l).unwrap().0, 1);
        // other host, port, plain http, another folder, prefix down to the file itself
        for other in [
            "dav:host=other.lan,ssl=true,prefix=%2Fdav",
            "dav:host=elager.lan,port=8443,ssl=true,prefix=%2Fdav",
            "dav:host=elager.lan,ssl=false,prefix=%2Fdav",
            "dav:host=elager.lan,ssl=true,prefix=%2Fdav%2Fprojects%2FAnderes",
            "dav:host=elager.lan,ssl=true,prefix=%2Fdavx",
            "dav:host=elager.lan,ssl=true,prefix=%2Fdav%2Fprojects%2FMein%20Projekt%2FNetzteil.kicad_pro",
            "dav:host=elager.lan,ssl=true,prefix=%2Fdav%2F..%2Fdav",
            "sftp:host=elager.lan",
        ] {
            assert_eq!(map_into_mount(root, other, &l), None, "{other}");
        }
        // the longest prefix wins
        let names = ["sftp:host=x", whole, top, proj, "dav:host=other.lan,ssl=true"];
        assert_eq!(find_in_mounts(root, names, &l), Some(root.join(proj).join("Netzteil.kicad_pro")));
        assert_eq!(find_in_mounts(root, ["dav:host=other.lan,ssl=true"], &l), None);
        // with a port
        let lp = parse_link(&link("https://elager.lan:8443/dav/p/a.kicad_pcb")).unwrap();
        let named = "dav:host=elager.lan,port=8443,ssl=true,user=anna,prefix=%2Fdav";
        assert_eq!(find_in_mounts(root, [named], &lp), Some(root.join(named).join("p/a.kicad_pcb")));
    }

    #[test]
    fn gio_local_path() {
        let out = "display name: Netzteil.kicad_pro\nname: Netzteil.kicad_pro\ntype: regular\nuri: davs://elager.lan/dav/p/Netzteil.kicad_pro\nlocal path: /run/user/1000/gvfs/dav:host=elager.lan,ssl=true,prefix=%2Fdav/p/Netzteil.kicad_pro\nunix mount: gvfsd-fuse /run/user/1000/gvfs fuse.gvfsd-fuse rw\nattributes:\n  standard::type: 1\n";
        assert_eq!(
            parse_gio_local_path(out),
            Some(PathBuf::from("/run/user/1000/gvfs/dav:host=elager.lan,ssl=true,prefix=%2Fdav/p/Netzteil.kicad_pro"))
        );
        assert_eq!(parse_gio_local_path("uri: davs://x/y\n"), None);
    }
}
