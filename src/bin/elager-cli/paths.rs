// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Where elager-cli keeps things, and its settings file.
//!
//! Linux (and other Unix systems):
//! - settings: `$XDG_CONFIG_HOME/elager-cli/elager-cli.ini` (`[Server] Url`, `CA`;
//!   `[KiCad] Server` for the link helper), only read;
//! - session and daemon socket: `$XDG_RUNTIME_DIR/elager-cli/` (memory, ends
//!   with the user's last login on the machine, like a ticket cache), else
//!   `~/.cache/elager-cli/`; folder mode 0700, session file 0600;
//! - last server and user (no secret): `$XDG_STATE_HOME/elager-cli/last.json`;
//!   the library's conflict note next to it;
//! - the library clone: `$XDG_DATA_HOME/elager-cli/library` (`[Bibliothek] Ordner`);
//! - project checkouts while KiCad runs (and until they are pushed):
//!   `$XDG_CACHE_HOME/elager-cli/projects/<server>/<id>` – persistent, never /tmp.
//!
//! macOS: settings, last server and the library in `~/Library/Application
//! Support/elager-cli/`, project checkouts in `~/Library/Caches/elager-cli/`,
//! session and socket in the user's own temporary folder
//! (`confstr(_CS_DARWIN_USER_TEMP_DIR)`, `/var/folders/…/T/elager-cli`: mode
//! 0700, emptied at a restart – the counterpart of `$XDG_RUNTIME_DIR`), else
//! `~/Library/Caches/elager-cli/`.
//!
//! Windows: settings in `%APPDATA%\elager-cli\`; session (`run\`), last
//! server (`state\`), library and project checkouts in
//! `%LOCALAPPDATA%\elager-cli\` (never roaming). Private folders get a
//! protected ACL: only the user and SYSTEM.
//!
//! An XDG variable that is set wins on every system.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    /// folder of `elager-cli.ini`
    pub config_dir: PathBuf,
    /// session file, daemon socket and lock
    pub run_dir: PathBuf,
    /// last server and user
    pub state_dir: PathBuf,
    /// the ElageR.ini of a former local installation (its `[KiCad] Server` still counts)
    pub legacy_ini: Option<PathBuf>,
    /// default home of the library clone
    pub data_dir: PathBuf,
    /// project checkouts
    pub cache_dir: PathBuf,
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The kind of system whose folder conventions apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    /// Linux and the other Unix systems: XDG base directories
    Unix,
    Mac,
    Windows,
}

impl Os {
    pub const CURRENT: Os = if cfg!(windows) {
        Os::Windows
    } else if cfg!(target_os = "macos") {
        Os::Mac
    } else {
        Os::Unix
    };
}

/// The user's own temporary folder on macOS (`/var/folders/…/T/`), the same
/// for a terminal and a LaunchAgent (unlike `$TMPDIR`, which launchd may not set).
#[cfg(target_os = "macos")]
fn darwin_user_temp_dir() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut buf = vec![0u8; 1024];
    // SAFETY: buffer of buf.len() bytes; confstr NUL-terminates within it.
    let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if n == 0 || n > buf.len() {
        return None;
    }
    buf.truncate(n - 1);
    Some(PathBuf::from(std::ffi::OsString::from_vec(buf))).filter(|p| p.is_absolute() && p.is_dir())
}

