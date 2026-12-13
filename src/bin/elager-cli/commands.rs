// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The commands of elager-cli.

use crate::client::{workstation, Server};
use crate::paths::{allow_entry_of, normalize_server, Paths, Settings};
use crate::store::{parse_time, Backend, Last, Session, Store};
use crate::{Cli, CliError, Cmd, ServerCmd};
use anyhow::{bail, Result};
use serde_json::{json, Value as J};
use std::time::Duration;

pub async fn run(cli: Cli, paths: Paths) -> Result<()> {
    let settings = Settings::load(&paths);
    let store = Store::open(&paths);
    match cli.cmd {
        Cmd::Login { user } => login(&paths, &store, &settings, cli.server.as_deref(), user.as_deref()).await,
        Cmd::Status => status(&paths, &store, &settings).await,
        Cmd::Logout => logout(&paths, &store, &settings).await,
        Cmd::Daemon => crate::daemon::run(paths).await,
        Cmd::Server { cmd } => {
            let server = session_server(&store, &settings, cli.server.as_deref())?;
            match cmd {
                ServerCmd::Status => server_status(&server).await,
                ServerCmd::Reload => server_reload(&server).await,
                ServerCmd::Unlock { target, force } => server_unlock(&server, &target, force).await,
            }
        }
        Cmd::OpenUrl { .. } => unreachable!("handled in main"),
    }
}

/// Local time of an RFC 3339 instant, `13.12.2026 21:00`.
pub fn shown(t: &str) -> String {
    parse_time(t).map(|t| t.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string()).unwrap_or_else(|| t.to_string())
}

