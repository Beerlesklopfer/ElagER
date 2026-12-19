// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The commands of elager-cli.

use crate::client::{workstation, Server};
use crate::paths::{allow_entry_of, normalize_server, Paths, Settings};
use crate::store::{parse_time, Backend, Last, Session, Store};
use crate::{Cli, CliError, Cmd, LibraryCmd, ProjectsCmd, ServerCmd};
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
        Cmd::Library { cmd } => match cmd {
            LibraryCmd::Status => library_status(&paths, &settings).await,
            LibraryCmd::Clone => library_clone(&paths, &session_creds(&store, &settings, cli.server.as_deref())?, &settings).await,
            LibraryCmd::Sync => library_sync(&paths, &session_creds(&store, &settings, cli.server.as_deref())?, &settings).await,
            LibraryCmd::Import { ordner } => library_import(&paths, &session_creds(&store, &settings, cli.server.as_deref())?, &settings, &ordner).await,
            LibraryCmd::Setup { apply, kicad_version, kicad_closed, keep_stale, .. } => library_setup(&paths, &settings, apply, kicad_version.as_deref(), kicad_closed, keep_stale).await,
            LibraryCmd::Httplib { apply, kicad_version, kicad_closed, .. } => {
                library_httplib(&paths, &session_server(&store, &settings, cli.server.as_deref())?, apply, kicad_version.as_deref(), kicad_closed).await
            }
        },
        Cmd::Projects { cmd } => match cmd {
            ProjectsCmd::Status => projects_status(&paths).await,
            ProjectsCmd::Push { id, variant } => projects_push(&paths, &session_creds(&store, &settings, cli.server.as_deref())?, id, line_arg(variant.as_deref())?.as_deref()).await,
            ProjectsCmd::Discard { id, variant, yes, force } => {
                projects_discard(&paths, &session_creds(&store, &settings, cli.server.as_deref())?, id, line_arg(variant.as_deref())?.as_deref(), yes, force).await
            }
        },
        Cmd::RegisterUrl { remove } => {
            println!("{}", crate::desktop::register_url(remove)?);
            Ok(())
        }
        Cmd::Autostart { action } => {
            println!("{}", crate::desktop::autostart(&action)?);
            Ok(())
        }
        Cmd::OpenUrl { .. } => unreachable!("handled in main"),
    }
}