impl Paths {
    /// The folders of the current user (XDG variables, else the conventions of
    /// the system, see the module documentation). The session never lands in a
    /// shared folder such as /tmp: on Linux without `XDG_RUNTIME_DIR` it goes to
    /// `/run/user/<uid>`, else below HOME; without HOME (Windows: without
    /// `%LOCALAPPDATA%`/`%APPDATA%`) and the XDG variables elager-cli refuses.
    pub fn from_env() -> anyhow::Result<Paths> {
        #[cfg(target_os = "macos")]
        let user_run = darwin_user_temp_dir();
        #[cfg(all(unix, not(target_os = "macos")))]
        let user_run = Some(PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() }))).filter(|d| d.is_dir());
        #[cfg(not(unix))]
        let user_run = None;
        Paths::for_os(Os::CURRENT, env_dir, user_run)
    }

    /// [`Paths::from_env`] with the variables from `var` and the user's
    /// runtime folder `user_run` (tests); Linux conventions.
    #[cfg(all(test, unix))]
    pub fn from_vars(var: impl Fn(&str) -> Option<PathBuf>, user_run: Option<PathBuf>) -> anyhow::Result<Paths> {
        Paths::for_os(Os::Unix, var, user_run)
    }

    /// The folders by the conventions of `os`, with the variables from `var`
    /// and the user's runtime folder `user_run` (Linux: `/run/user/<uid>`,
    /// macOS: the user's temporary folder).
    pub fn for_os(os: Os, var: impl Fn(&str) -> Option<PathBuf>, user_run: Option<PathBuf>) -> anyhow::Result<Paths> {
        // Windows has no HOME as a rule: USERPROFILE stands in
        let home = var("HOME").or_else(|| if os == Os::Windows { var("USERPROFILE") } else { None });
        let below_home = |rel: &str, what: &str| -> anyhow::Result<PathBuf> {
            home.as_ref().map(|h| h.join(rel)).ok_or_else(|| anyhow::anyhow!("HOME ist nicht gesetzt – kein Ort für {what} (HOME oder die XDG-Variablen setzen)"))
        };
        // the base folders of the system (Linux: XDG defaults below HOME)
        let (config, run_fallback, state, data, cache, legacy) = match os {
            Os::Unix => {
                let config = || below_home(".config", "die Einstellungen");
                let cache = || below_home(".cache", "die Projektkopien");
                (
                    var("XDG_CONFIG_HOME").map_or_else(config, Ok)?.join("elager-cli"),
                    var("XDG_CACHE_HOME").map(|d| d.join("elager-cli")).map_or_else(|| below_home(".cache/elager-cli", "die Sitzung"), Ok)?,
                    var("XDG_STATE_HOME").map_or_else(|| below_home(".local/state", "den letzten Server"), Ok)?.join("elager-cli"),
                    var("XDG_DATA_HOME").map_or_else(|| below_home(".local/share", "die Bibliothek"), Ok)?.join("elager-cli"),
                    var("XDG_CACHE_HOME").map_or_else(cache, Ok)?.join("elager-cli"),
                    var("XDG_CONFIG_HOME").map_or_else(config, Ok)?.join("elager").join("ElageR.ini"),
                )
            }
            Os::Mac => {
                let support = || below_home("Library/Application Support", "die Einstellungen");
                let caches = || below_home("Library/Caches", "die Projektkopien");
                (
                    var("XDG_CONFIG_HOME").map_or_else(support, Ok)?.join("elager-cli"),
                    var("XDG_CACHE_HOME").map_or_else(caches, Ok)?.join("elager-cli"),
                    var("XDG_STATE_HOME").map_or_else(support, Ok)?.join("elager-cli"),
                    var("XDG_DATA_HOME").map_or_else(support, Ok)?.join("elager-cli"),
                    var("XDG_CACHE_HOME").map_or_else(caches, Ok)?.join("elager-cli"),
                    var("XDG_CONFIG_HOME").map(|d| d.join("elager")).map_or_else(|| support().map(|s| s.join("ElageR")), Ok)?.join("ElageR.ini"),
                )
            }
            Os::Windows => {
                let need = |v: &str, what: &str| var(v).ok_or_else(|| anyhow::anyhow!("%{v}% ist nicht gesetzt – kein Ort für {what}"));
                let local = || need("LOCALAPPDATA", "die Sitzung und die Bibliothek");
                let roaming = || need("APPDATA", "die Einstellungen");
                (
                    var("XDG_CONFIG_HOME").map_or_else(roaming, Ok)?.join("elager-cli"),
                    var("XDG_CACHE_HOME").map(|d| d.join("elager-cli")).map_or_else(|| local().map(|l| l.join("elager-cli").join("run")), Ok)?,
                    var("XDG_STATE_HOME").map(|d| d.join("elager-cli")).map_or_else(|| local().map(|l| l.join("elager-cli").join("state")), Ok)?,
                    var("XDG_DATA_HOME").map_or_else(local, Ok)?.join("elager-cli"),
                    var("XDG_CACHE_HOME").map_or_else(local, Ok)?.join("elager-cli"),
                    var("XDG_CONFIG_HOME").map(|d| d.join("elager")).map_or_else(|| roaming().map(|r| r.join("ElageR")), Ok)?.join("ElageR.ini"),
                )
            }
        };
        let run_dir = match var("XDG_RUNTIME_DIR").or(user_run) {
            Some(d) => d.join("elager-cli"),
            None => run_fallback,
        };
        Ok(Paths { config_dir: config, run_dir, state_dir: state, legacy_ini: Some(legacy), data_dir: data, cache_dir: cache })
    }

    /// All folders below `root` (tests).
    #[cfg(test)]
    pub fn below(root: &Path) -> Paths {
        Paths { config_dir: root.join("config"), run_dir: root.join("run"), state_dir: root.join("state"), legacy_ini: None, data_dir: root.join("data"), cache_dir: root.join("cache") }
    }

    pub fn ini(&self) -> PathBuf {
        self.config_dir.join("elager-cli.ini")
    }
    pub fn session_file(&self) -> PathBuf {
        self.run_dir.join("session.json")
    }
    #[cfg_attr(windows, allow(dead_code))]
    pub fn socket(&self) -> PathBuf {
        self.run_dir.join("daemon.sock")
    }
    pub fn lock_file(&self) -> PathBuf {
        self.run_dir.join("daemon.lock")
    }
    /// Process id of the running daemon (Windows: the locked `daemon.lock`
    /// cannot be read by others).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn pid_file(&self) -> PathBuf {
        self.run_dir.join("daemon.pid")
    }
    /// The daemon's named pipe (Windows): one per runtime folder, i.e. per
    /// user (`\\.\pipe\elager-cli-<hash of the folder>`).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn pipe_name(&self) -> String {
        use sha2::Digest;
        let h = sha2::Sha256::digest(self.run_dir.to_string_lossy().to_lowercase().as_bytes());
        let hex: String = h.iter().take(8).map(|b| format!("{b:02x}")).collect();
        format!(r"\\.\pipe\elager-cli-{hex}")
    }
    pub fn last_file(&self) -> PathBuf {
        self.state_dir.join("last.json")
    }
    /// Note of a library conflict (sync stopped until it is gone).
    pub fn library_conflict_file(&self) -> PathBuf {
        self.state_dir.join("library-conflict.txt")
    }
    /// Root of the project checkouts.
    pub fn projects_dir(&self) -> PathBuf {
        self.cache_dir.join("projects")
    }
}

