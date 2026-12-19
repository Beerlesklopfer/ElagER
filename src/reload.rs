// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Reloading the configuration of a running server (`elager-cli server reload`,
//! `POST /api/admin/reload`).
//!
//! What ElagER can take over while running, and what not:
//! - read on every request anyway (nothing to do, listed as such): the AI
//!   endpoints `[KI …]`, `[KI] Standard/Suche`, the shop API keys
//!   (`[Mouser]`, `[DigiKey]`, `[Farnell]`, `[TME]`, `[LCSC]`);
//! - applied by the reload: `[Server] CliSitzung` (lifetime of new workstation
//!   sessions);
//! - everything else ElagER evaluates (`[EleLa] Ini`, `[Server]` bind, token,
//!   proxy, TLS, users, `[Dateien]` folders, the database in the EleLa.ini) is
//!   built into the running server at the start. A reload never pretends to
//!   apply it: it compares with the values at the start and lists the keys that
//!   changed and need a restart.

use crate::settings::{ElagerIni, IniDoc};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

/// `[Server] CliSitzung`: hours a workstation session lasts.
pub const CLI_LIFETIME_KEY: (&str, &str) = ("Server", "CliSitzung");

/// Groups of keys read on every request (shown by the reload).
pub const LIVE: &[&str] = &["[KI …] (KI-Server)", "[KI] Standard, Suche", "[Mouser]", "[DigiKey]", "[Farnell]", "[TME]", "[LCSC]"];

/// Sections whose ElagER keys are fixed at the start (see the module text).
const STARTUP_SECTIONS: &[&str] = &["EleLa", "Server", "Dateien", "Rechnung"];

/// The values of the start-only keys, taken when the server started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// `[Section] Key` → value (secrets as a fingerprint, never in clear)
    values: BTreeMap<String, String>,
}

static STARTUP: OnceLock<Snapshot> = OnceLock::new();

fn is_secret(section: &str, key: &str) -> bool {
    crate::settings::ELAGER
        .iter()
        .chain(crate::settings::ELELA)
        .find(|p| p.section.eq_ignore_ascii_case(section) && p.key.eq_ignore_ascii_case(key))
        .is_some_and(|p| matches!(p.kind, crate::settings::Kind::Secret))
}

fn value_of(doc: &IniDoc, section: &str, key: &str) -> String {
    let v = doc.get(section, key).map(|v| v.trim().to_string()).unwrap_or_default();
    if is_secret(section, key) && !v.is_empty() {
        // compared, never shown
        crate::settings::fingerprint(v.as_bytes())
    } else {
        v
    }
}

impl Snapshot {
    /// The start-only keys of the ElageR.ini (`elager`) and the database keys of
    /// the EleLa.ini (`elela`, None when the server runs with `--db`).
    pub fn take(elager: &IniDoc, elela: Option<&IniDoc>) -> Snapshot {
        let mut values = BTreeMap::new();
        for p in crate::settings::ELAGER.iter().filter(|p| STARTUP_SECTIONS.contains(&p.section)) {
            if (p.section, p.key) == CLI_LIFETIME_KEY {
                continue;
            }
            values.insert(format!("[{}] {}", p.section, p.key), value_of(elager, p.section, p.key));
        }
        if let Some(e) = elela {
            for p in crate::settings::ELELA.iter().filter(|p| p.elager && p.section == "DB") {
                values.insert(format!("EleLa.ini [{}] {}", p.section, p.key), value_of(e, p.section, p.key));
            }
        }
        Snapshot { values }
    }

    /// Keys whose value differs from `other` (sorted).
    pub fn changed(&self, other: &Snapshot) -> Vec<String> {
        self.values.iter().filter(|(k, v)| other.values.get(*k) != Some(v)).map(|(k, _)| k.clone()).collect()
    }
}

fn read_doc(path: &Path) -> std::io::Result<Option<IniDoc>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(IniDoc::parse(&b))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Notes the start values (once per process; the server calls it at the start).
pub fn remember_start(elager_ini: &Path, elela_ini: Option<&Path>) {
    let e = read_doc(elager_ini).ok().flatten().unwrap_or_else(|| IniDoc::parse(b""));
    let l = elela_ini.and_then(|p| read_doc(p).ok().flatten());
    let _ = STARTUP.set(Snapshot::take(&e, l.as_ref()));
}

/// `[Server] CliSitzung` of `ini`: Ok(None) when not set, Err with the message when invalid.
pub fn cli_lifetime(ini: &ElagerIni) -> Result<Option<Duration>, String> {
    let Some(v) = ini.get(CLI_LIFETIME_KEY.0, CLI_LIFETIME_KEY.1) else { return Ok(None) };
    match v.trim().parse::<u64>() {
        Ok(h) if (1..=168).contains(&h) => Ok(Some(Duration::from_secs(h * 3600))),
        _ => Err(format!("[{}] {}={v}: Stunden von 1 bis 168 erwartet", CLI_LIFETIME_KEY.0, CLI_LIFETIME_KEY.1)),
    }
}

