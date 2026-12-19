// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `elager-cli` against a real ElagER server, end to end: login, status,
//! server status/reload, logout, the daemon's single instance. Everything
//! lives in a temporary directory (HOME, XDG folders, database); the session
//! goes into a file (`ELAGER_CLI_STORE=file`), never into a key store. The
//! server listens on a free loopback port chosen at run time.
#![cfg(target_os = "linux")]

mod common;

use common::*;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn login_status_admin_logout_and_one_daemon() {
    let env = Env::new();
    // a database with an admin and a reader
    let db_file = env.path("lager.sq3");
    let db = format!("sqlite://{}", db_file.display());
    let o = env.elager().args(["--db", &db]).arg("new-db").arg(&db_file).output().unwrap();
    assert!(o.status.success(), "new-db: {}", text(&o));
    let o = env.elager().args(["db", "install", "--db", &db]).output().unwrap();
    assert!(o.status.success(), "db install: {}", text(&o));
    for (name, role) in [("root", "admin"), ("lea", "lesen")] {
        let mut child = env.elager().args(["--db", &db, "user", "add", name, "--role", role]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(b"geheim123\n").unwrap();
        let o = child.wait_with_output().unwrap();
        assert!(o.status.success(), "user add: {}", text(&o));
    }
    let port = free_port();
    let server = format!("http://127.0.0.1:{port}");
    let mut c = env.elager();
    c.args(["serve", "-f", "--db", &db, "--bind", &format!("127.0.0.1:{port}")]).env("RUST_LOG", "info");
    let srv = spawn(c, env.path("server.log"));
    srv.wait_log("ElagER läuft");

    // not logged in: status says so, exit code 3; server commands too
    let o = env.cli().arg("status").output().unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    assert!(text(&o).contains("Nicht angemeldet"), "{}", text(&o));
    let o = env.cli().args(["server", "status"]).output().unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));

    // a wrong password: exit 1, nothing stored
    let o = env.cli_with_stdin(&["login", "--server", &server, "--user", "root"], "falsch!!\n");
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("Benutzername oder Kennwort falsch"), "{}", text(&o));
    assert!(!env.path("run/elager-cli/session.json").exists());

    // the reader logs in; reload is refused (exit 4)
    let o = env.cli_with_stdin(&["login", "--server", &server, "--user", "lea"], "geheim123\n");
    assert!(o.status.success(), "{}", text(&o));
    let o = env.cli().args(["server", "reload"]).output().unwrap();
    assert_eq!(o.status.code(), Some(4), "{}", text(&o));

    // the admin logs in (the last server is remembered); the password is nowhere on disk
    let o = env.cli_with_stdin(&["login", "--user", "root"], "geheim123\n");
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("Angemeldet als root"), "{}", text(&o));
    let stored = std::fs::read_to_string(env.path("run/elager-cli/session.json")).unwrap();
    assert!(!stored.contains("geheim123") && stored.contains("\"token\""), "{stored}");
    let mode = std::fs::metadata(env.path("run/elager-cli/session.json")).unwrap().permissions();
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777, 0o600);

    let o = env.cli().arg("status").output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("Benutzer:      root") && t.contains("bestätigt die Sitzung") && t.contains("läuft nicht"), "{t}");

    let o = env.cli().args(["server", "status"]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("Arbeitsplatz"), "{}", text(&o));
    let o = env.cli().args(["server", "reload"]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("kein Neustart nötig"), "{}", text(&o));
    // a changed start parameter is named, not pretended to be applied
    std::fs::write(env.path("ElageR.ini"), "[Server]\nAiUser=Robo\nCliSitzung=2\n").unwrap();
    let o = env.cli().args(["server", "reload"]).output().unwrap();
    let t = text(&o);
    assert!(o.status.success() && t.contains("[Server] AiUser") && t.contains("CliSitzung = 2 h"), "{t}");
    let o = env.cli().args(["server", "unlock", "abc"]).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));

    // one daemon per user: the second is refused with exit code 6
    let mut dc = env.cli();
    dc.arg("daemon");
    let d = spawn(dc, env.path("daemon.log"));
    d.wait_log("Daemon läuft");
    let o = env.cli().arg("daemon").output().unwrap();
    assert_eq!(o.status.code(), Some(6), "{}", text(&o));
    let o = env.cli().arg("status").output().unwrap();
    assert!(text(&o).contains("Daemon:        läuft (PID"), "{}", text(&o));

    // logout: revoked on the server, gone here; the old secret no longer works
    let token = stored.split("\"token\": \"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let o = env.cli().arg("logout").output().unwrap();
    assert!(o.status.success() && text(&o).contains("Abgemeldet: root"), "{}", text(&o));
    assert!(!env.path("run/elager-cli/session.json").exists());
    let o = Command::new("curl").args(["-s", "-o", "/dev/null", "-w", "%{http_code}", "-H", &format!("Authorization: Bearer {token}"), &format!("{server}/api/cli/session")]).output();
    if let Ok(o) = o {
        if o.status.success() {
            assert_eq!(String::from_utf8_lossy(&o.stdout), "401");
        }
    }
    let o = env.cli().arg("status").output().unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    drop(d);
    drop(srv);
}

/// A restart of the server (every package update) keeps the workstation
/// session (stored hashed in elager_cli_sitzung); `status` asks the server and
/// says clearly when the server no longer knows the session.
#[test]
fn session_survives_a_server_restart() {
    let env = Env::new();
    let db_file = env.path("lager.sq3");
    let db = format!("sqlite://{}", db_file.display());
    let o = env.elager().args(["--db", &db]).arg("new-db").arg(&db_file).output().unwrap();
    assert!(o.status.success(), "new-db: {}", text(&o));
    let o = env.elager().args(["db", "install", "--db", &db]).output().unwrap();
    assert!(o.status.success(), "db install: {}", text(&o));
    let user = |args: &[&str]| {
        let mut child = env.elager().args(["--db", &db, "user"]).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(b"geheim123\ngeheim123\n").unwrap();
        let o = child.wait_with_output().unwrap();
        assert!(o.status.success(), "user {args:?}: {}", text(&o));
    };
    user(&["add", "root", "--role", "admin"]);
    let port = free_port();
    let server = format!("http://127.0.0.1:{port}");
    let start = |log: &str| {
        let mut c = env.elager();
        c.args(["serve", "-f", "--db", &db, "--bind", &format!("127.0.0.1:{port}")]).env("RUST_LOG", "info");
        let p = spawn(c, env.path(log));
        p.wait_log("ElagER läuft");
        p
    };
    let srv = start("server1.log");
    let o = env.cli_with_stdin(&["login", "--server", &server, "--user", "root"], "geheim123\n");
    assert!(o.status.success(), "{}", text(&o));
    drop(srv);

    // restarted: the server still knows the session
    let srv = start("server2.log");
    let o = env.cli().arg("status").output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("bestätigt die Sitzung"), "{}", text(&o));
    let o = env.cli().args(["server", "status"]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    drop(srv);

    // a new password (here while the server is down) ends the stored session:
    // status says so and fails with exit code 3
    user(&["passwd", "root"]);
    let srv = start("server3.log");
    let o = env.cli().arg("status").output().unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("kennt die Sitzung nicht mehr") && t.contains("bitte neu anmelden"), "{t}");
    drop(srv);
}