/// Creates `dir` (and parents) with mode 0700 and refuses one owned by someone
/// else (Windows: a protected ACL for this user and SYSTEM only).
pub fn private_dir(dir: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| anyhow::anyhow!("Ordner {} nicht anlegbar: {e}", dir.display()))?;
        let m = std::fs::symlink_metadata(dir)?;
        // SAFETY: getuid has no preconditions.
        if !m.is_dir() || m.uid() != unsafe { libc::getuid() } {
            anyhow::bail!("{} gehört nicht diesem Benutzer oder ist kein Ordner – bitte prüfen", dir.display());
        }
        if m.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    #[cfg(windows)]
    {
        let existed = dir.exists();
        std::fs::create_dir_all(dir).map_err(|e| anyhow::anyhow!("Ordner {} nicht anlegbar: {e}", dir.display()))?;
        let m = std::fs::symlink_metadata(dir)?;
        if !m.is_dir() {
            anyhow::bail!("{} ist kein Ordner – bitte prüfen", dir.display());
        }
        // the counterpart of mode 0700: only this user and SYSTEM – set when the
        // folder is new or has other rights (setting it walks the whole tree);
        // a file system without ACLs keeps working, with a note
        if !existed || !crate::win::is_only_me(dir) {
            if let Err(e) = crate::win::restrict_to_me(dir) {
                eprintln!("Hinweis: Rechte von {} nicht auf diesen Benutzer beschränkbar ({e:#})", dir.display());
            }
        }
    }
    Ok(())
}

/// A minimal INI reader (sections, `key=value`, `;`/`#` comments; names
/// case-insensitive, first value wins) – the settings file of elager-cli is tiny.
#[derive(Debug, Default, Clone)]
pub struct Ini {
    entries: Vec<(String, String, String)>,
}

