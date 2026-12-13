// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `elager-cli` against a real ElageR server, end to end: login, status,
//! server status/reload, logout, the daemon's single instance. Everything
//! lives in a temporary directory (HOME, XDG folders, database); the session
//! goes into a file (`ELAGER_CLI_STORE=file`), never into a key store. The
//! server listens on a free loopback port chosen at run time.
#![cfg(target_os = "linux")]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const ELAGER: &str = env!("CARGO_BIN_EXE_elager");
const CLI: &str = env!("CARGO_BIN_EXE_elager-cli");

struct Env {
    dir: tempfile::TempDir,
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        for d in ["run", "state", "home", "config", "cache", "bin"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        std::fs::set_permissions(dir.path().join("run"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let shim = dir.path().join("bin/notify-send");
        std::fs::write(&shim, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("ElageR.ini"), "").unwrap();
        Env { dir }
    }
    fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }
    fn setup(&self, mut c: Command) -> Command {
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("ELAGER_") {
                c.env_remove(k);
            }
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut dirs = vec![self.path("bin")];
        dirs.extend(std::env::split_paths(&path));
        c.env("PATH", std::env::join_paths(dirs).unwrap())
            .env("HOME", self.path("home"))
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("ELAGER_CLI_STORE", "file")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY");
        c
    }
    fn elager(&self) -> Command {
        let mut c = self.setup(Command::new(ELAGER));
        c.arg("--config").arg(self.path("ElageR.ini")).arg("--no-browser");
        c
    }
    fn cli(&self) -> Command {
        self.setup(Command::new(CLI))
    }
    fn cli_with_stdin(&self, args: &[&str], input: &str) -> Output {
        let mut child = self.cli().args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }
}

struct Proc(Child, PathBuf);

impl Proc {
    fn log(&self) -> String {
        std::fs::read_to_string(&self.1).unwrap_or_default()
    }
    fn wait_log(&self, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.log().contains(what) {
            assert!(Instant::now() < deadline, "'{what}' fehlt im Log:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = Command::new("kill").args(["-TERM", &self.0.id().to_string()]).status();
            let deadline = Instant::now() + Duration::from_secs(5);
            while let Ok(None) = self.0.try_wait() {
                if Instant::now() > deadline {
                    let _ = self.0.kill();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn spawn(mut c: Command, log: PathBuf) -> Proc {
    let f = std::fs::File::create(&log).unwrap();
    let child = c.stdin(Stdio::null()).stdout(f.try_clone().unwrap()).stderr(f).spawn().unwrap();
    Proc(child, log)
}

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
    srv.wait_log("ElageR läuft");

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
