// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Single instance per database and per port (IPC), end to end with scratch
//! SQLite databases. Everything (run dir, state dir, logs, config) lives in a
//! temporary directory; ports 8499–8530.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_elager");

/// Exit codes of `elager` (see daemon.rs and packaging/linux/elager.service).
const EXIT_TAKEN: i32 = 79;
const EXIT_UNUSABLE: i32 = 65;

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        for d in ["run", "state", "home", "bin"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        // notify-send shim: records desktop notifications instead of showing them
        let shim = dir.path().join("bin/notify-send");
        // (to a temporary name, closed, then renamed: never executed while open for writing)
        let tmp = shim.with_extension("tmp-script");
        std::fs::write(&tmp, format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n", dir.path().join("notify.log").display())).unwrap();
        std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::rename(&tmp, &shim).unwrap();
        // empty ElageR.ini: nothing from the real user configuration
        std::fs::write(dir.path().join("ElageR.ini"), "").unwrap();
        Env { dir }
    }
    fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }
    /// Desktop notifications sent so far (through the notify-send shim).
    fn notified(&self) -> String {
        std::fs::read_to_string(self.path("notify.log")).unwrap_or_default()
    }
    fn run_dir(&self) -> PathBuf {
        self.path("run/elager")
    }
    fn new_db(&self, name: &str) -> String {
        let p = self.path(name);
        let url = format!("sqlite://{}", p.display());
        let o = self.cmd().args(["--db", &url]).arg("new-db").arg(&p).output().unwrap();
        assert!(o.status.success(), "new-db: {}", text(&o));
        url
    }
    fn cmd(&self) -> Command {
        self.setup(Command::new(EXE))
    }
    /// ElageR in a new PID namespace (`unshare -rpf`, it is PID 1 there);
    /// stopping `unshare` stops it too.
    fn cmd_in_pid_ns(&self) -> Command {
        let mut c = Command::new("unshare");
        c.args(["-rpf", "--mount-proc", "--kill-child=SIGTERM", EXE]);
        self.setup(c)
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
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("HOME", self.path("home"))
            .env_remove("RUNTIME_DIRECTORY")
            // Keep tests off the user's desktop: without a session bus and display the
            // browser cannot reach it; notify-send is the shim above (see notified()).
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env("RUST_LOG", "info")
            .arg("--config")
            .arg(self.path("ElageR.ini"))
            .arg("--no-browser");
        c
    }
    /// `serve -f` in the background of the test; log in `<log>`.
    fn serve(&self, db: &str, port: u16, log: &str) -> Server {
        self.serve_with(self.cmd(), db, port, log)
    }
    fn serve_with(&self, c: Command, db: &str, port: u16, log: &str) -> Server {
        let s = self.spawn_serve(c, db, port, log);
        s.wait_log("ElageR läuft");
        s
    }
    /// Like [`Env::serve_with`], without waiting for the server to be up.
    fn spawn_serve(&self, mut c: Command, db: &str, port: u16, log: &str) -> Server {
        let log = self.path(log);
        let f = std::fs::File::create(&log).unwrap();
        let child = c
            .args(["serve", "-f", "--db", db, "--bind", &format!("127.0.0.1:{port}")])
            .stdin(Stdio::null())
            .stdout(f.try_clone().unwrap())
            .stderr(f)
            .spawn()
            .unwrap();
        Server { child, log }
    }
}

struct Server {
    child: Child,
    log: PathBuf,
}