impl Ini {
    pub fn parse(text: &str) -> Ini {
        let mut section = String::new();
        let mut entries = Vec::new();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
                continue;
            }
            if l.starts_with('[') && l.ends_with(']') {
                section = l[1..l.len() - 1].trim().to_string();
            } else if let Some((k, v)) = l.split_once('=') {
                entries.push((section.clone(), k.trim().to_string(), v.trim().to_string()));
            }
        }
        Ini { entries }
    }

    /// The file, or empty when it is missing or unreadable.
    pub fn load(path: &Path) -> Ini {
        std::fs::read(path).map(|b| Ini::parse(&String::from_utf8_lossy(&b))).unwrap_or_default()
    }

    pub fn get(&self, section: &str, key: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|(s, k, _)| s.eq_ignore_ascii_case(section) && k.eq_ignore_ascii_case(key))
            .map(|(_, _, v)| v.clone())
            .filter(|v| !v.is_empty())
    }

    /// `;`-separated list.
    pub fn list(&self, section: &str, key: &str) -> Vec<String> {
        self.get(section, key).map(|v| v.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default()
    }
}

/// Settings of elager-cli.
#[derive(Debug, Default, Clone)]
pub struct Settings {
    /// `[Server] Url`
    pub server: Option<String>,
    /// `[Server] CA`: PEM file of an own certificate authority
    pub ca: Option<PathBuf>,
    /// `[KiCad] Server`: servers whose elager:// links open KiCad here
    pub kicad_servers: Vec<String>,
    /// `[Bibliothek] Ordner`: the library clone (None: the default below the data folder)
    pub library_dir: Option<PathBuf>,
    /// `[Bibliothek] Automatisch` (default on): the daemon clones, commits, pulls and pushes
    pub library_auto: Option<bool>,
    /// `[Bibliothek] Ruhezeit` (seconds, default 5): quiet time after the last change before a commit
    pub library_quiet: Option<u64>,
    /// `[Bibliothek] Abgleich` (seconds, default 180): fetch from the server this often
    pub library_fetch: Option<u64>,
    /// `[Bibliothek] Beobachtung` (`Ereignisse`, default, or `Abfrage`): how
    /// saved files are noticed – file-system events, or a look every couple of seconds
    pub library_watch_poll: bool,
    /// `[Bibliothek] Nachsehen` (seconds, default 60): with file-system events,
    /// look at the clone anyway this often (events missed on network homes)
    pub library_safety: Option<u64>,
    /// `[Projekte] Erneuern` (seconds, default 120): refresh the lock this often while KiCad runs
    pub project_refresh: Option<u64>,
    /// `[Projekte] Wiederholen` (seconds, default 300): retry pushing leftover checkouts this often
    pub project_retry: Option<u64>,
    /// `[Projekte] Nachlauf` (seconds, default 15): after a quick exit of the started
    /// program, look this long for a KiCad that took over
    pub project_grace: Option<u64>,
}

