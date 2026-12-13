// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Where elager-cli keeps things, and its settings file.
//!
//! - settings: `$XDG_CONFIG_HOME/elager-cli/elager-cli.ini` (`[Server] Url`, `CA`;
//!   `[KiCad] Server` for the link helper), only read;
//! - session and daemon socket: `$XDG_RUNTIME_DIR/elager-cli/` (memory, ends
//!   with the user's last login on the machine, like a ticket cache), else
//!   `~/.cache/elager-cli/`; folder mode 0700, session file 0600;
//! - last server and user (no secret): `$XDG_STATE_HOME/elager-cli/last.json`.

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
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute())
}

impl Paths {
    /// The folders of the current user (XDG variables, else below HOME).
    pub fn from_env() -> Paths {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let run_dir = match env_dir("XDG_RUNTIME_DIR") {
            Some(d) => d.join("elager-cli"),
            None => env_dir("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache")).join("elager-cli"),
        };
        let state = env_dir("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state"));
        Paths { config_dir: config.join("elager-cli"), run_dir, state_dir: state.join("elager-cli"), legacy_ini: Some(config.join("elager").join("ElageR.ini")) }
    }

    /// All folders below `root` (tests).
    #[cfg(test)]
    pub fn below(root: &Path) -> Paths {
        Paths { config_dir: root.join("config"), run_dir: root.join("run"), state_dir: root.join("state"), legacy_ini: None }
    }

    pub fn ini(&self) -> PathBuf {
        self.config_dir.join("elager-cli.ini")
    }
    pub fn session_file(&self) -> PathBuf {
        self.run_dir.join("session.json")
    }
    pub fn socket(&self) -> PathBuf {
        self.run_dir.join("daemon.sock")
    }
    pub fn lock_file(&self) -> PathBuf {
        self.run_dir.join("daemon.lock")
    }
    pub fn last_file(&self) -> PathBuf {
        self.state_dir.join("last.json")
    }
}

/// Creates `dir` (and parents) with mode 0700 and refuses one owned by someone else.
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
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)?;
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
}

impl Settings {
    pub fn load(p: &Paths) -> Settings {
        let ini = Ini::load(&p.ini());
        let base = p.config_dir.clone();
        Settings {
            server: ini.get("Server", "Url"),
            ca: ini.get("Server", "CA").map(|c| base.join(c)),
            kicad_servers: ini.list("KiCad", "Server"),
        }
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
        std::fs::write(p.ini(), "\u{feff}; Kommentar\n[server]\nURL = https://e.lan\nCA=ca.pem\n[KiCad]\nServer=a.lan; b.lan:8443 ;\n").unwrap();
        let s = Settings::load(&p);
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
}
