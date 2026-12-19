// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Verbindungskonfiguration – direkt aus der `EleLa.ini` (Drop-in-Betrieb)
//! oder über eine Datenbank-URL.

use anyhow::{bail, Context, Result};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Ausschnitt der EleLa.ini, den ElagER auswertet.
#[derive(Debug, Clone, Default)]
pub struct EleLaIni {
    pub path: PathBuf,
    pub sections: HashMap<String, HashMap<String, String>>,
}

impl EleLaIni {
    pub fn load(path: &Path) -> Result<EleLaIni> {
        let bytes = std::fs::read(path).with_context(|| format!("{} nicht lesbar", path.display()))?;
        // EleLa schreibt UTF-8 mit BOM; ältere Versionen Windows-1252.
        let text = match std::str::from_utf8(&bytes) {
            Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
            Err(_) => encoding_rs::WINDOWS_1252.decode(&bytes).0.into_owned(),
        };
        let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut cur = String::new();
        for line in text.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
                continue;
            }
            if l.starts_with('[') && l.ends_with(']') {
                cur = l[1..l.len() - 1].trim().to_lowercase();
                continue;
            }
            if let Some((k, v)) = l.split_once('=') {
                // first occurrence wins, like EleLa's TIniFile
                sections
                    .entry(cur.clone())
                    .or_default()
                    .entry(k.trim().to_lowercase())
                    .or_insert_with(|| v.to_string());
            }
        }
        Ok(EleLaIni {
            path: path.to_path_buf(),
            sections,
        })
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.sections
            .get(&section.to_lowercase())
            .and_then(|s| s.get(&key.to_lowercase()))
            .map(|s| s.as_str())
            .filter(|s| !s.trim().is_empty())
    }

    pub fn dir(&self) -> PathBuf {
        self.path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
    }

    /// Baut aus `[DB]` (Zeos-Protokoll) eine Datenbank-URL.
    pub fn db_url(&self) -> Result<String> {
        let proto = self.get("DB", "Protocol").unwrap_or("sqlite-3").to_lowercase();
        let host = self.get("DB", "HostName").unwrap_or("localhost");
        let db = self.get("DB", "Database").unwrap_or("");
        let user = self.get("DB", "User").unwrap_or("");
        let pass = self.get("DB", "Password").unwrap_or("");
        let enc = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
        let cred = if user.is_empty() {
            String::new()
        } else if pass.is_empty() {
            format!("{}@", enc(user))
        } else {
            format!("{}:{}@", enc(user), enc(pass))
        };
        if proto.starts_with("sqlite") {
            let file = if db.is_empty() { "EleLa.sq3" } else { db };
            let file = file.replace('\\', "/");
            let p = Path::new(&file);
            let p = if p.is_absolute() { p.to_path_buf() } else { self.dir().join(p) };
            Ok(format!("sqlite://{}", p.display()))
        } else if proto.starts_with("postgres") {
            let port = self.get("DB", "Port").unwrap_or("5432");
            Ok(format!("postgres://{cred}{host}:{port}/{}", enc(db)))
        } else if proto.starts_with("mysql") || proto.starts_with("mariadb") {
            let port = self.get("DB", "Port").unwrap_or("3306");
            Ok(format!("mysql://{cred}{host}:{port}/{}", enc(db)))
        } else {
            bail!(
                "Das EleLa-Datenbankprotokoll '{proto}' wird von ElagER (noch) nicht unterstützt. \
                 Unterstützt: SQLite, PostgreSQL, MySQL/MariaDB."
            )
        }
    }
}

/// Sucht die EleLa.ini: explizit, neben dem Programm oder im Arbeitsverzeichnis.
pub fn find_ini(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_path_buf());
    }
    let mut cands = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            cands.push(d.join("EleLa.ini"));
        }
    }
    cands.push(PathBuf::from("EleLa.ini"));
    cands.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ini(text: &str) -> EleLaIni {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("EleLa.ini");
        std::fs::write(&p, text).unwrap();
        let i = EleLaIni::load(&p).unwrap();
        std::mem::forget(dir);
        i
    }

    #[test]
    fn sqlite_relative() {
        let i = ini("\u{feff}[DB]\nProtocol=sqlite-3\nDatabase=EleLa.sq3\n");
        let u = i.db_url().unwrap();
        assert!(u.starts_with("sqlite://") && u.ends_with("/EleLa.sq3"), "{u}");
    }

    #[test]
    fn postgres_encodes_password() {
        let i = ini("[DB]\nProtocol=postgresql\nHostName=h\nPort=5432\nDatabase=EleLa\nUser=EleLa\nPassword=a#b=c\n");
        assert_eq!(i.db_url().unwrap(), "postgres://EleLa:a%23b%3Dc@h:5432/EleLa");
    }

    #[test]
    fn firebird_rejected() {
        let i = ini("[DB]\nProtocol=firebird-3.0\n");
        assert!(i.db_url().is_err());
    }
}