/// `ja`/`nein` and friends; None for anything else.
fn flag(v: Option<String>) -> Option<bool> {
    match v?.trim().to_ascii_lowercase().as_str() {
        "1" | "ja" | "j" | "an" | "true" | "yes" | "on" => Some(true),
        "0" | "nein" | "n" | "aus" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

impl Settings {
    pub fn load(p: &Paths) -> Settings {
        let ini = Ini::load(&p.ini());
        let base = p.config_dir.clone();
        let secs = |s: &str, k: &str| ini.get(s, k).and_then(|v| v.trim().parse::<u64>().ok()).filter(|n| *n > 0);
        let home = std::env::var_os("HOME").or_else(|| if cfg!(windows) { std::env::var_os("USERPROFILE") } else { None }).map(PathBuf::from);
        Settings {
            server: ini.get("Server", "Url"),
            ca: ini.get("Server", "CA").map(|c| base.join(c)),
            kicad_servers: ini.list("KiCad", "Server"),
            // `~/…` and relative paths are below HOME
            library_dir: ini.get("Bibliothek", "Ordner").and_then(|o| {
                let o = o.trim().to_string();
                let rel = o.strip_prefix("~/").or_else(|| o.strip_prefix("~\\")).unwrap_or(&o).to_string();
                if Path::new(&o).is_absolute() {
                    Some(PathBuf::from(o))
                } else {
                    home.as_ref().map(|h| h.join(rel))
                }
            }),
            library_auto: flag(ini.get("Bibliothek", "Automatisch")),
            library_quiet: secs("Bibliothek", "Ruhezeit"),
            library_fetch: secs("Bibliothek", "Abgleich"),
            library_safety: secs("Bibliothek", "Nachsehen"),
            library_watch_poll: ini.get("Bibliothek", "Beobachtung").is_some_and(|v| {
                let v = v.trim().to_lowercase();
                v.starts_with("abfrag") || v == "poll" || v == "polling"
            }),
            project_refresh: secs("Projekte", "Erneuern"),
            project_retry: secs("Projekte", "Wiederholen"),
            project_grace: secs("Projekte", "Nachlauf"),
        }
    }

    /// The library clone.
    pub fn library(&self, p: &Paths) -> PathBuf {
        self.library_dir.clone().unwrap_or_else(|| p.data_dir.join("library"))
    }
    pub fn library_auto(&self) -> bool {
        self.library_auto.unwrap_or(true)
    }
    pub fn library_quiet(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.library_quiet.unwrap_or(5))
    }
    pub fn library_fetch(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.library_fetch.unwrap_or(180))
    }
    pub fn library_safety(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.library_safety.unwrap_or(60))
    }
    pub fn project_refresh(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.project_refresh.unwrap_or(120))
    }
    pub fn project_retry(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.project_retry.unwrap_or(300))
    }
    pub fn project_grace(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.project_grace.unwrap_or(15))
    }

    /// The CA file for HTTPS: `[Server] CA`, else the system's bundle (Debian:
    /// /etc/ssl/certs/ca-certificates.crt, which holds intranet CAs installed with
    /// update-ca-certificates), else only the built-in roots.
    pub fn ca_file(&self) -> Option<PathBuf> {
        if let Some(c) = &self.ca {
            return Some(c.clone());
        }
        ["/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt"].iter().map(PathBuf::from).find(|p| p.is_file())
    }
}

/// Normalises a server address: http(s) only, no path beyond `/`, no credentials.
pub fn normalize_server(raw: &str) -> anyhow::Result<String> {
    let s = raw.trim().trim_end_matches('/');
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).ok_or_else(|| anyhow::anyhow!("Serveradresse muss mit https:// (oder http://) beginnen: {raw}"))?;
    if rest.is_empty() || rest.contains(['/', '?', '#', '@']) || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        anyhow::bail!("Ungültige Serveradresse (nur https://host[:port]): {raw}");
    }
    Ok(s.to_string())
}