impl Server {
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
    fn wait_log(&self, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.log().contains(what) {
            assert!(Instant::now() < deadline, "'{what}' fehlt im Log:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    fn ipc_path(&self) -> PathBuf {
        let log = self.log();
        let line = log.lines().find(|l| l.contains("IPC: ") && l.contains("/db-")).expect("IPC-Zeile im Log");
        PathBuf::from(line.split("IPC: ").nth(1).unwrap().trim())
    }
    fn signal(&self, sig: &str) {
        Command::new("kill").args([sig, &self.child.id().to_string()]).status().unwrap();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            self.signal("-TERM");
            let deadline = Instant::now() + Duration::from_secs(5);
            while let Ok(None) = self.child.try_wait() {
                if Instant::now() > deadline {
                    let _ = self.child.kill();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// MCP client session over stdin/stdout of `elager --mcp`.
struct Mcp {
    child: Child,
    /// stdout lines, read by a thread: a missing answer fails the test instead of hanging it
    out: std::sync::mpsc::Receiver<String>,
}

impl Mcp {
    fn start(env: &Env, args: &[&str]) -> Mcp {
        let child = env
            .cmd()
            .arg("--mcp")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Mcp::from_child(child)
    }
    fn from_child(mut child: Child) -> Mcp {
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, out) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for l in stdout.lines() {
                let Ok(l) = l else { break };
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        Mcp { child, out }
    }
    fn call(&mut self, msg: serde_json::Value) -> serde_json::Value {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        let line = self.out.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|e| panic!("keine Antwort von elager --mcp auf {msg}: {e}"));
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    }
    /// Closes stdin, expects a clean exit, returns stderr.
    fn finish(mut self) -> String {
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(st) = self.child.try_wait().unwrap() {
                let mut err = String::new();
                std::io::Read::read_to_string(&mut self.child.stderr.take().unwrap(), &mut err).unwrap();
                assert!(st.success(), "elager --mcp: {st}\n{err}");
                return err;
            }
            assert!(Instant::now() < deadline, "elager --mcp endet nicht, obwohl stdin geschlossen ist");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn mcp_roundtrip(m: &mut Mcp) {
    let r = m.call(serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}));
    assert_eq!(r["result"]["serverInfo"]["name"], "elager", "{r}");
    let r = m.call(serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    assert!(r["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == "overview"), "{r}");
    let r = m.call(serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_boxes","arguments":{}}}));
    assert_eq!(r["result"]["isError"], false, "{r}");
}

#[test]
fn second_serve_same_db_refused_and_db_install_too() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    let s = env.serve(&db, 8501, "a.log");
    assert!(s.ipc_path().starts_with(env.run_dir()), "{}", s.log());
    let pid = s.child.id().to_string();

    // foreground on another port
    let o = env.cmd().args(["serve", "-f", "--db", &db, "--bind", "127.0.0.1:8502"]).output().unwrap();
    // own exit code: the systemd unit neither restarts nor fails on it
    assert_eq!(o.status.code(), Some(EXIT_TAKEN), "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("läuft bereits ElageR") && t.contains(&pid) && t.contains("127.0.0.1:8501"), "{t}");

    // detaching default: says so, opens the running GUI (not here: --no-browser), starts nothing
    let o = env
        .cmd()
        .args(["serve", "--db", &db, "--bind", "127.0.0.1:8503", "--log"])
        .arg(env.path("b.log"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("bereits") && text(&o).contains(&pid), "{}", text(&o));
    assert!(std::net::TcpStream::connect("127.0.0.1:8503").is_err());

    // the same database through another spelling of the path
    let rel = format!("sqlite://{}/./a.sq3", env.dir.path().display());
    let o = env.cmd().args(["serve", "-f", "--db", &rel, "--bind", "127.0.0.1:8504"]).output().unwrap();
    assert!(!o.status.success() && text(&o).contains("läuft bereits ElageR"), "{}", text(&o));

    // write admin commands wait for the instance to stop; reading ones may run
    let o = env.cmd().args(["db", "install", "--db", &db]).output().unwrap();
    assert!(!o.status.success());
    assert!(text(&o).contains("zuerst beenden"), "{}", text(&o));
    let o = env.cmd().args(["db", "info", "--db", &db]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));

    let o = env.cmd().args(["--db", &db, "status"]).output().unwrap();
    assert!(text(&o).contains(&format!("PID {pid}")), "{}", text(&o));

    // clean shutdown removes the socket; afterwards install works
    let sock = s.ipc_path();
    drop(s);
    assert!(!sock.exists(), "Socket {} nach SIGTERM noch da", sock.display());
    let o = env.cmd().args(["db", "install", "--db", &db]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
}

#[test]
fn same_port_other_db_refused() {
    let env = Env::new();
    let a = env.new_db("a.sq3");
    let b = env.new_db("b.sq3");
    let s = env.serve(&a, 8506, "a.log");
    let o = env.cmd().args(["serve", "-f", "--db", &b, "--bind", "127.0.0.1:8506"]).output().unwrap();
    assert_eq!(o.status.code(), Some(EXIT_TAKEN), "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("Port 8506 ist bereits von einer ElageR-Instanz belegt") && t.contains(&s.child.id().to_string()) && t.contains("a.sq3"), "{t}");
    // other database, other port: fine – both run side by side
    let s2 = env.serve(&b, 8507, "b.log");
    assert!(std::net::TcpStream::connect("127.0.0.1:8506").is_ok() && std::net::TcpStream::connect("127.0.0.1:8507").is_ok());
    // `--mcp --db` reaches the instance of exactly that database
    let mut m = Mcp::start(&env, &["--db", &b]);
    mcp_roundtrip(&mut m);
    m.finish();
    s2.wait_log("MCP-Sitzung über IPC geöffnet");
    assert!(!s.log().contains("MCP-Sitzung"), "{}", s.log());
    let mut m = Mcp::start(&env, &["--db", &a]);
    mcp_roundtrip(&mut m);
    m.finish();
    s.wait_log("MCP-Sitzung über IPC geöffnet");
    drop(s2);
    drop(s);
}

#[test]
fn foreign_program_on_port_gives_clear_message() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    let _l = std::net::TcpListener::bind("127.0.0.1:8508").unwrap();
    let o = env.cmd().args(["serve", "-f", "--db", &db, "--bind", "127.0.0.1:8508"]).output().unwrap();
    assert_eq!(o.status.code(), Some(EXIT_TAKEN), "{}", text(&o));
    assert!(text(&o).contains("Port 8508 ist bereits belegt"), "{}", text(&o));
}

#[test]
fn stale_socket_is_cleaned() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    let s = env.serve(&db, 8510, "a.log");
    let sock = s.ipc_path();
    s.signal("-KILL"); // no cleanup: socket file stays behind
    drop(s);
    assert!(sock.exists());
    let s = env.serve(&db, 8510, "a2.log");
    assert!(s.log().contains("Veralteten IPC-Socket"), "{}", s.log());
    assert_eq!(s.ipc_path(), sock);
}

#[test]
fn mcp_proxies_to_running_instance() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    let s = env.serve(&db, 8512, "a.log");
    let mut m = Mcp::start(&env, &["--db", &db]);
    mcp_roundtrip(&mut m);
    // the client asks for read-only: the instance narrows this session
    let mut ro = Mcp::start(&env, &["--db", &db, "--ai-readonly"]);
    let r = ro.call(serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
    assert!(!r["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == "book_stock"), "{r}");
    ro.finish();
    let err = m.finish();
    // the proxy never opened the database itself
    assert!(!err.contains("EleLa V") && !err.contains("· EleLa"), "{err}");
    assert!(err.contains("MCP über die laufende ElageR-Instanz"), "{err}");
    s.wait_log("MCP-Sitzung über IPC beendet");
    assert!(s.log().contains("MCP-Sitzung über IPC geöffnet"));
}

#[test]
fn mcp_starts_a_server_when_none_runs() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    let log = env.path("spawned.log");
    let mut m = Mcp::start(&env, &["--db", &db, "--bind", "127.0.0.1:8514", "--log", log.to_str().unwrap()]);
    mcp_roundtrip(&mut m);
    let err = m.finish();
    assert!(err.contains("starte 'elager serve'"), "{err}");
    // the started server keeps running: GUI reachable, second client reuses it
    assert!(std::net::TcpStream::connect("127.0.0.1:8514").is_ok());
    let mut m = Mcp::start(&env, &["--db", &db]);
    mcp_roundtrip(&mut m);
    assert!(!m.finish().contains("starte 'elager serve'"));
    // stop it by its PID (from `elager status`)
    let o = env.cmd().args(["--db", &db, "status"]).output().unwrap();
    let pid = status_pid(&text(&o), &db);
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap();
    assert!(String::from_utf8_lossy(&cmdline).contains(log.to_str().unwrap()), "fremder Prozess {pid}?");
    Command::new("kill").arg(pid.to_string()).status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Path::new(&format!("/proc/{pid}")).exists() {
        assert!(Instant::now() < deadline, "Server {pid} endet nicht");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn standalone_mcp_holds_the_database_too() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    let mut m = {
        let mut c = env.cmd();
        c.env("ELAGER_MCP_STANDALONE", "1");
        let child = c
            .args(["--mcp", "--db", &db])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Mcp::from_child(child)
    };
    mcp_roundtrip(&mut m);
    let o = env.cmd().args(["serve", "-f", "--db", &db, "--bind", "127.0.0.1:8516"]).output().unwrap();
    assert!(!o.status.success());
    assert!(text(&o).contains("Modus mcp"), "{}", text(&o));
    m.finish();
}

/// PID from `elager status` output for database `db`. `status` lists every
/// running instance, so the line naming this database's file is chosen.
fn status_pid(t: &str, db: &str) -> u32 {
    let file = db.rsplit('/').next().unwrap();
    t.lines()
        .find(|l| l.contains("PID ") && l.contains(file))
        .and_then(|l| l.split("PID ").nth(1))
        .and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("keine PID für {file}: {t}"))
}

/// PID of the instance `elager status` lists, after checking its command line.
fn listed_pid(env: &Env, db: &str, marker: &str) -> u32 {
    let o = env.cmd().args(["--db", db, "status"]).output().unwrap();
    let pid = status_pid(&text(&o), db);
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap();
    assert!(String::from_utf8_lossy(&cmdline).contains(marker), "fremder Prozess {pid}?");
    pid
}

fn stop_pid(pid: u32) {
    Command::new("kill").arg(pid.to_string()).status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Path::new(&format!("/proc/{pid}")).exists() {
        assert!(Instant::now() < deadline, "Server {pid} endet nicht");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn other_runtime_dir_same_file_refused_by_sqlite_lock() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    let s = env.serve(&db, 8509, "a.log");
    std::fs::create_dir_all(env.path("run2")).unwrap();
    // other run dir, same path: the endpoint lock (state dir) names the holder
    let o = env.cmd().env("XDG_RUNTIME_DIR", env.path("run2")).args(["serve", "-f", "--db", &db, "--bind", "127.0.0.1:8511"]).output().unwrap();
    assert!(!o.status.success());
    assert!(text(&o).contains("läuft bereits ElageR") && text(&o).contains(&s.child.id().to_string()), "{}", text(&o));
    // other run dir and another name for the same file (hard link): only the
    // SQLite lock (device + inode) can tell
    std::fs::hard_link(env.path("a.sq3"), env.path("link.sq3")).unwrap();
    let link = format!("sqlite://{}", env.path("link.sq3").display());
    let o = env.cmd().env("XDG_RUNTIME_DIR", env.path("run2")).args(["serve", "-f", "--db", &link, "--bind", "127.0.0.1:8511"]).output().unwrap();
    assert!(!o.status.success());
    let t = text(&o);
    assert!(t.contains("wird bereits von einem anderen ElageR-Prozess benutzt") && t.contains(&format!("PID {}", s.child.id())), "{t}");
    assert!(!t.contains("Fehler: Fehler:"), "{t}");
    // nothing was created next to the database
    let mut names: Vec<_> = std::fs::read_dir(env.dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.retain(|n| n.starts_with("a.sq3") || n.starts_with("link.sq3"));
    names.sort();
    assert_eq!(names, ["a.sq3", "link.sq3"]);
}

#[test]
fn deleted_socket_is_recreated() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    let s = env.serve(&db, 8513, "a.log");
    let sock = s.ipc_path();
    std::fs::remove_file(&sock).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "Socket nicht neu angelegt:\n{}", s.log());
        std::thread::sleep(Duration::from_millis(200));
    }
    s.wait_log("neu angelegt");
    let o = env.cmd().args(["--db", &db, "status"]).output().unwrap();
    assert!(text(&o).contains(&format!("PID {}", s.child.id())), "{}", text(&o));
}

/// Waits until a request through `m` gets a result (not an error); returns the errors seen.
fn call_until_result(m: &mut Mcp, secs: u64) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut errors = Vec::new();
    let mut id = 100;
    loop {
        id += 1;
        let r = m.call(serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/list"}));
        assert_eq!(r["id"], id, "{r}");
        if r.get("result").is_some() {
            return errors;
        }
        errors.push(r["error"]["message"].as_str().unwrap_or_else(|| panic!("{r}")).to_string());
        assert!(Instant::now() < deadline, "keine Neuverbindung: {r}");
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// A stopped instance stays stopped: the proxy says goodbye to it, answers
/// with an error, never starts a server itself (not even when the port is
/// then taken by the instance of another database) and connects again once
/// an instance of its database runs. No desktop notification on the way.
#[test]
fn mcp_never_restarts_a_stopped_instance() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    let other = env.new_db("b.sq3");
    let log = env.path("spawned.log");
    let mut m = Mcp::start(&env, &["--db", &db, "--bind", "127.0.0.1:8515", "--log", log.to_str().unwrap()]);
    mcp_roundtrip(&mut m);
    let first = listed_pid(&env, &db, log.to_str().unwrap());
    stop_pid(first);
    // the port goes to the instance of another database meanwhile
    let s_other = env.serve(&other, 8515, "other.log");
    std::thread::sleep(Duration::from_secs(3));
    let r = m.call(serde_json::json!({"jsonrpc":"2.0","id":"gap","method":"tools/list"}));
    assert!(r["error"]["message"].as_str().is_some_and(|e| e.contains("Keine Verbindung zur ElageR-Instanz")), "{r}");
    let o = env.cmd().args(["status"]).output().unwrap();
    assert!(!text(&o).contains("a.sq3"), "Proxy hat einen Server gestartet:\n{}", text(&o));
    drop(s_other);
    // an instance started by somebody else is found again
    let s = env.serve(&db, 8521, "again.log");
    call_until_result(&mut m, 30);
    let r = m.call(serde_json::json!({"jsonrpc":"2.0","id":"x","method":"tools/call","params":{"name":"overview","arguments":{}}}));
    assert_eq!(r["id"], "x", "{r}");
    assert_eq!(r["result"]["isError"], false, "{r}");
    let err = m.finish();
    assert!(err.contains("Die ElageR-Instanz wurde beendet"), "kein bye:\n{err}");
    assert!(err.contains("Wieder mit der ElageR-Instanz verbunden"), "{err}");
    assert_eq!(err.matches("starte 'elager serve'").count(), 1, "{err}");
    drop(s);
    assert_eq!(env.notified(), "");
}

/// A start that would fail again (the port belongs to the instance of another
/// database) is tried once, ends with its own exit code and never shows a
/// desktop notification.
#[test]
fn mcp_lasting_start_failure_is_not_retried() {
    let env = Env::new();
    let a = env.new_db("a.sq3");
    let b = env.new_db("b.sq3");
    let s = env.serve(&a, 8522, "a.log");
    let started = Instant::now();
    let o = env
        .cmd()
        .args(["--mcp", "--db", &b, "--bind", "127.0.0.1:8522", "--log", env.path("b.log").to_str().unwrap()])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let t = text(&o);
    assert_eq!(o.status.code(), Some(EXIT_TAKEN), "{t}");
    assert!(t.contains("Port 8522 ist bereits von einer ElageR-Instanz belegt"), "{t}");
    assert_eq!(t.matches("starte 'elager serve'").count(), 1, "{t}");
    assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
    assert_eq!(env.notified(), "");
    drop(s);
}

/// `--mcp` for a second database without `--bind`, the configured port taken
/// by the instance of the first one: its server runs without HTTP, MCP over
/// IPC only.
#[test]
fn mcp_without_bind_next_to_other_database() {
    let env = Env::new();
    std::fs::write(env.path("ElageR.ini"), "[Server]\nBind=127.0.0.1:8523\n").unwrap();
    let a = env.new_db("a.sq3");
    let b = env.new_db("b.sq3");
    let s = env.serve(&a, 8523, "a.log");
    let log = env.path("b.log");
    let mut m = Mcp::start(&env, &["--db", &b, "--log", log.to_str().unwrap()]);
    mcp_roundtrip(&mut m);
    let err = m.finish();
    assert!(err.contains("Port 8523 ist belegt") && err.contains("ohne HTTP"), "{err}");
    let o = env.cmd().args(["--db", &b, "status"]).output().unwrap();
    assert!(text(&o).contains("ohne HTTP-Server") && text(&o).contains("b.sq3"), "{}", text(&o));
    // the first instance is untouched; a second client reuses the IPC-only server
    assert!(std::net::TcpStream::connect("127.0.0.1:8523").is_ok());
    let mut m = Mcp::start(&env, &["--db", &b]);
    mcp_roundtrip(&mut m);
    assert!(!m.finish().contains("starte 'elager serve'"));
    let pid = listed_pid(&env, &b, "--ipc-only");
    stop_pid(pid);
    drop(s);
    assert_eq!(env.notified(), "");
}

#[test]
fn mcp_reports_the_real_start_error() {
    let env = Env::new();
    let missing = format!("sqlite://{}", env.path("fehlt.sq3").display());
    let o = env
        .cmd()
        .args(["--mcp", "--db", &missing, "--bind", "127.0.0.1:8517", "--log", env.path("x.log").to_str().unwrap()])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!o.status.success());
    let t = text(&o);
    assert!(t.contains("lässt sich nicht öffnen"), "{t}");
    assert!(!t.contains("Fehler: Fehler:"), "{t}");
    // lasting: started once, never retried, no desktop notification
    assert_eq!(o.status.code(), Some(EXIT_UNUSABLE), "{t}");
    assert_eq!(t.matches("starte 'elager serve'").count(), 1, "{t}");
    assert_eq!(env.notified(), "");
}

// --- protection of the ElageR extension: version check and upgrade marker ---

/// The extension version this build installs, read from its source so the
/// tests follow every new version.
fn ddl() -> i64 {
    let src = include_str!("../src/db/ddl.rs");
    let line = src.lines().find(|l| l.starts_with("pub const DDL_VERSION")).expect("DDL_VERSION");
    line.rsplit('=').next().unwrap().trim().trim_end_matches(';').parse().unwrap()
}

/// Runs SQL directly on a test database (SQLite file or the disposable
/// PostgreSQL); returns the first column of the last statement as text.
fn sql(url: &str, stmts: &[&str]) -> Vec<String> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut out = Vec::new();
        if url.starts_with("sqlite:") {
            let p = sqlx::SqlitePool::connect(url).await.unwrap();
            for s in stmts {
                out = sqlx::query_scalar::<_, Option<String>>(s).fetch_all(&p).await.unwrap_or_else(|e| panic!("{s}: {e}"));
            }
            p.close().await;
        } else {
            let p = sqlx::PgPool::connect(url).await.unwrap();
            for s in stmts {
                out = sqlx::query_scalar::<_, Option<String>>(s).fetch_all(&p).await.unwrap_or_else(|e| panic!("{s}: {e}"));
            }
            p.close().await;
        }
        out.into_iter().flatten().collect()
    })
}

/// Columns of the marker table `elager_temp` (empty if it does not exist).
fn temp_columns(url: &str) -> Vec<String> {
    let q = if url.starts_with("sqlite:") {
        "SELECT name FROM pragma_table_info('elager_temp')"
    } else {
        "SELECT column_name::text FROM information_schema.columns WHERE table_name = 'elager_temp' AND table_schema = current_schema()"
    };
    sql(url, &[q])
}

fn markers(url: &str) -> Vec<String> {
    temp_columns(url).into_iter().filter(|c| c.starts_with("upgrade_") || c.starts_with("uninstall_")).collect()
}

fn meta(url: &str, name: &str) -> Option<String> {
    let q = if url.starts_with("sqlite:") {
        format!("SELECT CAST(val AS TEXT) || '|' || COALESCE(txt, '') FROM elager_meta WHERE name = '{name}'")
    } else {
        format!("SELECT val::text || '|' || COALESCE(txt, '') FROM elager_meta WHERE name = '{name}'")
    };
    sql(url, &[&q]).into_iter().next()
}

/// The host name as ElageR puts it into marker columns.
fn host_tag() -> String {
    let h = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap().trim().to_lowercase();
    h.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(20).collect()
}

/// The id ElageR started by `env` puts into marker columns: machine id
/// (first 8 chars of `/etc/machine-id` if hex, else the random id in the state
/// dir of `env`) and PID namespace of this test (the same for its children),
/// hashed like `db::guard::compose_identity`.
fn space_id(env: &Env) -> String {
    let from = |f: PathBuf| {
        let s = std::fs::read_to_string(f).ok()?;
        let h = s.trim().get(..8)?.to_ascii_lowercase();
        h.chars().all(|c| c.is_ascii_hexdigit()).then_some(h)
    };
    let machine = from("/etc/machine-id".into())
        .or_else(|| from("/var/lib/dbus/machine-id".into()))
        .or_else(|| from(env.path("state/elager/machine-id")))
        .expect("Rechner-ID");
    let link = std::fs::read_link("/proc/self/ns/pid").unwrap();
    let ns: u64 = link.to_str().unwrap().strip_prefix("pid:[").unwrap().strip_suffix(']').unwrap().parse().unwrap();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("{machine}:{ns}").bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:08x}", (h ^ (h >> 32)) as u32)
}

/// A PID no process can have: above the kernel's `pid_max`.
fn dead_pid() -> u32 {
    let max: u32 = std::fs::read_to_string("/proc/sys/kernel/pid_max").unwrap().trim().parse().unwrap();
    max + 1
}

/// Can this user create a PID namespace (`unshare -rpf`, no root)?
fn pid_ns_available() -> bool {
    Command::new("unshare")
        .args(["-rpf", "--mount-proc", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn install(env: &Env, db: &str) {
    let o = env.cmd().args(["db", "install", "--db", db]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
}

fn wait_until(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !ok() {
        assert!(Instant::now() < deadline, "{what}: nach {secs} s nicht eingetreten");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// An older ElageR (here: an extension newer than this binary knows) is refused
/// everywhere that works on the database, `db info` still runs.
fn check_newer_extension_refused(env: &Env, db: &str, port: u16) {
    install(env, db);
    let me = env!("CARGO_PKG_VERSION");
    assert_eq!(meta(db, "elager_version"), Some(format!("{}|{me}", ddl())));
    sql(db, &["UPDATE elager_meta SET val = 99 WHERE name = 'ddl_version'", "UPDATE elager_meta SET txt = '9.9.9' WHERE name = 'elager_version'"]);
    let expect = format!("Die Datenbank hat ElageR-Schema v99 (zuletzt aktualisiert von ElageR 9.9.9), diese ElageR-Version ({me}) kennt nur bis v{} – bitte ElageR aktualisieren.", ddl());
    let bind = format!("127.0.0.1:{port}");
    let o = env.cmd().args(["serve", "-f", "--db", db, "--bind", &bind]).output().unwrap();
    assert!(!o.status.success() && text(&o).contains(&expect), "{}", text(&o));
    assert!(std::net::TcpStream::connect(&bind).is_err());
    for args in [["db", "install"].as_slice(), &["db", "uninstall"]] {
        let o = env.cmd().args(args).args(["--db", db]).output().unwrap();
        assert!(!o.status.success() && text(&o).contains(&expect), "{args:?}: {}", text(&o));
    }
    let o = env.cmd().env("ELAGER_MCP_STANDALONE", "1").args(["--mcp", "--db", db]).stdin(Stdio::null()).output().unwrap();
    assert!(!o.status.success() && text(&o).contains(&expect), "{}", text(&o));
    // the proxy starts a server, which refuses: the client gets the real reason
    let log = env.path("mcp-newer.log");
    let o = env.cmd().args(["--mcp", "--db", db, "--bind", &bind, "--log", log.to_str().unwrap()]).stdin(Stdio::null()).output().unwrap();
    assert!(!o.status.success() && text(&o).contains(&format!("kennt nur bis v{}", ddl())), "{}", text(&o));
    let o = env.cmd().args(["db", "info", "--db", db]).output().unwrap();
    assert!(o.status.success() && text(&o).contains("v99 installiert"), "{}", text(&o));
    // nothing was touched
    assert_eq!(meta(db, "ddl_version").unwrap().split('|').next(), Some("99"));
    assert!(markers(db).is_empty());
    sql(db, &["UPDATE elager_meta SET val = 2 WHERE name = 'ddl_version'"]);
}

const FOREIGN: &str = "upgrade_v4_fremderhost_0badc0de_4242";
const FOREIGN_TEXT: &str = "Upgrade der ElageR-Erweiterung auf v4 (Rechner fremderhost, PID 4242)";

fn set_foreign_marker(db: &str) {
    sql(db, &["CREATE TABLE IF NOT EXISTS elager_temp (id INTEGER PRIMARY KEY)", &format!("ALTER TABLE elager_temp ADD COLUMN {FOREIGN} INTEGER")]);
}

fn drop_foreign_marker(db: &str) {
    sql(db, &[&format!("ALTER TABLE elager_temp DROP COLUMN {FOREIGN}")]);
}

/// A foreign marker makes the start wait; one that stays fails with host, PID,
/// wait time and how to remove it; an orphan of this machine is removed
/// automatically (with --readonly only reported).
fn check_marker_wait_and_fail(env: &Env, db: &str, port: u16) {
    install(env, db);
    set_foreign_marker(db);
    let bind = format!("127.0.0.1:{port}");
    let o = env.cmd().env("ELAGER_UPGRADE_WAIT", "2").args(["serve", "-f", "--db", db, "--bind", &bind]).output().unwrap();
    assert!(!o.status.success());
    let t = text(&o);
    assert!(t.contains(&format!("{FOREIGN_TEXT} ist nach 2 s Wartezeit nicht abgeschlossen")), "{t}");
    assert!(t.contains(&format!("ALTER TABLE elager_temp DROP COLUMN {FOREIGN}")), "{t}");
    assert!(std::net::TcpStream::connect(&bind).is_err());
    for args in [["db", "install"].as_slice(), &["db", "uninstall"]] {
        let o = env.cmd().env("ELAGER_UPGRADE_WAIT", "1").args(args).args(["--db", db]).output().unwrap();
        assert!(!o.status.success() && text(&o).contains("fremderhost"), "{args:?}: {}", text(&o));
    }

    // waiting start: goes on as soon as the marker is gone
    let mut c = env.cmd();
    c.env("ELAGER_UPGRADE_WAIT", "60");
    let s = env.spawn_serve(c, db, port, "wait.log");
    s.wait_log(&format!("Warte auf das laufende {FOREIGN_TEXT}"));
    // IPC clients see why
    wait_until("Zustand im IPC-hello", 10, || {
        let o = env.cmd().args(["--db", db, "status"]).output().unwrap();
        text(&o).contains("connecting: warte auf Upgrade-Marker")
    });
    assert!(std::net::TcpStream::connect(&bind).is_err(), "Server läuft trotz Marker");
    drop_foreign_marker(db);
    s.wait_log("ElageR läuft");
    drop(s);

    // orphan of this machine (process gone): reported with --readonly, removed otherwise
    let orphan = format!("upgrade_v4_{}_{}_{}", host_tag(), space_id(env), dead_pid());
    sql(db, &[&format!("ALTER TABLE elager_temp ADD COLUMN {orphan} INTEGER")]);
    let mut c = env.cmd();
    c.env("ELAGER_UPGRADE_WAIT", "60").arg("--readonly");
    let started = Instant::now();
    let s = env.serve_with(c, db, port, "orphan-ro.log");
    assert!(started.elapsed() < Duration::from_secs(15), "--readonly hat auf den eigenen verwaisten Marker gewartet");
    assert!(s.log().contains("mit --readonly nicht entfernt"), "{}", s.log());
    assert_eq!(markers(db), std::slice::from_ref(&orphan));
    drop(s);
    let mut c = env.cmd();
    c.env("ELAGER_UPGRADE_WAIT", "5");
    let s = env.serve_with(c, db, port, "orphan.log");
    assert!(s.log().contains("Verwaisten Upgrade-Marker"), "{}", s.log());
    assert!(markers(db).is_empty(), "{:?}", markers(db));
    drop(s);
}

/// A start that waits for a marker longer than the base wait (here 2 s):
/// background start and `--mcp` wait with it instead of giving up.
fn check_long_marker_wait(env: &Env, db: &str, port: u16) {
    set_foreign_marker(db);
    let bind = format!("127.0.0.1:{port}");
    let log = env.path("bg.log");
    let mut c = env.cmd();
    c.env("ELAGER_START_WAIT", "2").env("ELAGER_UPGRADE_WAIT", "30").args(["serve", "--db", db, "--bind", &bind, "--log", log.to_str().unwrap()]);
    let starter = std::thread::spawn(move || c.output().unwrap());
    wait_until("Hintergrundserver wartet auf den Marker", 15, || std::fs::read_to_string(&log).unwrap_or_default().contains("Warte auf das laufende"));
    std::thread::sleep(Duration::from_secs(3)); // longer than the base wait
    drop_foreign_marker(db);
    let o = starter.join().unwrap();
    assert!(o.status.success() && text(&o).contains("ElageR läuft im Hintergrund"), "{}", text(&o));
    stop_pid(listed_pid(env, db, log.to_str().unwrap()));

    set_foreign_marker(db);
    let log = env.path("mcp-bg.log");
    let child = env
        .cmd()
        .env("ELAGER_START_WAIT", "2")
        .env("ELAGER_UPGRADE_WAIT", "30")
        .args(["--mcp", "--db", db, "--bind", &bind, "--log", log.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut m = Mcp::from_child(child);
    wait_until("MCP-Server wartet auf den Marker", 15, || {
        let o = env.cmd().args(["--db", db, "status"]).output().unwrap();
        text(&o).contains("connecting: warte auf Upgrade-Marker")
    });
    std::thread::sleep(Duration::from_secs(3));
    drop_foreign_marker(db);
    mcp_roundtrip(&mut m);
    m.finish();
    stop_pid(listed_pid(env, db, log.to_str().unwrap()));
}

/// `db uninstall` works under its own marker (`uninstall_v0_…`) that makes a
/// concurrent start wait; `--purge` removes `elager_temp` too.
fn check_uninstall_marker(env: &Env, db: &str, port: u16) {
    install(env, db);
    let mut c = env.cmd();
    c.env("ELAGER_TEST_MARKER_HOLD_MS", "3000").args(["db", "uninstall", "--db", db]);
    let un = std::thread::spawn(move || c.output().unwrap());
    wait_until("Entfern-Marker gesetzt", 10, || markers(db).iter().any(|m| m.starts_with("uninstall_v0_")));
    // another "machine" (own run and state dirs): the admin command holds this one's IPC endpoint
    let other = Env::new();
    let s = other.spawn_serve(other.cmd(), db, port, "uninstall-wait.log");
    s.wait_log("Warte auf das laufende Entfernen der ElageR-Erweiterung (Rechner");
    let o = un.join().unwrap();
    assert!(o.status.success() && text(&o).contains("ElageR-Erweiterung entfernt."), "{}", text(&o));
    s.wait_log("ElageR läuft");
    drop(s);
    assert!(markers(db).is_empty(), "{:?}", markers(db));
    assert_eq!(meta(db, "ddl_version"), None);
    // --purge: the marker table goes as well
    install(env, db);
    let o = env.cmd().args(["db", "uninstall", "--purge", "--db", db]).output().unwrap();
    assert!(o.status.success() && text(&o).contains("elager_temp"), "{}", text(&o));
    assert!(temp_columns(db).is_empty(), "{:?}", temp_columns(db));
    install(env, db);
}

fn upgraded(s: &Server) -> bool {
    s.log().contains(&format!("v1 → v{} aktualisiert", ddl()))
}

/// Two ElageR on the same database that do not see each other (other run and
/// state dirs, as on two machines) start at once:
/// * on an older extension without `elager_temp` (both create it at once): it
///   is upgraded exactly once, the other start waits for the marker, and no
///   marker column is left behind;
/// * with an orphan marker of this machine: both remove it, both start.
fn check_concurrent_starts(db: &str, ports: [u16; 2]) {
    let a = Env::new();
    let b = Env::new();
    install(&a, db);
    sql(db, &[
        "DROP TABLE IF EXISTS elager_temp",
        "UPDATE elager_meta SET val = 1 WHERE name = 'ddl_version'",
        "DELETE FROM elager_meta WHERE name = 'elager_version'",
    ]);
    // the winner holds its marker until the other start was seen waiting
    // (a fixed hold raced with a slow start of the second process: it came
    // after the upgrade, found nothing to wait for and the assert below failed)
    let gate = a.path("hold-marker");
    std::fs::write(&gate, "").unwrap();
    let hold = |e: &Env| {
        let mut c = e.cmd();
        c.env("ELAGER_TEST_MARKER_HOLD_WHILE", &gate);
        c
    };
    let sa = a.spawn_serve(hold(&a), db, ports[0], "a.log");
    let sb = b.spawn_serve(hold(&b), db, ports[1], "b.log");
    let set = |s: &Server| s.log().lines().any(|l| l.contains("Upgrade-Marker elager_temp.upgrade_v") && l.contains("gesetzt"));
    let waiting = format!("Warte auf das laufende Upgrade der ElageR-Erweiterung auf v{}", ddl());
    let deadline = Instant::now() + Duration::from_secs(30);
    while !((set(&sa) && sb.log().contains(&waiting)) || (set(&sb) && sa.log().contains(&waiting))) {
        assert!(Instant::now() < deadline, "kein Start wartet auf den Marker des anderen\nA:\n{}\nB:\n{}", sa.log(), sb.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::remove_file(&gate).unwrap();
    sa.wait_log("ElageR läuft");
    sb.wait_log("ElageR läuft");
    assert_eq!([&sa, &sb].iter().filter(|s| upgraded(s)).count(), 1, "A:\n{}\nB:\n{}", sa.log(), sb.log());
    let (who, other) = if upgraded(&sa) { (&sa, &sb) } else { (&sb, &sa) };
    assert!(who.log().contains(&format!("Upgrade-Marker elager_temp.upgrade_v{}_", ddl())) && who.log().contains("entfernt"), "{}", who.log());
    assert!(other.log().contains(&format!("Warte auf das laufende Upgrade der ElageR-Erweiterung auf v{}", ddl())), "{}", other.log());
    assert!(!other.log().contains("ließ sich nicht aktualisieren"), "{}", other.log());
    assert!(markers(db).is_empty(), "{:?}", markers(db));
    assert_eq!(meta(db, "ddl_version").unwrap().split('|').next(), Some(ddl().to_string().as_str()));
    assert_eq!(meta(db, "elager_version"), Some(format!("{}|{}", ddl(), env!("CARGO_PKG_VERSION"))));
    drop(sa);
    drop(sb);

    // the same orphan, removed by two starters at once
    let orphan = format!("upgrade_v4_{}_{}_{}", host_tag(), space_id(&a), dead_pid());
    sql(db, &[&format!("ALTER TABLE elager_temp ADD COLUMN {orphan} INTEGER")]);
    let sa = a.spawn_serve(a.cmd(), db, ports[0], "a2.log");
    let sb = b.spawn_serve(b.cmd(), db, ports[1], "b2.log");
    sa.wait_log("ElageR läuft");
    sb.wait_log("ElageR läuft");
    assert!(sa.log().contains("Verwaisten Upgrade-Marker") || sb.log().contains("Verwaisten Upgrade-Marker"), "A:\n{}\nB:\n{}", sa.log(), sb.log());
    assert!(markers(db).is_empty(), "{:?}", markers(db));
    drop(sa);
    drop(sb);
}

/// A marker bearing this process's own name that it did not set (left by a
/// crashed predecessor with the same PID, e.g. PID 1 in a restarted container)
/// is an orphan: removed, the start goes on and upgrades. Needs the debug-only
/// hook `ELAGER_TEST_PRESET_OWN_MARKER`.
fn check_reused_pid_marker(env: &Env, db: &str, port: u16) {
    install(env, db);
    sql(db, &["UPDATE elager_meta SET val = 1 WHERE name = 'ddl_version'"]);
    let mut c = env.cmd();
    c.env("ELAGER_TEST_PRESET_OWN_MARKER", "1").env("ELAGER_UPGRADE_WAIT", "60");
    let started = Instant::now();
    let s = env.serve_with(c, db, port, "reused-pid.log");
    assert!(started.elapsed() < Duration::from_secs(15), "auf den eigenen Namen gewartet:\n{}", s.log());
    assert!(s.log().contains("PID inzwischen neu vergeben"), "{}", s.log());
    s.wait_log(&format!("v1 → v{} aktualisiert", ddl()));
    assert!(markers(db).is_empty(), "{:?}", markers(db));
    drop(s);
}

/// PID namespaces: a marker set by a live ElageR outside looks dead from
/// inside a new PID namespace (its PID is not visible there). The id of the
/// PID space differs, so the ElageR inside waits instead of removing it.
fn check_pid_namespace(env: &Env, db: &str, port: u16) {
    if !pid_ns_available() {
        eprintln!("unshare -rpf nicht verfügbar – PID-Namensraum-Test übersprungen");
        return;
    }
    install(env, db);
    let mut c = env.cmd();
    c.env("ELAGER_TEST_MARKER_HOLD_MS", "4000").args(["db", "install", "--db", db]);
    let inst = std::thread::spawn(move || c.output().unwrap());
    wait_until("Marker der Installation gesetzt", 10, || !markers(db).is_empty());
    // another "machine user" (own dirs): the admin command holds this env's endpoint
    let other = Env::new();
    let mut c = other.cmd_in_pid_ns();
    c.env("ELAGER_UPGRADE_WAIT", "60");
    let s = other.spawn_serve(c, db, port, "pidns.log");
    s.wait_log(&format!("Warte auf das laufende Upgrade der ElageR-Erweiterung auf v{}", ddl()));
    let o = inst.join().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    s.wait_log("ElageR läuft");
    assert!(!s.log().contains("Verwaisten Upgrade-Marker"), "{}", s.log());
    drop(s);
    assert!(markers(db).is_empty(), "{:?}", markers(db));
}

#[test]
fn newer_extension_refused() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    check_newer_extension_refused(&env, &db, 8499);
}

/// Uses the debug-only test hooks (`ELAGER_TEST_MARKER_HOLD_MS`,
/// `ELAGER_TEST_PRESET_OWN_MARKER`).
#[test]
#[cfg_attr(not(debug_assertions), ignore)]
fn upgrade_marker_makes_starts_wait() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    check_marker_wait_and_fail(&env, &db, 8500);
    check_long_marker_wait(&env, &db, 8500);
    check_uninstall_marker(&env, &db, 8500);
    check_reused_pid_marker(&env, &db, 8500);
    check_pid_namespace(&env, &db, 8500);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore)]
fn concurrent_starts_upgrade_once() {
    let env = Env::new();
    let db = env.new_db("a.sq3");
    check_concurrent_starts(&db, [8505, 8518]);
}

/// Needs `ELAGER_TEST_PG_URL`: a disposable PostgreSQL with an EleLa schema,
/// reached through a Unix socket given as `?host=<socket dir>`, e.g.
/// `ELAGER_TEST_PG_URL='postgres://pgt@localhost:55432/elela?host=/tmp/pgt/sock' cargo test`.
/// Skipped without it. The database is changed (extension installed, marker
/// table dropped) – never point it at a real database. One test function: the
/// steps share the database. Uses the debug-only test hooks.
#[test]
#[cfg_attr(not(debug_assertions), ignore)]
fn postgres_version_guard_marker_and_side_by_side() {
    let Ok(url) = std::env::var("ELAGER_TEST_PG_URL") else {
        eprintln!("ELAGER_TEST_PG_URL nicht gesetzt – übersprungen");
        return;
    };
    let env = Env::new();
    // clean start: no marker table from earlier runs
    sql(&url, &["DROP TABLE IF EXISTS elager_temp"]);
    check_newer_extension_refused(&env, &url, 8519);
    check_marker_wait_and_fail(&env, &url, 8519);
    check_long_marker_wait(&env, &url, 8519);
    check_uninstall_marker(&env, &url, 8519);
    check_reused_pid_marker(&env, &url, 8519);
    check_concurrent_starts(&url, [8519, 8520]);

    // PostgreSQL keeps dropped columns (limit 1600): after many markers the
    // next marker run re-creates elager_temp
    let attnum = || sql(&url, &["SELECT max(attnum)::text FROM pg_attribute WHERE attrelid = 'elager_temp'::regclass"])[0].parse::<i64>().unwrap();
    sql(&url, &["DO $$ BEGIN FOR i IN 1..1001 LOOP EXECUTE format('ALTER TABLE elager_temp ADD COLUMN x%s INTEGER', i); \
                 EXECUTE format('ALTER TABLE elager_temp DROP COLUMN x%s', i); END LOOP; END $$"]);
    assert!(attnum() > 1000);
    install(&env, &url);
    assert!(attnum() < 10, "{}", attnum());

    // PostgreSQL on one port and a test SQLite on another run side by side,
    // `--mcp --db` reaches the matching instance
    let lite = env.new_db("lite.sq3");
    let pg = env.serve(&url, 8519, "pg.log");
    let sq = env.serve(&lite, 8520, "lite.log");
    let mut m = Mcp::start(&env, &["--db", &lite]);
    mcp_roundtrip(&mut m);
    m.finish();
    sq.wait_log("MCP-Sitzung über IPC geöffnet");
    assert!(!pg.log().contains("MCP-Sitzung"), "{}", pg.log());
    let mut m = Mcp::start(&env, &["--db", &url]);
    mcp_roundtrip(&mut m);
    m.finish();
    pg.wait_log("MCP-Sitzung über IPC geöffnet");
    // the same PostgreSQL database again on another port: refused
    let o = env.cmd().args(["serve", "-f", "--db", &url, "--bind", "127.0.0.1:8518"]).output().unwrap();
    assert!(!o.status.success() && text(&o).contains("läuft bereits ElageR"), "{}", text(&o));
    drop(sq);
    drop(pg);
}
