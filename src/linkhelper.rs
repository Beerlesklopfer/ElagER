// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! `elager-cli open-url <link>`: the handler of `elager://` links on the workstation.
//!
//! An ElageR server in the network cannot start KiCad on the user's computer, so its
//! button "In KiCad öffnen" navigates to `elager://kicad?url=<https WebDAV URL of the
//! project file>`. The desktop hands that link to this command, which checks it
//! strictly (any web page can produce such a link), mounts the server's `/dav/` with
//! gvfs and starts the local KiCad with the file from the mount.
//!
//! Rules for a link: scheme `elager`, action `kicad`, the parameter `url` and
//! optionally `project=<ID>` (servers from PR C on: elager-cli then opens a git
//! checkout of the project instead of the WebDAV mount, [`KicadLink::project`]),
//! and with it optionally `readonly=1` (a read-only copy without taking the
//! project's lock, [`KicadLink::readonly`]) and `variant=<Name>` (a variant
//! of the project, its branch `variante/<Name>`, [`KicadLink::variant`]; none
//! or `main`: the main line, as for older links);
//! the inner URL is `https`, its host is allowed on this workstation (`[KiCad] Server`
//! of the elager-cli.ini, the server logged in to), its path lies below `/dav/` without dot segments, encoded slashes,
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
    /// Project ID of `project=` (a plain positive number), when the link names one.
    pub project: Option<i64>,
    /// `readonly=1` (only together with `project=`): open a read-only copy.
    pub readonly: bool,
    /// `variant=<Name>` (only together with `project=`): a variant line of the
    /// project; None for the main line (also for `variant=main`).
    pub variant: Option<String>,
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
    let usage = "Der Link braucht genau einen Parameter url=… (und höchstens project=…, variant=… und readonly=1)";
    let (mut inner, mut project, mut readonly, mut variant) = (None, None, None, None);
    for (k, v) in &pairs {
        let slot_taken = match k.as_str() {
            "url" => inner.replace(v.clone()).is_some(),
            "project" => project.replace(parse_project(v)?).is_some(),
            "variant" => variant.replace(parse_variant(v)?).is_some(),
            "readonly" => {
                if v != "1" {
                    bail!("Der Parameter readonly=… kennt nur den Wert 1");
                }
                readonly.replace(true).is_some()
            }
            _ => bail!("{usage}"),
        };
        if slot_taken {
            bail!("{usage}");
        }
    }
    let Some(inner) = inner else { bail!("{usage}") };
    if readonly.is_some() && project.is_none() {
        bail!("readonly=1 gibt es nur zusammen mit project=…");
    }
    if variant.is_some() && project.is_none() {
        bail!("variant=… gibt es nur zusammen mit project=…");
    }
    let mut l = parse_inner(&inner)?;
    l.project = project;
    l.readonly = readonly.unwrap_or(false);
    l.variant = variant.flatten();
    Ok(l)
}