/// `9 h 58 min`
pub fn span(d: Duration) -> String {
    let m = d.as_secs() / 60;
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Which server a login goes to: `--server`, else the last one, else `[Server] Url`.
pub fn login_server(flag: Option<&str>, last: &Last, settings: &Settings) -> Result<String> {
    let raw = flag.map(String::from).or_else(|| last.server.clone()).or_else(|| settings.server.clone());
    match raw {
        Some(r) => normalize_server(&r),
        None => bail!("Kein Server bekannt: elager-cli login --server https://<ElageR-Server>"),
    }
}

/// The server of the current session, with its secret; refuses without a valid
/// session (exit code 3) or when `--server` names another server.
fn session_server(store: &Store, settings: &Settings, flag: Option<&str>) -> Result<Server> {
    let Some((s, token)) = store.load() else {
        return Err(CliError::NotLoggedIn("Nicht angemeldet – bitte zuerst: elager-cli login".into()).into());
    };
    if let Some(f) = flag {
        if normalize_server(f)? != s.server {
            return Err(CliError::NotLoggedIn(format!("Angemeldet ist {} auf {}, nicht auf {f} – dort zuerst anmelden: elager-cli login --server {f}", s.user, s.server)).into());
        }
    }
    if !s.valid() {
        return Err(CliError::NotLoggedIn(format!("Sitzung auf {} ist abgelaufen ({}) – bitte neu anmelden: elager-cli login", s.server, shown(&s.expires_at))).into());
    }
    let mut srv = Server::new(&s.server, settings.ca_file()).with_token(&token);
    srv.workstation = Some(s.client.clone());
    Ok(srv)
}

/// The password: hidden from the terminal, else the first line of stdin (scripts).
fn read_password(prompt: &str) -> Result<String> {
    use std::io::{BufRead, IsTerminal};
    let stdin = std::io::stdin();
    let pw = if stdin.is_terminal() {
        crate::prompt::prompt_hidden(prompt)?
    } else {
        let mut line = String::new();
        stdin.lock().read_line(&mut line)?;
        line.trim_end_matches(['\r', '\n']).to_string()
    };
    if pw.is_empty() {
        bail!("Kein Kennwort eingegeben");
    }
    Ok(pw)
}

/// Tells a running daemon that the session changed (best effort).
async fn tell_daemon(paths: &Paths) {
    let _ = crate::ipc::ask(paths, &json!({"cmd": "refresh"}), Duration::from_secs(1)).await;
}

/// The session from a login or renewal answer.
fn session_from(server: &str, client: &str, v: &J) -> Result<Session> {
    let info = &v["session"];
    let user = info["user"]["name"].as_str().ok_or_else(|| anyhow::anyhow!("Antwort des Servers ohne Benutzer"))?;
    Ok(Session {
        server: server.to_string(),
        user: user.to_string(),
        rolle: info["user"]["rolle"].as_str().map(String::from),
        client: info["user"]["client"].as_str().unwrap_or(client).to_string(),
        expires_at: info["expires_at"].as_str().unwrap_or_default().to_string(),
        renew_until: info["renew_until"].as_str().unwrap_or_default().to_string(),
        lifetime_s: info["expires_in"].as_u64().unwrap_or(0),
        backend: Backend::File,
        token: None,
    })
}

/// `elager-cli login`
async fn login(paths: &Paths, store: &Store, settings: &Settings, flag: Option<&str>, user: Option<&str>) -> Result<()> {
    let last = store.last();
    let server = login_server(flag, &last, settings)?;
    let user = user.map(String::from).or(last.user.clone()).unwrap_or_else(whoami::username);
    // the server takes passwords only over HTTPS or from itself: never send one
    // in clear text over the network (the same rule, decided before the prompt)
    if !password_transport_ok(&server) {
        bail!("{server} ist unverschlüsselt (http://) – Kennwörter gehen nur über HTTPS oder an einen Server auf diesem Rechner: elager-cli login --server https://…");
    }
    let pw = read_password(&format!("Kennwort für {user} auf {server}: "))?;
    let client = workstation();
    let srv = Server::new(&server, settings.ca_file());
    let (code, v) = srv.raw("POST", "/api/cli/login", Some(&json!({"name": user, "password": pw, "client": client})), crate::client::TIMEOUT).await?;
    drop(pw);
    // a wrong password is no hint to run login again: the server's message as it is
    let v = match code {
        401 => bail!("{}", v["error"].as_str().unwrap_or("Benutzername oder Kennwort falsch")),
        _ => crate::client::check(code, v)?,
    };
    let token = v["token"].as_str().filter(|t| !t.is_empty()).ok_or_else(|| anyhow::anyhow!("Antwort des Servers ohne Sitzung"))?.to_string();
    let s = session_from(&server, &client, &v)?;
    // the previous session is replaced: end it on its server (best effort),
    // also on the same server – a new login never leaves an old secret valid
    if let Some((old, old_token)) = store.load() {
        if old_token != token {
            let o = Server::new(&old.server, settings.ca_file()).with_token(&old_token);
            let _ = o.raw("POST", "/api/cli/logout", None, Duration::from_secs(5)).await;
        }
        let _ = store.clear();
    }
    let backend = store.save(&s, &token)?;
    store.set_last(&Last { server: Some(server.clone()), user: Some(s.user.clone()) })?;
    tell_daemon(paths).await;
    println!(
        "Angemeldet als {}{} auf {server}, gültig bis {} (verlängerbar bis {}).",
        s.user,
        s.rolle.as_deref().map(|r| format!(" (Rolle {r})")).unwrap_or_default(),
        shown(&s.expires_at),
        shown(&s.renew_until)
    );
    if backend == Backend::File {
        println!("Sitzung abgelegt in {} (nur für diesen Benutzer lesbar).", store.session_file().display());
    }
    Ok(())
}

/// Whether `server` names this computer (loopback address or `localhost`).
fn is_loopback(server: &str) -> bool {
    let Ok(u) = url::Url::parse(server) else { return false };
    match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Whether a password may go to `server`: HTTPS, or plain HTTP to this
/// computer only (like the server's `basic_transport_ok`).
pub fn password_transport_ok(server: &str) -> bool {
    server.starts_with("https://") || (server.starts_with("http://") && is_loopback(server))
}

/// `elager-cli status`
async fn status(paths: &Paths, store: &Store, settings: &Settings) -> Result<()> {
    let daemon = crate::ipc::ask(paths, &json!({"cmd": "status"}), Duration::from_secs(1)).await.ok();
    let daemon_line = match &daemon {
        Some(d) => format!("läuft (PID {}, seit {})", d["state"]["pid"], d["state"]["since"].as_str().unwrap_or("?")),
        None => "läuft nicht (einschalten: systemctl --user enable --now elager-cli.service)".into(),
    };
    let Some(meta) = store.meta() else {
        println!("Nicht angemeldet (elager-cli login).");
        println!("Daemon:        {daemon_line}");
        return Err(CliError::NotLoggedIn(String::new()).into());
    };
    println!("Server:        {}", meta.server);
    println!("Benutzer:      {}{}", meta.user, meta.rolle.as_deref().map(|r| format!(" (Rolle {r})")).unwrap_or_default());
    println!("Arbeitsplatz:  {}", meta.client);
    let valid = meta.valid();
    if valid {
        println!("Gültig bis:    {} (noch {}), verlängerbar bis {}", shown(&meta.expires_at), span(meta.left()), shown(&meta.renew_until));
    } else {
        println!("Gültig bis:    {} – abgelaufen", shown(&meta.expires_at));
    }
    println!(
        "Ablage:        {}",
        match meta.backend {
            Backend::Keyring => "Schlüsselbund (Secret Service)".to_string(),
            Backend::File => format!("Datei {}", store.session_file().display()),
        }
    );
    // the server's word: a restart or a logout elsewhere ends the session there
    let mut confirmed = valid;
    if valid {
        match store.load() {
            None => {
                println!("Server:        Sitzungsschlüssel fehlt im Schlüsselbund – bitte neu anmelden");
                confirmed = false;
            }
            Some((_, token)) => {
                let srv = Server::new(&meta.server, settings.ca_file()).with_token(&token);
                match srv.raw("GET", "/api/cli/session", None, Duration::from_secs(5)).await {
                    Ok((200, _)) => println!("Server:        bestätigt die Sitzung"),
                    Ok((401, _)) => {
                        println!("Server:        kennt die Sitzung nicht mehr (Neustart, Abmeldung oder neues Kennwort) – bitte neu anmelden");
                        confirmed = false;
                    }
                    Ok((code, _)) => println!("Server:        antwortet mit Status {code}"),
                    Err(_) => println!("Server:        nicht erreichbar – Sitzung lokal noch gültig"),
                }
            }
        }
    }
    println!("Daemon:        {daemon_line}");
    if let Some(e) = daemon.as_ref().and_then(|d| d["state"]["last_error"].as_str()) {
        println!("               letzte Meldung: {e}");
    }
    if !confirmed {
        return Err(CliError::NotLoggedIn("Keine gültige Sitzung – bitte neu anmelden: elager-cli login".into()).into());
    }
    Ok(())
}

/// `elager-cli logout`
async fn logout(paths: &Paths, store: &Store, settings: &Settings) -> Result<()> {
    let Some(meta) = store.meta() else {
        println!("Nicht angemeldet.");
        return Ok(());
    };
    let mut note = String::new();
    if let Some((s, token)) = store.load() {
        let srv = Server::new(&s.server, settings.ca_file()).with_token(&token);
        match srv.raw("POST", "/api/cli/logout", None, Duration::from_secs(10)).await {
            Ok((200, v)) if v["revoked"] == true => {}
            Ok((200, _)) | Ok((401, _)) => note = " (dem Server war die Sitzung schon unbekannt)".into(),
            Ok((code, _)) => note = format!(" (Server antwortete mit Status {code}; die Sitzung endet dort spätestens {})", shown(&s.expires_at)),
            Err(_) => note = format!(" (Server nicht erreichbar; die Sitzung endet dort spätestens {})", shown(&s.expires_at)),
        }
    }
    store.clear()?;
    tell_daemon(paths).await;
    println!("Abgemeldet: {} auf {}{note}.", meta.user, meta.server);
    Ok(())
}

/// `elager-cli server status`
async fn server_status(srv: &Server) -> Result<()> {
    let v = srv.call("GET", "/api/admin/status", None).await?;
    print!("{}", status_text(&v));
    Ok(())
}

pub fn status_text(v: &J) -> String {
    let mut o = String::new();
    let up = Duration::from_secs(v["uptime_s"].as_u64().unwrap_or(0));
    o += &format!("ElageR {} – läuft seit {} ({})\n", v["version"].as_str().unwrap_or("?"), shown(v["started_at"].as_str().unwrap_or("")), span(up));
    o += &format!(
        "Datenbank:     {} ({}){}\n",
        v["db"].as_str().unwrap_or("?"),
        v["backend_name"].as_str().unwrap_or("?"),
        if v["readonly"] == true { ", schreibgeschützt" } else { "" }
    );
    o += &format!("Konfiguration: {}\n", v["config"].as_str().unwrap_or("?"));
    o += &format!(
        "Sitzungen:     {} Browser, {} Arbeitsplatz (Laufzeit {} h)\n",
        v["sessions"]["browser"].as_u64().unwrap_or(0),
        v["sessions"]["cli"].as_u64().unwrap_or(0),
        v["cli_lifetime_h"].as_u64().unwrap_or(0)
    );
    o += &format!("Projekt-Git:   {}\n", if v["project_git"] == true { "an" } else { "aus" });
    if let Some(l) = v["library_status"].as_object() {
        o += &format!("Bibliothek:    {}\n", serde_json::Value::Object(l.clone()));
    }
    let locks = v["folder_locks"].as_array().cloned().unwrap_or_default();
    if locks.is_empty() {
        o += "Sperren:       keine\n";
    } else {
        o += &format!("Sperren:       {}\n", locks.len());
        for l in locks {
            o += &format!(
                "  {:<24} {:<16} {}{}{}\n",
                l["path"].as_str().or(l["name"].as_str()).unwrap_or("?"),
                l["user"].as_str().unwrap_or("?"),
                l["since"].as_str().unwrap_or(""),
                l["project_id"].as_i64().map(|p| format!("  Projekt #{p}")).unwrap_or_default(),
                l["workstation"].as_str().map(|w| format!("  Arbeitsplatz {w}")).unwrap_or_default()
            );
        }
    }
    o
}

/// `elager-cli server reload`
async fn server_reload(srv: &Server) -> Result<()> {
    let v = srv.call("POST", "/api/admin/reload", None).await?;
    print!("{}", reload_text(&v));
    Ok(())
}

pub fn reload_text(v: &J) -> String {
    let list = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>()).unwrap_or_default();
    let mut o = format!("Konfiguration neu gelesen: {}\n", v["file"].as_str().unwrap_or("?"));
    for a in list("applied") {
        o += &format!("  übernommen:    {a}\n");
    }
    let live = list("live");
    if !live.is_empty() {
        o += &format!("  ohnehin bei jeder Anfrage gelesen: {}\n", live.join(", "));
    }
    let restart = list("restart_needed");
    if restart.is_empty() {
        o += "  Keine geänderten Startparameter – kein Neustart nötig.\n";
    } else {
        o += "  Geändert seit dem Start, wirkt erst nach einem Neustart von ElageR (sudo systemctl restart elager-server):\n";
        for r in restart {
            o += &format!("    {r}\n");
        }
    }
    for w in list("warnings") {
        o += &format!("  Warnung: {w}\n");
    }
    o
}

/// The query of `server unlock`: a project ID or a path below /dav/.
pub fn unlock_query(target: &str, force: bool) -> Result<String> {
    let t = target.trim();
    let mut q = if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) && !t.starts_with('0') {
        format!("project={t}")
    } else if t.starts_with("/dav/") || t.starts_with("https://") || t.starts_with("http://") {
        format!("path={}", url::form_urlencoded::byte_serialize(t.as_bytes()).collect::<String>())
    } else {
        bail!("Projekt-ID (Zahl) oder Pfad unter /dav/ erwartet, z. B. 12 oder /dav/projects/Netzteil/");
    };
    if force {
        q.push_str("&force=1");
    }
    Ok(q)
}