/// Answer of a reload.
#[derive(Debug, Serialize)]
pub struct Outcome {
    /// the file read
    pub file: String,
    /// keys applied now, with the value in force
    pub applied: Vec<String>,
    /// key groups read on every request (nothing to apply)
    pub live: Vec<&'static str>,
    /// keys changed since the start that need a restart of ElagER
    pub restart_needed: Vec<String>,
    /// problems found (invalid values; the old value stays in force)
    pub warnings: Vec<String>,
}

/// Re-reads the ElageR.ini (and the EleLa.ini for the database keys) and
/// applies what can change while running. Err: the ElageR.ini is unreadable.
pub fn apply(auth: &crate::auth::Auth, elager_ini: &Path, elela_ini: Option<&Path>) -> anyhow::Result<Outcome> {
    let ini = ElagerIni::load(elager_ini.to_path_buf())?;
    let mut out = Outcome { file: elager_ini.display().to_string(), applied: Vec::new(), live: LIVE.to_vec(), restart_needed: Vec::new(), warnings: Vec::new() };
    match cli_lifetime(&ini) {
        Ok(d) => {
            let d = d.unwrap_or(crate::auth::CLI_LIFETIME);
            auth.set_cli_lifetime(d);
            out.applied.push(format!("[{}] {} = {} h (neue Arbeitsplatz-Sitzungen)", CLI_LIFETIME_KEY.0, CLI_LIFETIME_KEY.1, auth.cli_lifetime().as_secs() / 3600));
        }
        Err(e) => out.warnings.push(format!("{e} – bisheriger Wert bleibt")),
    }
    let elela = match elela_ini.map(read_doc) {
        Some(Ok(d)) => d,
        Some(Err(e)) => {
            out.warnings.push(format!("EleLa.ini nicht lesbar: {e}"));
            None
        }
        None => None,
    };
    let now = Snapshot::take(ini.doc(), elela.as_ref());
    match STARTUP.get() {
        Some(start) => out.restart_needed = start.changed(&now),
        None => out.warnings.push("Startwerte unbekannt – geänderte Startparameter nicht prüfbar".into()),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_lists_changed_start_keys_and_hides_secrets() {
        let a = IniDoc::parse(b"[Server]\nBind=0.0.0.0:8484\nToken=alt\nCliSitzung=10\n[KI]\nStandard=x\n");
        let b = IniDoc::parse(b"[Server]\nBind=0.0.0.0:9000\nToken=neu\nCliSitzung=2\n[KI]\nStandard=y\n");
        let (sa, sb) = (Snapshot::take(&a, None), Snapshot::take(&b, None));
        // the live keys and CliSitzung are no restart reason
        assert_eq!(sa.changed(&sb), vec!["[Server] Bind".to_string(), "[Server] Token".to_string()]);
        assert!(!format!("{sa:?}").contains("alt"), "secrets only as fingerprint");
        let l1 = IniDoc::parse(b"[DB]\nDatabase=/a.sq3\n");
        let l2 = IniDoc::parse(b"[DB]\nDatabase=/b.sq3\n");
        assert_eq!(Snapshot::take(&a, Some(&l1)).changed(&Snapshot::take(&a, Some(&l2))), vec!["EleLa.ini [DB] Database".to_string()]);
    }

    #[test]
    fn reload_applies_the_cli_lifetime_and_refuses_bad_values() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("ElageR.ini");
        std::fs::write(&f, "[Server]\nCliSitzung=3\n").unwrap();
        let auth = crate::auth::Auth::new(false, false);
        let o = apply(&auth, &f, None).unwrap();
        assert_eq!(auth.cli_lifetime(), Duration::from_secs(3 * 3600));
        assert!(o.applied[0].contains("3 h"), "{o:?}");
        assert!(!o.live.is_empty());
        std::fs::write(&f, "[Server]\nCliSitzung=999\n").unwrap();
        let o = apply(&auth, &f, None).unwrap();
        assert_eq!(auth.cli_lifetime(), Duration::from_secs(3 * 3600), "a bad value keeps the old one");
        assert!(o.warnings[0].contains("1 bis 168"), "{o:?}");
        // not set: the default
        std::fs::write(&f, "[Server]\n").unwrap();
        apply(&auth, &f, None).unwrap();
        assert_eq!(auth.cli_lifetime(), crate::auth::CLI_LIFETIME);
    }
}