/// Windows device names (any case): never a folder name of a working copy.
/// (Same rule as the server's `domain::variants::reserved_device_name`; this
/// file is shared with elager-cli, which has no `domain`.)
fn reserved_device_name(n: &str) -> bool {
    let u = n.to_ascii_uppercase();
    matches!(u.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((u.starts_with("COM") || u.starts_with("LPT")) && u.len() == 4 && matches!(u.as_bytes()[3], b'1'..=b'9'))
}

/// `variant=`: a variant name (ASCII letters, digits, `-`, `_`, 1–32
/// characters, starting with a letter or digit, no Windows device name);
/// `main` is the main line (None).
pub fn parse_variant(raw: &str) -> Result<Option<String>> {
    if raw.eq_ignore_ascii_case("main") {
        return Ok(None);
    }
    let ok = !raw.is_empty()
        && raw.len() <= 32
        && raw.starts_with(|c: char| c.is_ascii_alphanumeric())
        && raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !reserved_device_name(raw);
    if !ok {
        bail!("Der Parameter variant=… muss ein Variantenname sein (Buchstaben, Ziffern, - und _, höchstens 32 Zeichen)");
    }
    Ok(Some(raw.to_string()))
}

/// `project=`: a plain positive decimal number (no sign, no leading zero).
fn parse_project(raw: &str) -> Result<i64> {
    if raw.is_empty() || raw.len() > 18 || raw.starts_with('0') || !raw.bytes().all(|b| b.is_ascii_digit()) {
        bail!("Der Parameter project=… muss eine Projekt-ID (Zahl) sein");
    }
    raw.parse::<i64>().ok().filter(|i| *i > 0).ok_or_else(|| anyhow!("Der Parameter project=… muss eine Projekt-ID (Zahl) sein"))
}

/// Invisible format characters (Unicode category Cf: zero-width, bidi overrides, BOM …)
/// that make a name look different from what it is.
pub fn is_format_char(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF
        | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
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
    if lower.contains("%25") {
        bail!("Prozentzeichen (%) in Datei- oder Ordnernamen werden nicht unterstützt");
    }
    if ["%2e", "%2f", "%5c", "%00"].iter().any(|bad| lower.contains(bad)) {
        bail!("Die Projektadresse enthält kodierte Punkte oder Schrägstriche");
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
        if dec.chars().any(|c| c == '/' || c == '\\' || c.is_control() || is_format_char(c)) {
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
    Ok(KicadLink { host, port: u.port(), path: raw_path.to_string(), segments, project: None, readonly: false, variant: None })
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

/// Where the allowlist of a link check came from, for the message on stderr.
pub struct Allow<'a> {
    /// `host[:port]` entries (see [`allow_entry`])
    pub entries: &'a [String],
    /// e.g. "[KiCad] Server in ~/.config/elager-cli/elager-cli.ini"
    pub source: &'a str,
}

/// `open-url <link>`: checks the link, mounts and opens KiCad. Errors are also
/// shown as a desktop notification (started by the browser, nobody sees stderr).
pub fn run(link: &str, allow: &Allow) -> Result<()> {
    let r = check(link, allow).and_then(|l| open_via_dav(&l));
    if let Err(e) = &r {
        notify("ElageR: KiCad-Link nicht geöffnet", &format!("{e:#}"), true);
    }
    r
}

/// Parses `link` and checks its server against the allowlist.
pub fn check(link: &str, allow: &Allow) -> Result<KicadLink> {
    let l = parse_link(link)?;
    if !host_allowed(allow.entries, &l) {
        // the host comes from whatever page made the link: never offer it as a ready
        // line to copy in the notification, details only on stderr
        eprintln!(
            "Server „{}“ ist nicht freigegeben ({}; siehe README, Abschnitt Link-Helfer, oder man elager-cli)",
            l.authority(),
            allow.source
        );
        bail!("Link von nicht freigegebenem Server abgelehnt");
    }
    Ok(l)
}

/// Opens a checked link through the gvfs WebDAV mount of the server (the
/// current way; a git checkout per project replaces it later).
#[cfg(all(unix, not(target_os = "macos")))]
pub fn open_via_dav(l: &KicadLink) -> Result<()> {
    let root = gvfs_root();
    // the same link twice within a few seconds (double click, a page firing it in a
    // loop): opened once
    if let Some(stamp) = root.parent().map(|d| d.join("elager-open-url.stamp")) {
        let now = now_ms();
        let old = std::fs::read_to_string(&stamp).unwrap_or_default();
        if recently_opened(&old, &l.davs_uri(), now, DEBOUNCE_MS) {
            eprintln!("{} wurde eben schon geöffnet – übersprungen", l.file_name());
            return Ok(());
        }
        let _ = std::fs::write(&stamp, stamp_line(&l.davs_uri(), now));
    }
    let gio = Path::new("gio");
    let local = match locate(gio, &root, l, GIO_INFO_LIMIT)? {
        Some(p) => p,
        None => {
            let note = format!("Projektordner auf {} wird eingebunden …", l.authority());
            eprintln!("{note}");
            notify("ElageR", &note, false);
            let mounted = mount(gio, l, GIO_MOUNT_LIMIT);
            // a mount that appeared meanwhile (second click, file manager) is fine too
            let found = locate(gio, &root, l, GIO_INFO_LIMIT)?;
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
    let flatpak = || crate::kicadprog::candidates(crate::kicadprog::Tool::Kicad).iter().any(|p| p.display().contains("flatpak"));
    let how = crate::kicadprog::launch(crate::kicadprog::Tool::Kicad, std::slice::from_ref(&local)).map_err(|e| {
        let hint = if flatpak() { format!(" – {FLATPAK_HINT}") } else { String::new() };
        anyhow!("KiCad nicht startbar: {e} (Pfad mit ELAGER_KICAD setzen){hint}")
    })?;
    eprintln!("KiCad geöffnet ({how}): {}", local.display());
    if how.contains("flatpak") {
        eprintln!("Hinweis: {FLATPAK_HINT}");
    }
    Ok(())
}

/// KiCad as Flatpak sees the gvfs folder only with this permission.
const FLATPAK_HINT: &str =
    "KiCad als Flatpak braucht Zugriff auf die gvfs-Einbindung: flatpak override --user --filesystem=xdg-run/gvfs org.kicad.KiCad";

/// Same link again within this time: not opened a second time.
const DEBOUNCE_MS: u128 = 5000;
/// Limits for asking gio about an existing mount and for mounting.
const GIO_INFO_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);
const GIO_MOUNT_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Content of the debounce stamp: `<unix ms> <davs uri>`.
pub fn stamp_line(uri: &str, now_ms: u128) -> String {
    format!("{now_ms} {uri}\n")
}

/// The stamp names `uri`, opened less than `window_ms` before `now_ms`.
pub fn recently_opened(stamp: &str, uri: &str, now_ms: u128, window_ms: u128) -> bool {
    let Some((t, u)) = stamp.trim_end().split_once(' ') else { return false };
    let Ok(t) = t.parse::<u128>() else { return false };
    u == uri && t <= now_ms && now_ms - t < window_ms
}

/// Result of a program run with a time limit.
#[derive(Debug)]
pub enum Ran {
    Done(std::process::Output),
    Timeout,
    Failed(std::io::Error),
}

/// Runs `cmd` (stdin closed, output collected) and kills it after `limit`.
pub fn run_limited(cmd: &mut std::process::Command, limit: std::time::Duration) -> Ran {
    use std::io::Read;
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut tries = 0;
    let mut child = loop {
        match cmd.spawn() {
            Ok(c) => break c,
            // "text file busy": a just written program still open in another fork
            Err(e) if e.raw_os_error() == Some(26) && cfg!(unix) && tries < 50 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => return Ran::Failed(e),
        }
    };
    // read both pipes meanwhile, so a chatty program never blocks on a full pipe
    let reader = |p: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut v);
            }
            v
        })
    };
    let out = reader(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = reader(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let until = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                // the readers end with the pipes; a grandchild holding them is not waited for
                return Ran::Timeout;
            }
            Err(e) => return Ran::Failed(e),
        }
    };
    Ran::Done(std::process::Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

/// `f(p)` in a thread, None when it takes longer than `limit` (a FUSE path of a
/// server that does not answer can block for minutes).
pub fn fs_limited<T: Send + 'static>(p: &Path, limit: std::time::Duration, f: fn(&Path) -> T) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    let p = p.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(f(&p));
    });
    rx.recv_timeout(limit).ok()
}