/// `host[:port]` of a server address, as the link helper's allowlist writes it
/// (https only: links are https).
pub fn allow_entry_of(server: &str) -> Option<String> {
    server.strip_prefix("https://").map(|r| r.trim_end_matches('/').to_ascii_lowercase()).filter(|r| !r.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_and_settings() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        std::fs::create_dir_all(&p.config_dir).unwrap();
        // an absolute folder of this system (Windows: with a drive)
        let abs = d.path().join("srv").join("lib");
        std::fs::write(
            p.ini(),
            format!("{}; Kommentar\n[server]\nURL = https://e.lan\nCA=ca.pem\n[KiCad]\nServer=a.lan; b.lan:8443 ;\n[Bibliothek]\nOrdner={}\nAutomatisch=nein\nRuhezeit=2\nBeobachtung=Abfrage\n[Projekte]\nNachlauf=0\n", "\u{feff}", abs.display()),
        )
        .unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.library(&p), abs);
        assert!(!s.library_auto());
        assert!(s.library_watch_poll && !Settings::default().library_watch_poll);
        assert_eq!(Settings::default().library_safety().as_secs(), 60);
        assert_eq!(s.library_quiet().as_secs(), 2);
        assert_eq!(s.library_fetch().as_secs(), 180);
        // 0 is no interval: the default
        assert_eq!(s.project_grace().as_secs(), 15);
        assert_eq!(Settings::default().library(&p), p.data_dir.join("library"));
        assert_eq!(s.server.as_deref(), Some("https://e.lan"));
        assert_eq!(s.ca, Some(p.config_dir.join("ca.pem")));
        assert_eq!(s.kicad_servers, vec!["a.lan", "b.lan:8443"]);
        assert!(Settings::load(&Paths::below(&d.path().join("leer"))).server.is_none());
    }

    #[test]
    fn server_addresses() {
        assert_eq!(normalize_server(" https://e.lan/ ").unwrap(), "https://e.lan");
        assert_eq!(normalize_server("http://127.0.0.1:8484").unwrap(), "http://127.0.0.1:8484");
        for bad in ["e.lan", "ftp://e.lan", "https://", "https://e.lan/api", "https://u:p@e.lan", "https://e .lan"] {
            assert!(normalize_server(bad).is_err(), "{bad}");
        }
        assert_eq!(allow_entry_of("https://E.lan:8443").as_deref(), Some("e.lan:8443"));
        assert_eq!(allow_entry_of("http://e.lan"), None);
    }

    #[cfg(unix)]
    #[test]
    fn folders_from_the_environment() {
        let vars = |m: &'static [(&'static str, &'static str)]| move |k: &str| m.iter().find(|(n, _)| *n == k).map(|(_, v)| PathBuf::from(v));
        let p = Paths::from_vars(vars(&[("HOME", "/home/a"), ("XDG_RUNTIME_DIR", "/run/user/7")]), None).unwrap();
        assert_eq!(p.run_dir, PathBuf::from("/run/user/7/elager-cli"));
        assert_eq!(p.config_dir, PathBuf::from("/home/a/.config/elager-cli"));
        // no XDG_RUNTIME_DIR: the user's runtime folder, else below HOME – never /tmp
        let p = Paths::from_vars(vars(&[("HOME", "/home/a")]), Some(PathBuf::from("/run/user/7"))).unwrap();
        assert_eq!(p.run_dir, PathBuf::from("/run/user/7/elager-cli"));
        let p = Paths::from_vars(vars(&[("HOME", "/home/a")]), None).unwrap();
        assert_eq!(p.run_dir, PathBuf::from("/home/a/.cache/elager-cli"));
        // no HOME: refused, unless the XDG variables say everything
        let e = Paths::from_vars(vars(&[("XDG_RUNTIME_DIR", "/run/user/7")]), None).unwrap_err();
        assert!(format!("{e}").contains("HOME"));
        let all = &[("XDG_CONFIG_HOME", "/c"), ("XDG_STATE_HOME", "/s"), ("XDG_RUNTIME_DIR", "/r"), ("XDG_DATA_HOME", "/d"), ("XDG_CACHE_HOME", "/k")];
        let p = Paths::from_vars(vars(all), None).unwrap();
        assert_eq!(p.state_dir, PathBuf::from("/s/elager-cli"));
        assert_eq!((p.data_dir, p.cache_dir), (PathBuf::from("/d/elager-cli"), PathBuf::from("/k/elager-cli")));
        // project copies never in /tmp: below HOME without XDG_CACHE_HOME
        let p = Paths::from_vars(vars(&[("HOME", "/home/a")]), None).unwrap();
        assert_eq!(p.projects_dir(), PathBuf::from("/home/a/.cache/elager-cli/projects"));
    }

    #[test]
    fn folders_of_macos_and_windows() {
        let vars = |m: &'static [(&'static str, &'static str)]| move |k: &str| m.iter().find(|(n, _)| *n == k).map(|(_, v)| PathBuf::from(v));
        // macOS: Application Support, Caches, the user's temporary folder for the session
        let home = PathBuf::from("/Users/a");
        let support = home.join("Library/Application Support/elager-cli");
        let p = Paths::for_os(Os::Mac, vars(&[("HOME", "/Users/a")]), Some(PathBuf::from("/var/folders/x/T"))).unwrap();
        assert_eq!(p.config_dir, support);
        assert_eq!((p.state_dir.clone(), p.data_dir.clone()), (support.clone(), support.clone()));
        assert_eq!(p.cache_dir, home.join("Library/Caches/elager-cli"));
        assert_eq!(p.run_dir, PathBuf::from("/var/folders/x/T/elager-cli"));
        assert_eq!(p.legacy_ini, Some(home.join("Library/Application Support/ElageR/ElageR.ini")));
        assert_eq!(p.projects_dir(), home.join("Library/Caches/elager-cli/projects"));
        let p = Paths::for_os(Os::Mac, vars(&[("HOME", "/Users/a")]), None).unwrap();
        assert_eq!(p.run_dir, home.join("Library/Caches/elager-cli"));
        // an XDG variable wins
        let p = Paths::for_os(Os::Mac, vars(&[("HOME", "/Users/a"), ("XDG_CONFIG_HOME", "/Users/a/.config")]), None).unwrap();
        assert_eq!(p.config_dir, PathBuf::from("/Users/a/.config/elager-cli"));
        assert!(Paths::for_os(Os::Mac, vars(&[]), None).unwrap_err().to_string().contains("HOME"));
        // Windows: settings roaming, everything else local
        let (local, roaming) = (PathBuf::from("C:\\Users\\a\\AppData\\Local"), PathBuf::from("C:\\Users\\a\\AppData\\Roaming"));
        let w = &[("LOCALAPPDATA", "C:\\Users\\a\\AppData\\Local"), ("APPDATA", "C:\\Users\\a\\AppData\\Roaming"), ("USERPROFILE", "C:\\Users\\a")];
        let p = Paths::for_os(Os::Windows, vars(w), None).unwrap();
        assert_eq!(p.config_dir, roaming.join("elager-cli"));
        assert_eq!(p.ini(), roaming.join("elager-cli").join("elager-cli.ini"));
        assert_eq!(p.run_dir, local.join("elager-cli").join("run"));
        assert_eq!(p.state_dir, local.join("elager-cli").join("state"));
        assert_eq!(p.data_dir, local.join("elager-cli"));
        assert_eq!(p.cache_dir, local.join("elager-cli"));
        assert_eq!(Settings::default().library(&p), local.join("elager-cli").join("library"));
        assert_eq!(p.legacy_ini, Some(roaming.join("ElageR").join("ElageR.ini")));
        let e = Paths::for_os(Os::Windows, vars(&[("APPDATA", "C:\\r")]), None).unwrap_err();
        assert!(e.to_string().contains("LOCALAPPDATA"), "{e}");
        assert!(Paths::for_os(Os::Windows, vars(&[("LOCALAPPDATA", "C:\\l")]), None).unwrap_err().to_string().contains("APPDATA"));
        // the folders of this very system resolve (CI: Linux, macOS, Windows)
        let here = Paths::from_env().unwrap();
        assert!(here.run_dir.is_absolute() && here.config_dir.ends_with("elager-cli"), "{here:?}");
        if cfg!(windows) {
            assert!(here.run_dir.ends_with("elager-cli\\run") || std::env::var_os("XDG_RUNTIME_DIR").is_some(), "{here:?}");
        }
        if cfg!(target_os = "macos") && std::env::var_os("XDG_RUNTIME_DIR").is_none() {
            // the user's own temporary folder, short enough for a socket address
            assert!(here.run_dir.starts_with("/var/folders") || here.run_dir.starts_with("/private/var/folders"), "{here:?}");
            assert!(here.socket().as_os_str().len() < 104, "{here:?}");
        }
    }

    // permission bits exist on Unix only
    #[cfg(unix)]
    #[test]
    fn private_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("a/b");
        private_dir(&dir).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        private_dir(&dir).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[cfg(windows)]
    #[test]
    fn private_dirs_on_windows() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("a").join("b");
        private_dir(&dir).unwrap();
        let sddl = crate::win::dacl_sddl(&dir).unwrap();
        let me = crate::win::me_in_sddl().unwrap();
        let t = crate::win::trustees(&sddl);
        assert!(sddl.starts_with("D:P") && t.contains(&me) && t.iter().all(|x| *x == me || x == "SY"), "{sddl}");
        // again: fine
        private_dir(&dir).unwrap();
        std::fs::write(d.path().join("datei"), "x").unwrap();
        assert!(private_dir(&d.path().join("datei")).is_err());
    }
}