/// The session as git and the sync need it (refused like [`session_server`]).
fn session_creds(store: &Store, settings: &Settings, flag: Option<&str>) -> Result<crate::gitc::Creds> {
    let srv = session_server(store, settings, flag)?;
    let meta = store.meta().ok_or_else(|| CliError::NotLoggedIn("Nicht angemeldet – bitte zuerst: elager-cli login".into()))?;
    Ok(crate::gitc::Creds {
        server: srv.base.clone(),
        token: srv.token.clone().unwrap_or_default(),
        user: meta.user,
        workstation: meta.client,
        ca: settings.ca.clone(),
        ca_http: settings.ca_file(),
    })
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
        None => bail!("Kein Server bekannt: elager-cli login --server https://<ElagER-Server>"),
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
                        println!("Server:        kennt die Sitzung nicht mehr (abgemeldet, neues Kennwort, Benutzer gesperrt oder Server ohne gespeicherte Sitzungen neu gestartet) – lokal gilt sie nicht mehr, bitte neu anmelden");
                        confirmed = false;
                        // the daemon asks the server again now and stops using the session
                        tell_daemon(paths).await;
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
    if let Some(l) = daemon.as_ref().map(|d| &d["library"]).filter(|l| l["state"].is_string()) {
        println!("Bibliothek:    {}", library_state_text(l));
    }
    let left = crate::projsync::leftovers(paths);
    if !left.is_empty() {
        println!("Projekte:      {} Kopie(n) offen oder nicht hochgeladen (elager-cli projects status)", left.len());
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
    o += &format!("ElagER {} – läuft seit {} ({})\n", v["version"].as_str().unwrap_or("?"), shown(v["started_at"].as_str().unwrap_or("")), span(up));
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
        o += "  Geändert seit dem Start, wirkt erst nach einem Neustart von ElagER (sudo systemctl restart elager-server):\n";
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

/// One line for the daemon's library state.
pub fn library_state_text(l: &J) -> String {
    let st = match l["state"].as_str().unwrap_or("") {
        "bereit" => "abgeglichen",
        "konflikt" => "KONFLIKT – Abgleich angehalten",
        "fehler" => "Fehler",
        "aus" => "automatischer Abgleich aus",
        "nicht_angemeldet" => "wartet auf Anmeldung",
        "keine_bibliothek" => "Server führt keine Bibliothek",
        "kein_klon" => "Ordner ist kein Klon",
        "" => "startet",
        o => o,
    };
    let mut t = format!("{st} ({})", l["dir"].as_str().unwrap_or("?"));
    if let Some(d) = l["detail"].as_str() {
        t += &format!(" – {d}");
    }
    if let Some(s) = l["last_sync"].as_str() {
        t += &format!(", zuletzt {s}");
    }
    t
}

/// `elager-cli library clone`
async fn library_clone(paths: &Paths, creds: &crate::gitc::Creds, settings: &Settings) -> Result<()> {
    let v = creds.api().call("GET", "/api/info", None).await?;
    if v["library_git_url"].is_null() {
        bail!("Der Server {} führt keine Bibliothek ([Dateien] Library in seiner ElageR.ini)", creds.server);
    }
    let dir = settings.library(paths);
    if dir.join(".git").is_dir() {
        println!("Bibliothek ist schon geklont: {}", dir.display());
        return Ok(());
    }
    let (d, c) = (dir.clone(), creds.clone());
    tokio::task::spawn_blocking(move || crate::libsync::clone(&d, &c)).await??;
    println!("Bibliothek geklont nach {}.", dir.display());
    println!("KiCad findet sie als ${{ELAGER_LIB}}, wenn elager-cli KiCad startet (sonst ELAGER_LIB={} setzen).", dir.display());
    print_unregistered(&dir).await;
    Ok(())
}

/// The hint when the clone has libraries KiCad does not know yet, or KiCad's
/// tables have entries whose library is gone from the clone (never applied).
async fn print_unregistered(dir: &std::path::Path) {
    let d = dir.to_path_buf();
    if let Ok(p) = tokio::task::spawn_blocking(move || crate::kicadsetup::pending(&d)).await {
        if !p.is_empty() {
            println!("Hinweis: {}.", crate::kicadsetup::hint(&p));
        }
    }
}

/// `elager-cli library setup [--dry-run|--apply] [--keep-stale]`
async fn library_setup(paths: &Paths, settings: &Settings, apply: bool, version: Option<&str>, kicad_closed: bool, keep_stale: bool) -> Result<()> {
    let lib = settings.library(paths);
    if !lib.join(".git").is_dir() {
        bail!("{} ist noch kein Klon der Bibliothek – zuerst: elager-cli library clone", lib.display());
    }
    let version = version.map(String::from);
    // no clone being made and no sync running while the plan is made and
    // carried out: a half-made clone must not make every entry look stale
    let (plan, running, _locks) = tokio::task::spawn_blocking(move || -> Result<_> {
        let clone_lock = crate::libsync::clone_lock(&lib)?;
        let sync_lock = crate::gitc::lock_repo(&lib, true)?.ok_or_else(|| anyhow::anyhow!("Ein Abgleich der Bibliothek läuft gerade – bitte gleich erneut"))?;
        let (dir, kicad) = crate::kicadsetup::find_config(version.as_deref())?;
        Ok((crate::kicadsetup::plan(&dir, &kicad, &lib, keep_stale)?, crate::projsync::kicad_running(), (clone_lock, sync_lock)))
    })
    .await??;
    print!("{}", crate::kicadsetup::describe(&plan));
    let clashes = plan.sym.clashes.len() + plan.fp.clashes.len();
    if !plan.changes() {
        println!("Nichts zu ändern – KiCad ist schon auf die Bibliothek eingerichtet.");
        if clashes > 0 {
            println!("{clashes} Bibliothek(en) mit gleichem Namen und anderem Pfad wurden nicht angetastet (siehe „!“).");
        }
        return Ok(());
    }
    if !apply {
        println!("Probelauf – nichts geändert. Übernehmen mit: elager-cli library setup --apply");
        if running {
            println!("Achtung: KiCad läuft – vor --apply alle KiCad-Fenster schließen.");
        }
        return Ok(());
    }
    let backups = tokio::task::spawn_blocking(move || crate::kicadsetup::apply(&plan, kicad_closed)).await??;
    for b in &backups {
        println!("Sicherung: {}", b.display());
    }
    println!("KiCad ist eingerichtet; die Bibliotheken erscheinen beim nächsten Start von KiCad.");
    if clashes > 0 {
        println!("{clashes} Bibliothek(en) mit gleichem Namen und anderem Pfad wurden nicht angetastet (siehe „!“).");
    }
    Ok(())
}

/// Where `library httplib` keeps the `.kicad_httplib` (it holds the user's
/// read key: in the private data folder, never in the library clone, which is
/// shared through git).
pub fn httplib_path(paths: &Paths) -> std::path::PathBuf {
    paths.data_dir.join("kicad").join("ElageR.kicad_httplib")
}

/// `elager-cli library httplib [--dry-run|--apply]`
async fn library_httplib(paths: &Paths, server: &Server, apply: bool, version: Option<&str>, kicad_closed: bool) -> Result<()> {
    let file = server.call("GET", "/api/kicad/httplib", None).await?;
    if file["source"]["root_url"].as_str().is_none_or(|u| !u.starts_with("http")) {
        bail!("Der Server {} hat keine gültige KiCad-Bibliothek geliefert", server.base);
    }
    let path = httplib_path(paths);
    let mut text = serde_json::to_string_pretty(&file)?;
    text.push('\n');
    let unchanged = std::fs::read_to_string(&path).is_ok_and(|t| t == text);
    let (version, p) = (version.map(String::from), path.clone());
    let plan = tokio::task::spawn_blocking(move || -> Result<_> {
        let (dir, kicad) = crate::kicadsetup::find_config(version.as_deref())?;
        crate::kicadsetup::plan_httplib(&dir, &kicad, &p)
    })
    .await??;
    println!("Datei:      {}{}", path.display(), if unchanged { " (aktuell)" } else if path.exists() { " (wird erneuert)" } else { " (wird angelegt)" });
    print!("{}", crate::kicadsetup::describe_httplib(&plan));
    // another library under the same nickname: nothing is written, exit code 1
    crate::kicadsetup::check_httplib_clash(&plan)?;
    if !apply {
        if !unchanged || plan.changes() {
            println!("Probelauf – nichts geändert. Übernehmen mit: elager-cli library httplib --apply");
        } else {
            println!("Nichts zu ändern – KiCad kennt das Lager schon als Bibliothek „{}“.", crate::kicadsetup::HTTP_NICK);
        }
        return Ok(());
    }
    if !unchanged {
        let dir = path.parent().expect("file in a folder");
        crate::paths::private_dir(dir)?;
        write_private(&path, text.as_bytes())?;
        println!("Geschrieben: {}", path.display());
    }
    if plan.changes() {
        let backups = tokio::task::spawn_blocking(move || crate::kicadsetup::apply(&plan, kicad_closed)).await??;
        for b in &backups {
            println!("Sicherung: {}", b.display());
        }
        println!("Eingetragen; die Bibliothek „{}“ erscheint beim nächsten Start von KiCad.", crate::kicadsetup::HTTP_NICK);
    }
    Ok(())
}

/// Writes `bytes` to `path` readable by this user only (it holds a key),
/// through a temporary file and a rename.
fn write_private(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("kicad_httplib.tmp");
    // a leftover temporary file (crash) would keep its wider rights: start fresh
    match std::fs::remove_file(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(anyhow::anyhow!("{}: {e}", tmp.display())),
        _ => {}
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp).map_err(|e| anyhow::anyhow!("{}: {e}", tmp.display()))?;
    // the mode above is masked by the umask only to fewer rights; make sure before the key goes in
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    Ok(())
}

/// `elager-cli library status`
async fn library_status(paths: &Paths, settings: &Settings) -> Result<()> {
    let dir = settings.library(paths);
    println!("Ordner:        {}", dir.display());
    println!("Automatisch:   {}", if settings.library_auto() { "ja (nach dem Speichern und regelmäßig)" } else { "nein ([Bibliothek] Automatisch=nein)" });
    let daemon = crate::ipc::ask(paths, &json!({"cmd": "status"}), Duration::from_secs(1)).await.ok();
    if !dir.join(".git").is_dir() {
        println!("Klon:          keiner (elager-cli library clone)");
    } else {
        let d = dir.clone();
        let info = tokio::task::spawn_blocking(move || -> (Option<String>, Option<(u64, u64)>, usize, Option<String>) {
            let branch = crate::gitc::branch(&d);
            let ab = crate::gitc::ahead_behind(&d, "origin/main");
            let changed = crate::gitc::run(&d, None, &["status", "--porcelain", "-z", "--untracked-files=all"], crate::gitc::LOCAL)
                .map(|o| o.stdout.split(|b| *b == 0).filter(|l| l.len() > 3 && !crate::gitpaths::withheld_import(&String::from_utf8_lossy(&l[3..]))).count())
                .unwrap_or(0);
            let url = crate::gitc::run(&d, None, &["remote", "get-url", "origin"], crate::gitc::LOCAL).ok().filter(|o| o.ok).map(|o| o.text());
            (branch, ab, changed, url)
        })
        .await?;
        println!("Server:        {}", info.3.unwrap_or_else(|| "?".into()));
        println!("Zweig:         {}", info.0.unwrap_or_else(|| "(losgelöst)".into()));
        match info.1 {
            Some((0, 0)) => println!("Stand:         wie zuletzt vom Server geholt"),
            Some((a, b)) => println!("Stand:         {a} Commit(s) nicht hochgeladen, {b} vom Server noch nicht übernommen"),
            None => println!("Stand:         vom Server noch nichts geholt"),
        }
        println!("Geändert:      {} Datei(en) noch nicht committet", info.2);
    }
    let mut conflict = false;
    if let Ok(note) = std::fs::read_to_string(paths.library_conflict_file()) {
        conflict = true;
        println!("KONFLIKT:      {}", note.trim());
        println!("Lösen:         cd {} && git rebase origin/main", dir.display());
        println!("               (Konflikte in den Dateien lösen, git add <Datei>, git rebase --continue;");
        println!("               der Stand des Servers ist schon geholt, das geht ohne Netz), danach: elager-cli library sync");
    }
    match daemon.as_ref().map(|d| &d["library"]).filter(|l| l["state"].is_string()) {
        Some(l) => println!("Daemon:        {}", library_state_text(l)),
        None => println!("Daemon:        läuft nicht – kein automatischer Abgleich"),
    }
    if let Some(c) = daemon.as_ref().and_then(|d| d["library"]["last_commit"].as_str()) {
        println!("Letzter Commit: {c}");
    }
    if let Some(w) = daemon.as_ref().and_then(|d| d["library"]["watch"].as_str()) {
        println!("Beobachtung:   {w}");
    }
    println!("KiCad:         ${{ELAGER_LIB}} = {} (setzt elager-cli beim Start von KiCad)", dir.display());
    if conflict {
        bail!("Abgleich der Bibliothek ist wegen eines Konflikts angehalten");
    }
    Ok(())
}

fn print_outcome(o: &crate::libsync::Outcome) {
    if let Some(m) = &o.committed {
        println!("Committet: {m}");
    }
    if let Some(d) = &o.deferred {
        println!("Änderungen vom Server noch nicht übernommen: {d}.");
        return;
    }
    println!(
        "{}",
        match (o.pulled, o.pushed) {
            (false, false) => "Bibliothek ist auf dem Stand des Servers.",
            (true, false) => "Änderungen vom Server übernommen.",
            (false, true) => "Hochgeladen.",
            (true, true) => "Änderungen vom Server übernommen und hochgeladen.",
        }
    );
}

/// `elager-cli library sync`
async fn library_sync(paths: &Paths, creds: &crate::gitc::Creds, settings: &Settings) -> Result<()> {
    let dir = settings.library(paths);
    let (p, d, c) = (paths.clone(), dir.clone(), creds.clone());
    match tokio::task::spawn_blocking(move || crate::libsync::sync(&p, &d, &c, true)).await? {
        Ok(o) => {
            print_outcome(&o);
            if o.pulled || o.committed.is_some() {
                print_unregistered(&dir).await;
            }
            Ok(())
        }
        Err(e) if e.kind == crate::libsync::Kind::Conflict => {
            bail!("{e}\nLösen: cd {} && git rebase origin/main (Konflikte lösen, git add, git rebase --continue), danach erneut: elager-cli library sync", dir.display())
        }
        Err(e) if e.kind == crate::libsync::Kind::Network => Err(CliError::Unreachable(e.msg).into()),
        Err(e) => bail!("{e}"),
    }
}

/// `elager-cli library import <ordner>`
async fn library_import(paths: &Paths, creds: &crate::gitc::Creds, settings: &Settings, src: &std::path::Path) -> Result<()> {
    let dir = settings.library(paths);
    let (p, d, c, s) = (paths.clone(), dir.clone(), creds.clone(), src.to_path_buf());
    let (n, r) = tokio::task::spawn_blocking(move || crate::libsync::import(&p, &d, &s, &c)).await??;
    println!("{n} Datei(en) aus {} in die Bibliothek kopiert.", src.display());
    match r {
        Ok(o) => {
            print_outcome(&o);
            print_unregistered(&dir).await;
            Ok(())
        }
        Err(e) => bail!("Kopiert, aber nicht abgeglichen: {e} (später: elager-cli library sync)"),
    }
}

/// Folders the daemon is working on (KiCad open, push running).
async fn daemon_active(paths: &Paths) -> Vec<String> {
    crate::ipc::ask(paths, &json!({"cmd": "status"}), Duration::from_secs(1))
        .await
        .ok()
        .and_then(|d| d["projects"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()))
        .unwrap_or_default()
}

/// `--variant`: a variant name, `main` or none for the main line.
fn line_arg(v: Option<&str>) -> Result<Option<String>> {
    match v {
        None => Ok(None),
        Some(v) => crate::linkhelper::parse_variant(v.trim()).map_err(|_| anyhow::anyhow!("--variant: Variantenname aus Buchstaben, Ziffern, - und _ (höchstens 32 Zeichen)")),
    }
}

/// `--variant <Name>` for a command line naming a copy (empty for the main line).
fn variant_opt(m: &crate::projsync::Checkout) -> String {
    m.variant.as_deref().map(|v| format!(" --variant {v}")).unwrap_or_default()
}

/// `elager-cli projects status`
async fn projects_status(paths: &Paths) -> Result<()> {
    let left = crate::projsync::leftovers(paths);
    if left.is_empty() {
        println!("Keine Projektkopien auf diesem Arbeitsplatz.");
        return Ok(());
    }
    let active = daemon_active(paths).await;
    let recover = |dir: &std::path::Path| {
        println!("       Nicht hochgeladene Commits: git -C '{}' log --oneline @{{u}}..HEAD", dir.display());
        println!("       Geänderte Dateien:          git -C '{}' status --ignored", dir.display());
        println!("       Die Änderungen von Hand übernehmen (z. B. in einer frischen Kopie), danach den Ordner löschen.");
    };
    for (dir, m) in left {
        let busy = active.contains(&dir.display().to_string());
        if crate::projsync::is_rescued(&dir) {
            match &m {
                Some(m) => println!("#{:<5} {}  –  beiseitegelegt (wird nicht automatisch hochgeladen)", m.project, m.name),
                None => println!("?      beiseitegelegte Kopie ohne Zustand"),
            }
            if let Some(e) = m.as_ref().and_then(|m| m.error.as_ref()) {
                println!("       Grund: {e}");
            }
            println!("       Ordner: {}", dir.display());
            recover(&dir);
            if let Some((id, v)) = crate::projsync::rescued_line(&dir) {
                println!("       Verwerfen: elager-cli projects discard {id}{}", v.map(|v| format!(" --variant {v}")).unwrap_or_default());
            }
            continue;
        }
        if crate::projsync::is_readonly_rescued(&dir) {
            match &m {
                Some(m) => println!("#{:<5} {}  –  nur lesen, aufbewahrt: neue Dateien in der Kopie", m.project, m.name),
                None => println!("?      aufbewahrte Nur-lesen-Kopie ohne Zustand"),
            }
            if let Some(e) = m.as_ref().and_then(|m| m.error.as_ref()) {
                println!("       {e}");
            }
            println!("       Ordner: {}", dir.display());
            println!("       Neue Dateien:  git -C '{}' status --ignored", dir.display());
            println!("       Die Dateien bei Bedarf herauskopieren, danach den Ordner löschen; er wird nie hochgeladen oder automatisch gelöscht.");
            continue;
        }
        if let Some(m) = m.as_ref().filter(|m| m.readonly) {
            let st = if busy { "nur lesen – KiCad offen" } else { "nur lesen – wird gelöscht, sobald der Daemon sie sieht" };
            println!("#{:<5} {}  –  {st}", m.project, m.name);
            if let Some(v) = &m.variant {
                println!("       Variante {v}");
            }
            println!("       Server {}, geöffnet {}; wird nie hochgeladen", m.server, m.opened);
            println!("       Kopie: {}", dir.display());
            continue;
        }
        match m {
            Some(m) => {
                let st = match (busy, m.state.as_str()) {
                    (true, "offen") => "KiCad offen",
                    (true, _) => "wird hochgeladen",
                    (false, "offen") => "offen (Daemon beobachtet sie nicht – läuft er?)",
                    (false, "beendet") => "KiCad beendet, noch nicht hochgeladen",
                    (false, "fehler") => "nicht hochgeladen",
                    (false, "gerettet") => "beiseitegelegt",
                    (false, o) => o,
                };
                println!("#{:<5} {}  –  {st}", m.project, m.name);
                if let Some(v) = &m.variant {
                    println!("       Variante {v} (Zweig {})", m.branch);
                }
                println!("       Server {}, geöffnet {}, Arbeitsplatz {}", m.server, m.opened, m.workstation);
                if let Some(e) = &m.error {
                    println!("       Fehler: {e}");
                }
                println!("       Kopie: {}", dir.display());
                if !busy {
                    let v = variant_opt(&m);
                    println!("       Hochladen: elager-cli projects push {}{v}   Verwerfen: elager-cli projects discard {}{v}", m.project, m.project);
                }
            }
            None => {
                println!("?      {} – ohne Zustand (abgebrochener Klon oder beschädigte Zustandsdatei); wird nicht automatisch hochgeladen oder gelöscht", dir.display());
                recover(&dir);
            }
        }
    }
    Ok(())
}

/// The copy of line `variant` (None: main line) of project `id` on the
/// session's server (the read-only one `<id>.ro` only when `readonly_ok` and
/// there is no other); refuses while the daemon works on it.
async fn leftover(paths: &Paths, creds: &crate::gitc::Creds, id: i64, variant: Option<&str>, readonly_ok: bool) -> Result<std::path::PathBuf> {
    let mut dir = crate::projsync::checkout_dir(paths, &creds.server, id, variant);
    if crate::projsync::load_meta(&dir).is_none() {
        let ro = crate::projsync::readonly_dir(paths, &creds.server, id, variant);
        let what = variant.map(|v| format!(" (Variante {v})")).unwrap_or_default();
        match crate::projsync::load_meta(&ro) {
            Some(m) if !readonly_ok => bail!("{}", crate::projsync::readonly_refusal(&m)),
            Some(_) => dir = ro,
            None => bail!("Keine Kopie von Projekt #{id}{what} (Server {}) auf diesem Arbeitsplatz", creds.server),
        }
    }
    if daemon_active(paths).await.contains(&dir.display().to_string()) {
        bail!("Projekt #{id} ist noch in KiCad offen (oder wird gerade hochgeladen) – erst KiCad schließen");
    }
    Ok(dir)
}

/// `elager-cli projects push <id> [--variant <Name>]`
async fn projects_push(paths: &Paths, creds: &crate::gitc::Creds, id: i64, variant: Option<&str>) -> Result<()> {
    let dir = leftover(paths, creds, id, variant, false).await?;
    let msg = crate::projsync::finish(paths, &dir, creds, true, false).await?;
    println!("{msg}.");
    Ok(())
}

/// Asks at the terminal (j/N); without a terminal Err with `refusal`.
fn confirm(question: &str, refusal: &str) -> Result<bool> {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        bail!("{refusal}");
    }
    print!("{question} [j/N] ");
    std::io::stdout().flush()?;
    let mut a = String::new();
    std::io::stdin().lock().read_line(&mut a)?;
    Ok(matches!(a.trim().to_lowercase().as_str(), "j" | "ja" | "y" | "yes"))
}

/// Lists what a rescued copy still holds (commits, files) for `projects discard`.
pub fn unsaved_text(dir: &std::path::Path, u: &crate::projsync::Unsaved) -> String {
    let mut out = format!("  {}\n", dir.display());
    if u.commits.is_empty() && u.files.is_empty() {
        out += "    nichts, was der Server nicht hat\n";
    }
    if !u.commits.is_empty() {
        out += &format!("    {} nicht hochgeladene(r) Commit(s):\n", u.commits.len());
        for c in u.commits.iter().take(20) {
            out += &format!("      {c}\n");
        }
        if u.commits.len() > 20 {
            out += &format!("      … und {} weitere\n", u.commits.len() - 20);
        }
    }
    if !u.files.is_empty() {
        out += &format!("    {} nicht hochgeladene Datei(en): {}\n", u.files.len(), crate::gitc::files_summary(&u.files));
    }
    out
}

/// `projects discard <id>` without a normal or read-only copy: the copies of
/// the project moved aside (`<id>.rescued-…`). Shows what each still holds,
/// refuses copies with commits the server lacks unless `force`, asks unless `yes`.
fn discard_rescued(paths: &Paths, creds: &crate::gitc::Creds, id: i64, variant: Option<&str>, yes: bool, force: bool) -> Result<bool> {
    // only this line's copies (main: `<id>.rescued-…`, variant: `<id>@<Name>.rescued-…`)
    let dirs = crate::projsync::rescued_dirs(paths, &creds.server, id, variant);
    if dirs.is_empty() {
        return Ok(false);
    }
    let found: Vec<_> = dirs.iter().map(|d| (d.clone(), crate::projsync::unsaved(d))).collect();
    match variant {
        Some(v) => println!("Beiseitegelegte Kopie(n) von Projekt #{id}, Variante {v}:"),
        None => println!("Beiseitegelegte Kopie(n) von Projekt #{id}:"),
    }
    for (d, u) in &found {
        print!("{}", unsaved_text(d, u));
    }
    let with_commits = found.iter().filter(|(_, u)| !u.commits.is_empty()).count();
    if with_commits > 0 && !force {
        bail!(
            "{with_commits} Kopie(n) enthalten Commits, die der Server nicht hat – nichts gelöscht. Erst sichern (z. B. git -C <Ordner> log -p @{{u}}..HEAD) oder mit --force trotzdem löschen"
        );
    }
    if !yes && !confirm(&format!("{} beiseitegelegte Kopie(n) mit allem oben Genannten löschen?", found.len()), "Verwerfen löscht nicht hochgeladene Änderungen – ohne Terminal nur mit --yes")? {
        println!("Nichts geändert.");
        return Ok(true);
    }
    for (d, _) in &found {
        crate::projsync::remove_rescued(paths, d, force)?;
        println!("Gelöscht: {}", d.display());
    }
    Ok(true)
}

/// `elager-cli projects discard <id> [--variant <Name>]`
async fn projects_discard(paths: &Paths, creds: &crate::gitc::Creds, id: i64, variant: Option<&str>, yes: bool, force: bool) -> Result<()> {
    // no normal or read-only copy: the rescued ones, if any
    let normal = crate::projsync::load_meta(&crate::projsync::checkout_dir(paths, &creds.server, id, variant)).is_some()
        || crate::projsync::load_meta(&crate::projsync::readonly_dir(paths, &creds.server, id, variant)).is_some();
    if !normal && discard_rescued(paths, creds, id, variant, yes, force)? {
        return Ok(());
    }
    let dir = leftover(paths, creds, id, variant, true).await?;
    let name = crate::projsync::load_meta(&dir).map(|m| m.name).unwrap_or_default();
    if !yes
        && !crate::projsync::is_readonly_name(&dir)
        && !confirm(
            &format!("Kopie von Projekt #{id} „{name}“ mit allen nicht hochgeladenen Änderungen löschen und die Sperre freigeben?"),
            "Verwerfen löscht nicht hochgeladene Änderungen – ohne Terminal nur mit --yes",
        )?
    {
        println!("Nichts geändert.");
        return Ok(());
    }
    let msg = crate::projsync::discard(paths, &dir, creds).await?;
    println!("{msg}.");
    let more = crate::projsync::rescued_dirs(paths, &creds.server, id, variant);
    if !more.is_empty() {
        let opt = variant.map(|v| format!(" --variant {v}")).unwrap_or_default();
        println!("Dazu {} beiseitegelegte Kopie(n); nochmals verwerfen löscht sie: elager-cli projects discard {id}{opt}", more.len());
    }
    Ok(())
}

/// What the daemon did with an `open_project` request.
enum Opened {
    Done(String),
    /// no repository on the server: the WebDAV way
    NoGit(String),
    /// someone else holds the lock (message names the holder)
    Locked(String),
}

/// Hands a project link to the daemon (starting it when none runs).
fn open_in_daemon(paths: &Paths, link: &str, readonly: bool) -> Result<Opened> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(async {
        let req = json!({"cmd": "ping"});
        let ping = || crate::ipc::ask(paths, &req, Duration::from_secs(2));
        let mut pong = ping().await;
        if pong.is_err() {
            start_daemon()?;
            let until = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                pong = ping().await;
                if pong.is_ok() {
                    break;
                }
                if std::time::Instant::now() > until {
                    bail!("Der elager-cli-Daemon läuft nicht und ließ sich nicht starten – einschalten: elager-cli autostart on");
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        // a daemon of another version (still the old program after an update)
        // may not know this link: it starts the installed program first
        let mut outdated = pong.ok().and_then(|p| crate::selfupdate::other_version(&p, crate::buildinfo::VERSION));
        if let Some(old) = outdated.clone() {
            let mine = crate::buildinfo::VERSION;
            match crate::ipc::ask(paths, &json!({"cmd": "restart"}), Duration::from_secs(5)).await {
                Ok(a) if a["ok"] == true && a["replaced"] == true && a["quiet"] == true => {
                    eprintln!("Der elager-cli-Daemon läuft noch in Version {old} (installiert: {mine}) und startet jetzt neu …");
                    let until = std::time::Instant::now() + Duration::from_secs(20);
                    while std::time::Instant::now() < until {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        if let Ok(p) = ping().await {
                            if crate::selfupdate::other_version(&p, mine).is_none() {
                                outdated = None;
                                break;
                            }
                        }
                    }
                }
                Ok(a) if a["ok"] == true && a["replaced"] == true => eprintln!(
                    "Der elager-cli-Daemon läuft noch in Version {old} (installiert: {mine}); er startet neu, sobald kein Projekt mehr in KiCad offen ist."
                ),
                // the daemon runs the installed program: this one is another installation
                Ok(a) if a["ok"] == true => eprintln!(
                    "Hinweis: Der elager-cli-Daemon hat Version {old}, dieses Programm {mine} (zwei verschiedene Installationen?)."
                ),
                // too old to restart itself
                _ => eprintln!(
                    "Der elager-cli-Daemon läuft noch in Version {old} (installiert: {mine}). Bitte neu starten: {}",
                    crate::selfupdate::restart_hint()
                ),
            }
        }
        // a first clone of a big project may take a while
        let a = crate::ipc::ask(paths, &json!({"cmd": "open_project", "link": link, "readonly": readonly}), Duration::from_secs(1800)).await?;
        if a["ok"] == true {
            return Ok(Opened::Done(a["message"].as_str().unwrap_or("KiCad geöffnet").to_string()));
        }
        let msg = a["error"].as_str().unwrap_or("Öffnen fehlgeschlagen").to_string();
        match a["kind"].as_str() {
            Some("nogit") => Ok(Opened::NoGit(msg)),
            Some("locked") => Ok(Opened::Locked(msg)),
            Some("login") => Err(CliError::NotLoggedIn(msg).into()),
            Some("forbidden") => Err(CliError::Forbidden(msg).into()),
            Some("unreachable") => Err(CliError::Unreachable(msg).into()),
            _ => match outdated {
                // e.g. a link parameter the old daemon does not know
                Some(old) => Err(anyhow::anyhow!(
                    "{msg}\nDer elager-cli-Daemon läuft noch in Version {old}, installiert ist {} – er kennt diesen Link vermutlich nicht. \
                     Bitte den Daemon neu starten ({}) und den Link noch einmal öffnen.",
                    crate::buildinfo::VERSION,
                    crate::selfupdate::restart_hint()
                )),
                None => Err(anyhow::anyhow!(msg)),
            },
        }
    })
}

/// Starts `elager-cli daemon` in the background, in its own session (it
/// outlives the URL handler).
pub fn start_daemon() -> Result<()> {
    let exe = std::env::current_exe()?;
    let mut c = std::process::Command::new(exe);
    c.arg("daemon").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and touches no memory of the parent.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    // Windows: no console window, its own process group
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = c.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// `elager-cli open-url`: the allowlist is `[KiCad] Server` of the elager-cli.ini,
/// that of an ElageR.ini of a former local installation, and the server logged in to.
/// A link with `project=<id>` goes to the daemon (git checkout, lock, push after
/// KiCad); one without (older servers) or for a project without repository opens
/// over the WebDAV mount as before. `readonly` (`--read-only`, or `readonly=1` in
/// the link): a read-only copy without lock. When someone else holds the lock, a
/// terminal asks whether to open read-only; from the browser the notification
/// names the holder and how to open read-only.
pub fn open_url(paths: &Paths, _flag: Option<&str>, link: &str, readonly: bool) -> Result<()> {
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
    let allow = crate::linkhelper::Allow { entries: &entries, source: &source };
    let r = (|| {
        let l = crate::linkhelper::check(link, &allow)?;
        if l.project.is_none() {
            if readonly {
                bail!("Nur lesen geht nur mit einem Link, der ein Projekt nennt (project=…)");
            }
            return crate::linkhelper::open_via_dav(&l);
        }
        let mut answer = open_in_daemon(paths, link, readonly)?;
        if let Opened::Locked(msg) = &answer {
            if !ask_readonly(msg)? {
                bail!("{msg}\nNur lesen öffnen: in ElagER „Nur lesen öffnen“ oder elager-cli open-url --read-only '{link}'");
            }
            answer = open_in_daemon(paths, link, true)?;
        }
        match answer {
            Opened::Done(msg) => {
                eprintln!("{msg}");
                Ok(())
            }
            Opened::Locked(msg) => bail!("{msg}"),
            Opened::NoGit(msg) => {
                eprintln!("{msg} – wird über WebDAV geöffnet");
                crate::linkhelper::open_via_dav(&l)
            }
        }
    })();
    if let Err(e) = &r {
        crate::desktop::notify("ElagER: KiCad-Link nicht geöffnet", &format!("{e:#}"), true, true);
    }
    r
}

/// At a terminal: asks whether to open a project locked by someone else
/// read-only. Without a terminal (from the browser): false.
fn ask_readonly(msg: &str) -> Result<bool> {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return Ok(false);
    }
    eprintln!("{msg}");
    eprint!("Nur lesend öffnen (eigene Kopie ohne Sperre, Änderungen werden nicht hochgeladen)? [j/N] ");
    std::io::stderr().flush()?;
    let mut a = String::new();
    std::io::stdin().lock().read_line(&mut a)?;
    Ok(matches!(a.trim().to_lowercase().as_str(), "j" | "ja" | "y" | "yes"))
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(unix)]
    fn httplib_file_is_private_even_over_a_leftover() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("ElageR.kicad_httplib");
        // a stale temporary file readable by everybody, and an old file
        let tmp = path.with_extension("kicad_httplib.tmp");
        std::fs::write(&tmp, "alt").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(&path, "alt").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        super::write_private(&path, b"{\"token\": \"u1.x\"}\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"token\": \"u1.x\"}\n");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!tmp.exists());
    }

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