#[cfg(any(windows, target_os = "macos"))]
pub fn open_via_dav(_l: &KicadLink) -> Result<()> {
    bail!("KiCad-Links öffnet ElageR bisher nur unter Linux; bitte die WebDAV-Adresse von Hand einbinden")
}

/// The local file of `l` in an existing gvfs mount: asked from gio, else found by name.
/// Only paths inside this user's gvfs directory count. Error: gio or the mount does
/// not answer within `limit`.
#[cfg(unix)]
fn locate(gio: &Path, root: &Path, l: &KicadLink, limit: std::time::Duration) -> Result<Option<PathBuf>> {
    let slow = || anyhow!("Der Server {} antwortet nicht (Netz oder Server hängt?)", l.authority());
    let is_file = |p: &PathBuf| -> Result<bool> {
        if !p.starts_with(root) {
            return Ok(false);
        }
        fs_limited(p, limit, |p| p.is_file()).ok_or_else(slow)
    };
    let mut cmd = std::process::Command::new(gio);
    cmd.args(["info", "-a", "standard::type"]).arg(l.davs_uri()).env("LC_ALL", "C.UTF-8").env("LANGUAGE", "C");
    let from_gio = match run_limited(&mut cmd, limit) {
        Ran::Done(o) if o.status.success() => parse_gio_local_path(&String::from_utf8_lossy(&o.stdout)),
        Ran::Timeout => return Err(slow()),
        _ => None,
    };
    if let Some(p) = from_gio {
        if is_file(&p)? {
            return Ok(Some(p));
        }
    }
    let Some(entries) = fs_limited(root, limit, |r| std::fs::read_dir(r).map(|d| d.flatten().filter_map(|e| e.file_name().into_string().ok()).collect::<Vec<_>>()))
    else {
        return Err(slow());
    };
    let Ok(names) = entries else { return Ok(None) };
    match find_in_mounts(root, &names, l) {
        Some(p) if is_file(&p)? => Ok(Some(p)),
        _ => Ok(None),
    }
}