/// `elager-cli server unlock`
async fn server_unlock(srv: &Server, target: &str, force: bool) -> Result<()> {
    let q = unlock_query(target, force)?;
    let v = srv.call("DELETE", &format!("/api/folder-lock?{q}"), None).await?;
    if v["released"] == true {
        let l = &v["lock"];
        println!(
            "Sperre aufgehoben: {} (gesperrt von {}{}, seit {}).",
            l["path"].as_str().or(l["name"].as_str()).unwrap_or(target),
            l["user"].as_str().unwrap_or("?"),
            l["workstation"].as_str().map(|w| format!(", Arbeitsplatz {w}")).unwrap_or_default(),
            l["since"].as_str().unwrap_or("?")
        );
    } else {
        println!("{target} war nicht gesperrt.");
    }
    Ok(())
}

/// `elager-cli open-url`: the allowlist is `[KiCad] Server` of the elager-cli.ini,
/// that of an ElageR.ini of a former local installation, and the server logged in to.
pub fn open_url(paths: &Paths, _flag: Option<&str>, link: &str) -> Result<()> {
    let settings = Settings::load(paths);
    let mut entries = settings.kicad_servers.clone();
    let mut sources = vec![format!("[KiCad] Server in {}", paths.ini().display())];
    if let Some(legacy) = paths.legacy_ini.as_deref().filter(|p| p.is_file()) {
        let more = crate::paths::Ini::load(legacy).list(crate::linkhelper::ALLOW_SECTION, crate::linkhelper::ALLOW_KEY);
        if !more.is_empty() {
            entries.extend(more);
            sources.push(format!("[KiCad] Server in {}", legacy.display()));
        }
    }
    if let Some(e) = Store::open(paths).meta().filter(|s| s.valid()).and_then(|s| allow_entry_of(&s.server)) {
        entries.push(e);
        sources.push("der angemeldete Server".into());
    }
    let source = sources.join(", ");
    crate::linkhelper::run(link, &crate::linkhelper::Allow { entries: &entries, source: &source })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_and_queries() {
        assert_eq!(span(Duration::from_secs(9 * 3600 + 58 * 60 + 5)), "9 h 58 min");
        assert_eq!(span(Duration::from_secs(120)), "2 min");
        assert_eq!(span(Duration::from_secs(7200)), "2 h");
        assert_eq!(unlock_query("12", false).unwrap(), "project=12");
        assert_eq!(unlock_query("12", true).unwrap(), "project=12&force=1");
        assert_eq!(unlock_query("/dav/projects/Mein Projekt/", false).unwrap(), "path=%2Fdav%2Fprojects%2FMein+Projekt%2F");
        for bad in ["", "012", "Netzteil", "/etc/passwd"] {
            assert!(unlock_query(bad, false).is_err(), "{bad}");
        }
        let last = Last { server: Some("https://alt.lan".into()), user: None };
        let s = Settings { server: Some("https://ini.lan".into()), ..Default::default() };
        assert_eq!(login_server(Some("https://neu.lan/"), &last, &s).unwrap(), "https://neu.lan");
        assert_eq!(login_server(None, &last, &s).unwrap(), "https://alt.lan");
        assert_eq!(login_server(None, &Last::default(), &s).unwrap(), "https://ini.lan");
        assert!(login_server(None, &Last::default(), &Settings::default()).is_err());
        assert!(is_loopback("http://127.0.0.1:8484") && is_loopback("http://localhost") && is_loopback("http://[::1]:80"));
        assert!(!is_loopback("http://e.lan:8484"));
        assert!(is_loopback("http://[::1]") && !is_loopback("http://127.0.0.1.evil.example"));
        assert!(password_transport_ok("https://e.lan") && password_transport_ok("http://127.0.0.1:8484"));
        assert!(!password_transport_ok("http://e.lan") && !password_transport_ok("http://192.168.1.5:8484"));
        let r = reload_text(&json!({"file": "/etc/elager/ElageR.ini", "applied": ["[Server] CliSitzung = 10 h"], "live": ["[Mouser]"], "restart_needed": ["[Server] Bind"], "warnings": []}));
        assert!(r.contains("übernommen:    [Server] CliSitzung") && r.contains("Neustart") && r.contains("[Server] Bind"), "{r}");
        let r = reload_text(&json!({"file": "x", "applied": [], "live": [], "restart_needed": [], "warnings": ["kaputt"]}));
        assert!(r.contains("kein Neustart nötig") && r.contains("Warnung: kaputt"), "{r}");
        let t = status_text(&json!({"version": "0.2.0", "uptime_s": 3700, "started_at": "2026-12-13T10:00:00Z", "db": "sqlite://x", "backend_name": "SQLite", "sessions": {"browser": 1, "cli": 2}, "cli_lifetime_h": 10, "folder_locks": [{"path": "/dav/p/N/", "user": "Anna", "since": "13.12.2026", "project_id": 3, "workstation": "PC-A"}]}));
        assert!(t.contains("1 h 1 min") && t.contains("2 Arbeitsplatz") && t.contains("Projekt #3") && t.contains("PC-A"), "{t}");
    }
}