/// `gio mount davs://host/dav/`: gvfs takes the password from the keyring (or fails
/// without asking, stdin is closed). Gives up after `limit`.
#[cfg(unix)]
fn mount(gio: &Path, l: &KicadLink, limit: std::time::Duration) -> Result<()> {
    let uri = l.davs_root();
    // in the user's language: the message goes to the user
    let mut cmd = std::process::Command::new(gio);
    cmd.arg("mount").arg(&uri);
    match run_limited(&mut cmd, limit) {
        Ran::Done(o) if o.status.success() => Ok(()),
        Ran::Done(o) => bail!(
            "{uri} lässt sich nicht einbinden: {}\nEinmal in „Dateien“ → Andere Orte → Mit Server verbinden „{uri}“ öffnen, mit ElageR-Benutzer und Kennwort anmelden und „Passwort dauerhaft speichern“ wählen; danach öffnet der Link ohne Nachfrage.",
            String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("unbekannter Fehler")
        ),
        Ran::Timeout => bail!("Einbinden von {uri} dauert zu lange (keine Antwort vom Server?)"),
        Ran::Failed(e) => bail!("gio nicht startbar ({e}): Paket gvfs bzw. libglib2.0-bin installieren"),
    }
}

/// Text for a notification body: notification servers read a subset of HTML.
pub fn escape_markup(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Desktop notification (Linux/BSD, best effort). Errors reach stderr through `main` as well.
pub fn notify(title: &str, body: &str, critical: bool) {
    if cfg!(any(windows, target_os = "macos")) {
        return;
    }
    let body: String = escape_markup(&body.lines().take(8).collect::<Vec<_>>().join("\n"));
    let _ = std::process::Command::new("notify-send")
        .args(["--app-name=ElageR", "--icon=elager-cli"])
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
            format!("elager://kicad?url={enc}&project=0"),
            format!("elager://kicad?url={enc}&project=012"),
            format!("elager://kicad?url={enc}&project=-1"),
            format!("elager://kicad?url={enc}&project=1a"),
            format!("elager://kicad?url={enc}&project=1&project=2"),
            format!("elager://kicad?project=3"),
            format!("elager://kicad?url={enc}&readonly=1"),
            format!("elager://kicad?url={enc}&project=3&readonly=0"),
            format!("elager://kicad?url={enc}&project=3&readonly=true"),
            format!("elager://kicad?url={enc}&project=3&readonly=1&readonly=1"),
            format!("elager://kicad?project=3&readonly=1"),
            format!("elager://kicad?url={enc}&variant=RPI"),
            format!("elager://kicad?url={enc}&project=3&variant="),
            format!("elager://kicad?url={enc}&project=3&variant=-x"),
            format!("elager://kicad?url={enc}&project=3&variant=a%2Fb"),
            format!("elager://kicad?url={enc}&project=3&variant=a.b"),
            format!("elager://kicad?url={enc}&project=3&variant={}", "x".repeat(33)),
            format!("elager://kicad?url={enc}&project=3&variant=A&variant=B"),
            "elager://kicad".to_string(),
            "elager://kicad?url=".to_string(),
            "kein link".to_string(),
        ] {
            assert!(parse_link(&bad).is_err(), "{bad}");
        }
        assert!(err(&format!("elager://kicad?url={enc} x")).contains("Leer"));
        // the project ID of newer servers, in either order
        assert_eq!(parse_link(&format!("elager://kicad?url={enc}&project=12")).unwrap().project, Some(12));
        assert_eq!(parse_link(&format!("elager://kicad?project=7&url={enc}")).unwrap().project, Some(7));
        assert_eq!(parse_link(&format!("elager://kicad?url={enc}")).unwrap().project, None);
        // read-only, in any order
        let l = parse_link(&format!("elager://kicad?readonly=1&url={enc}&project=4")).unwrap();
        assert!(l.readonly && l.project == Some(4));
        assert!(!parse_link(&format!("elager://kicad?url={enc}&project=4")).unwrap().readonly);
        // a variant line; none or main: the main line (old links)
        let l = parse_link(&format!("elager://kicad?url={enc}&project=4&variant=RPI-2")).unwrap();
        assert_eq!((l.project, l.variant.as_deref()), (Some(4), Some("RPI-2")));
        assert_eq!(parse_link(&format!("elager://kicad?url={enc}&project=4&variant=main")).unwrap().variant, None);
        assert_eq!(parse_link(&format!("elager://kicad?url={enc}&project=4")).unwrap().variant, None);
        for dev in ["CON", "nul", "Com1", "LPT9", "aux", "prn"] {
            assert!(parse_variant(dev).is_err(), "{dev}");
        }
        assert_eq!(parse_variant("COM10").unwrap().as_deref(), Some("COM10"));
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

    #[test]
    fn real_gvfs_mount_name() {
        // as gvfs names it after mounting davs://elager.intranet.bernau.family/dav/ in Nautilus:
        // no user= and no port
        let root = Path::new("/run/user/10001/gvfs");
        let name = "dav:host=elager.intranet.bernau.family,ssl=true,prefix=%2Fdav";
        assert_eq!(
            parse_gvfs_name(name),
            Some(GvfsDav { host: "elager.intranet.bernau.family".into(), port: None, prefix: "/dav".into() })
        );
        let l = parse_link(&link("https://elager.intranet.bernau.family/dav/projects/encoder/encoder.kicad_pro")).unwrap();
        assert_eq!(find_in_mounts(root, [name], &l), Some(root.join(name).join("projects/encoder/encoder.kicad_pro")));
        // the literal path of a gvfs mount: Linux only (elsewhere joined with \\)
        #[cfg(unix)]
        assert_eq!(
            find_in_mounts(root, [name], &l).unwrap().to_str().unwrap(),
            "/run/user/10001/gvfs/dav:host=elager.intranet.bernau.family,ssl=true,prefix=%2Fdav/projects/encoder/encoder.kicad_pro"
        );
    }

    #[test]
    fn trailing_dot_host_is_another_host() {
        let l = parse_link(&link("https://elager.lan./dav/p/a.kicad_pro")).unwrap();
        assert!(!host_allowed(&["elager.lan".to_string()], &l));
        let root = Path::new("/run/user/1/gvfs");
        assert_eq!(find_in_mounts(root, ["dav:host=elager.lan,ssl=true,prefix=%2Fdav"], &l), None);
    }

    #[test]
    fn format_characters_refused() {
        for c in ["%E2%80%8B", "%E2%80%8F", "%E2%80%AE", "%E2%81%A6", "%E2%81%A9", "%EF%BB%BF", "%C2%AD"] {
            let u = format!("https://elager.lan/dav/p/a{c}b.kicad_pro");
            assert!(parse_link(&link(&u)).is_err(), "{u}");
        }
        // the extension hidden behind a right-to-left override
        assert!(parse_link(&link("https://elager.lan/dav/p/x%E2%80%AEorp_dacik.sh")).is_err());
        assert!(parse_link(&link("https://elager.lan/dav/p/Verst%C3%A4rker.kicad_pro")).is_ok());
        assert!(is_format_char('\u{200B}') && is_format_char('\u{FEFF}') && !is_format_char('ä') && !is_format_char(' '));
    }

    #[test]
    fn percent_sign_message() {
        assert!(err(&link("https://elager.lan/dav/p/100%25.kicad_pro")).contains("Prozentzeichen (%)"));
    }

    #[test]
    fn markup_escaped() {
        assert_eq!(escape_markup("<b>a&b</b>"), "&lt;b&gt;a&amp;b&lt;/b&gt;");
        assert_eq!(escape_markup("Netzteil.kicad_pro"), "Netzteil.kicad_pro");
    }

    #[test]
    fn debounce() {
        let u = "davs://elager.lan/dav/p/a.kicad_pro";
        let st = stamp_line(u, 10_000);
        assert!(recently_opened(&st, u, 10_000, DEBOUNCE_MS));
        assert!(recently_opened(&st, u, 14_999, DEBOUNCE_MS));
        assert!(!recently_opened(&st, u, 15_000, DEBOUNCE_MS));
        assert!(!recently_opened(&st, "davs://elager.lan/dav/p/b.kicad_pro", 11_000, DEBOUNCE_MS));
        // clock went back, empty or broken stamp
        assert!(!recently_opened(&st, u, 9_000, DEBOUNCE_MS));
        assert!(!recently_opened("", u, 1, DEBOUNCE_MS));
        assert!(!recently_opened("abc", u, 1, DEBOUNCE_MS));
    }

    /// A fake `gio` (shell script) in a temporary folder.
    #[cfg(unix)]
    fn fake_gio(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("gio");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn gio_that_hangs_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let gio = fake_gio(dir.path(), "sleep 30");
        let root = dir.path().join("gvfs");
        let l = parse_link(&link(GOOD)).unwrap();
        let limit = std::time::Duration::from_millis(300);
        let t = std::time::Instant::now();
        let r = locate(&gio, &root, &l, limit);
        assert!(r.unwrap_err().to_string().contains("antwortet nicht"));
        let r = mount(&gio, &l, limit);
        assert!(r.unwrap_err().to_string().contains("dauert zu lange"));
        assert!(t.elapsed() < std::time::Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn gio_answers_are_used() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("gvfs");
        let name = "dav:host=elager.lan,ssl=true,prefix=%2Fdav";
        let file = root.join(name).join("projects/Netzteil/Netzteil.kicad_pro");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}").unwrap();
        let l = parse_link(&link(GOOD)).unwrap();
        let limit = std::time::Duration::from_secs(10);
        // gio names the local path
        let gio = fake_gio(dir.path(), &format!("echo 'local path: {}'", file.display()));
        assert_eq!(locate(&gio, &root, &l, limit).unwrap(), Some(file.clone()));
        // gio fails (not mounted): found by the directory name
        let gio2_dir = dir.path().join("g2");
        std::fs::create_dir_all(&gio2_dir).unwrap();
        let gio2 = fake_gio(&gio2_dir, "exit 2");
        assert_eq!(locate(&gio2, &root, &l, limit).unwrap(), Some(file.clone()));
        // a path outside the gvfs folder from gio does not count
        let gio3_dir = dir.path().join("g3");
        std::fs::create_dir_all(&gio3_dir).unwrap();
        let gio3 = fake_gio(&gio3_dir, "echo 'local path: /etc/hostname'");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(locate(&gio3, &root, &l, limit).unwrap(), None);
        // mount: failure carries gio's message
        let gio4_dir = dir.path().join("g4");
        std::fs::create_dir_all(&gio4_dir).unwrap();
        let gio4 = fake_gio(&gio4_dir, "echo 'gio: kaputt' >&2; exit 1");
        let e = mount(&gio4, &l, limit).unwrap_err().to_string();
        assert!(e.contains("gio: kaputt") && e.contains("Passwort dauerhaft speichern"), "{e}");
    }

}
