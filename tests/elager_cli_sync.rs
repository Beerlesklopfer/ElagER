// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The sync of `elager-cli` against a real ElageR server in server mode
//! (HTTPS with a test CA, `--behind-proxy`, loopback port chosen at run time):
//! the library clone committed and pushed after saving (with debounce), a
//! conflict that stops the sync and keeps the local file, "In KiCad öffnen"
//! with a fake KiCad (lock, checkout, commit, push, release, cache removed), a
//! failed push that keeps lock and copy until `projects push`, a lock held by
//! someone else, and the session secret never in a git argv or a file.
//! Everything lives in a temporary directory; git calls of elager-cli go
//! through a wrapper that records their arguments.
#![cfg(target_os = "linux")]

mod common;

use common::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn have(prog: &str) -> bool {
    Command::new(prog).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn real_git() -> String {
    let o = Command::new("sh").args(["-c", "command -v git"]).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn wait_for(what: &str, secs: u64, f: impl FnMut() -> bool) {
    wait_log(what, secs, None, f)
}

/// Like [`wait_for`], with the daemon's log in the failure.
fn wait_log(what: &str, secs: u64, d: Option<&Proc>, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "Zeit abgelaufen: {what}\n{}", d.map(|d| d.log()).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").current_dir(dir).args(args).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", text(&o));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// A server in server mode with users, a library and a project folder.
struct World {
    env: Env,
    port: u16,
    db: String,
    server: Option<Proc>,
    docs: PathBuf,
}

impl World {
    fn new(cli_ini: &str) -> Option<World> {
        if !have("git") || !have("openssl") || !have("curl") {
            eprintln!("git, openssl oder curl fehlt – Test übersprungen");
            return None;
        }
        let env = Env::new();
        // a test CA and the server's certificate for 127.0.0.1, signed by it
        let ssl = |args: &[&str]| {
            let o = Command::new("openssl").current_dir(env.dir.path()).args(args).output().unwrap();
            assert!(o.status.success(), "openssl {args:?}: {}", text(&o));
        };
        ssl(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=ElageR Test-CA", "-keyout", "ca.key", "-out", "ca.pem", "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign"]);
        ssl(&["req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1", "-keyout", "key.pem", "-out", "server.csr"]);
        std::fs::write(env.path("ext.cnf"), "subjectAltName=IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n").unwrap();
        ssl(&["x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-set_serial", "2", "-days", "2", "-out", "cert.pem", "-extfile", "ext.cnf"]);
        // git of elager-cli goes through a recorder
        let wrapper = env.path("bin/git");
        std::fs::write(&wrapper, format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"\n", env.path("gitargs.log").display(), real_git())).unwrap();
        std::fs::set_permissions(&wrapper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // the fake KiCad: writes ELAGER_LIB and edits a file; in mode "wait" a fork
        // (like a KiCad handing over) does that only when the test says so
        let fake = env.path("fake-kicad");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nf=\"$1\"\nd=$(dirname \"$f\")\nprintf '%s\\n' \"$ELAGER_LIB\" > \"$d/lib.txt\"\nmkdir -p \"$d/Netzteil-backups\" && echo z > \"$d/Netzteil-backups/x.zip\"\nif [ -e '{extra}' ]; then echo privat > \"$d/.notizen\"; fi\nif [ -e '{mode}' ]; then\n  l=\"$d/~$(basename \"$f\").lck\"\n  echo '{{}}' > \"$l\"\n  ( while [ ! -e '{go}' ] && [ -e '{fake}' ]; do sleep 0.2; done; echo zwei >> \"$d/notiz.txt\"; rm -f \"$l\"; : \"$f\" ) >/dev/null 2>&1 &\n  exit 0\nfi\necho geaendert >> \"$d/notiz.txt\"\nexit 0\n",
                extra = env.path("kicad-extra").display(),
                mode = env.path("kicad-wait").display(),
                go = env.path("kicad-go").display(),
                fake = env.path("fake-kicad").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let docs = env.path("docs");
        let folder = docs.join("projects/Netzteil");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Netzteil.kicad_pro"), "{}\n").unwrap();
        std::fs::write(folder.join("notiz.txt"), "Notiz\n").unwrap();
        let lib = env.path("srv/library");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("Basis.kicad_sym"), "zeile 1\nzeile 2\nzeile 3\n").unwrap();
        std::fs::write(
            env.path("ElageR.ini"),
            format!("[Dateien]\nDocRoot={}\nProjektRoot={}\nLibrary={}\n", docs.display(), docs.join("projects").display(), lib.display()),
        )
        .unwrap();
        std::fs::create_dir_all(env.path("config/elager-cli")).unwrap();
        std::fs::write(env.path("config/elager-cli/elager-cli.ini"), format!("[Server]\nCA={}\n{cli_ini}", env.path("ca.pem").display())).unwrap();
        let db_file = env.path("lager.sq3");
        let db = format!("sqlite://{}", db_file.display());
        let o = env.elager().args(["--db", &db]).arg("new-db").arg(&db_file).output().unwrap();
        assert!(o.status.success(), "new-db: {}", text(&o));
        let o = env.elager().args(["db", "install", "--db", &db]).output().unwrap();
        assert!(o.status.success(), "db install: {}", text(&o));
        for (name, role) in [("root", "admin"), ("anna", "entwickler"), ("ben", "entwickler")] {
            let mut child = env.elager().args(["--db", &db, "user", "add", name, "--role", role]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(b"geheim123\n").unwrap();
            let o = child.wait_with_output().unwrap();
            assert!(o.status.success(), "user add: {}", text(&o));
        }
        let mut w = World { env, port: free_port(), db, server: None, docs };
        w.start_server();
        let o = w.env.cli_with_stdin(&["login", "--server", &w.url(), "--user", "anna"], "geheim123\n");
        assert!(o.status.success(), "login: {}", text(&o));
        Some(w)
    }

    fn url(&self) -> String {
        format!("https://127.0.0.1:{}", self.port)
    }

    fn start_server(&mut self) {
        let mut c = self.env.elager();
        c.args(["serve", "-f", "--db", &self.db, "--bind", &format!("127.0.0.1:{}", self.port), "--behind-proxy"])
            .arg("--tls-cert")
            .arg(self.env.path("cert.pem"))
            .arg("--tls-key")
            .arg(self.env.path("key.pem"))
            .env("RUST_LOG", "info");
        let n = std::fs::read_dir(self.env.dir.path()).unwrap().count();
        let p = spawn(c, self.env.path(&format!("server-{n}.log")));
        p.wait_log("ElageR läuft");
        self.server = Some(p);
    }

    fn token(&self) -> String {
        let stored = std::fs::read_to_string(self.env.path("run/elager-cli/session.json")).unwrap();
        stored.split("\"token\": \"").nth(1).unwrap().split('"').next().unwrap().to_string()
    }

    /// curl against the server: (status, body)
    fn curl(&self, method: &str, path: &str, auth: &[&str], body: Option<&str>) -> (u16, serde_json::Value) {
        let mut c = Command::new("curl");
        c.args(["-s", "-o", "-", "-w", "\n%{http_code}", "-X", method, "--cacert"]).arg(self.env.path("ca.pem")).args(auth);
        if let Some(b) = body {
            c.args(["-H", "content-type: application/json", "--data", b]);
        }
        let o = c.arg(format!("{}{path}", self.url())).output().unwrap();
        let t = String::from_utf8_lossy(&o.stdout).into_owned();
        let (b, code) = t.rsplit_once('\n').unwrap_or(("", "0"));
        (code.trim().parse().unwrap_or(0), serde_json::from_str(b).unwrap_or(serde_json::Value::Null))
    }

    fn bearer(&self) -> Vec<String> {
        vec!["-H".into(), format!("Authorization: Bearer {}", self.token())]
    }

    fn daemon(&self, name: &str) -> Proc {
        let mut c = self.env.cli();
        c.arg("daemon").env("ELAGER_KICAD", self.env.path("fake-kicad"));
        let d = spawn(c, self.env.path(name));
        d.wait_log("Daemon läuft");
        d
    }

    /// The secret is in no git argument and in no file except the session file.
    fn secret_nowhere(&self) {
        let token = self.token();
        let args = std::fs::read_to_string(self.env.path("gitargs.log")).unwrap_or_default();
        assert!(args.contains("push"), "git-Wrapper nicht benutzt:\n{args}");
        assert!(!args.contains(&token), "Geheimnis in den Argumenten von git");
        let session = self.env.path("run/elager-cli/session.json");
        let mut stack = vec![self.env.dir.path().to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let t = e.file_type().unwrap();
                if t.is_dir() {
                    stack.push(p);
                } else if t.is_file() && p != session && !p.to_string_lossy().contains("lager.sq3") {
                    let b = std::fs::read(&p).unwrap_or_default();
                    assert!(!String::from_utf8_lossy(&b).contains(&token), "Geheimnis in {}", p.display());
                }
            }
        }
    }

    fn notifications(&self) -> String {
        std::fs::read_to_string(self.env.path("notify.log")).unwrap_or_default()
    }
}

#[test]
fn library_follows_saving_and_stops_on_conflict() {
    let Some(w) = World::new("[Bibliothek]\nRuhezeit=2\nAbgleich=600\n") else { return };
    let bare = w.env.path("srv/library.git");
    let clone = w.env.path("data/elager-cli/library");
    let d = w.daemon("daemon.log");
    // the daemon clones by itself
    wait_log("Klon der Bibliothek", 30, Some(&d), || clone.join("Basis.kicad_sym").is_file());
    let log = |what: &str| git_out(&bare, &["log", "--format=%an <%ae>|%s", "main", "--", what]);
    // saved four times within the quiet time: one commit, the last content
    for i in 0..4 {
        std::fs::write(clone.join("Eigen.kicad_sym"), format!("stand {i}\n")).unwrap();
        std::fs::write(clone.join("~Eigen.kicad_sym.lck"), "{}").unwrap();
        std::thread::sleep(Duration::from_millis(400));
    }
    wait_log("Commit auf dem Server", 30, Some(&d), || log("Eigen.kicad_sym").contains("Eigen"));
    std::thread::sleep(Duration::from_secs(3));
    let l = log("Eigen.kicad_sym");
    assert_eq!(l.lines().count(), 1, "{l}");
    assert!(l.starts_with("anna <anna@") && l.contains("|Bibliothek: Eigen.kicad_sym (anna@"), "{l}");
    assert_eq!(git_out(&bare, &["show", "main:Eigen.kicad_sym"]), "stand 3\n");
    // lock files never go up; the server's checkout follows the push
    assert!(!git_out(&bare, &["ls-tree", "-r", "--name-only", "main"]).contains(".lck"));
    wait_for("Server-Checkout", 10, || std::fs::read_to_string(w.env.path("srv/library/Eigen.kicad_sym")).is_ok_and(|t| t == "stand 3\n"));
    let o = w.env.cli().args(["library", "status"]).output().unwrap();
    assert!(o.status.success() && text(&o).contains("abgeglichen"), "{}", text(&o));

    // KiCad is closed again (else pulls wait for it)
    std::fs::remove_file(clone.join("~Eigen.kicad_sym.lck")).unwrap();
    // someone else changes the same line on the server, the user here too
    let other = w.env.path("other");
    git_out(w.env.dir.path(), &["clone", "-q", bare.to_str().unwrap(), other.to_str().unwrap()]);
    std::fs::write(other.join("Basis.kicad_sym"), "zeile 1\nBEN\nzeile 3\n").unwrap();
    git_out(&other, &["-c", "user.name=ben", "-c", "user.email=ben@x", "commit", "-qam", "ben"]);
    git_out(&other, &["push", "-q", "origin", "HEAD:main"]);
    let server_head = git_out(&bare, &["rev-parse", "main"]);
    std::fs::write(clone.join("Basis.kicad_sym"), "zeile 1\nANNA\nzeile 3\n").unwrap();
    wait_log("Konflikt erkannt", 30, Some(&d), || w.env.cli().args(["library", "status"]).output().is_ok_and(|o| text(&o).contains("KONFLIKT")));
    let o = w.env.cli().args(["library", "status"]).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("git rebase origin/main"), "{}", text(&o));
    // the local file is as the user saved it, nothing went up, the user was told
    assert_eq!(std::fs::read_to_string(clone.join("Basis.kicad_sym")).unwrap(), "zeile 1\nANNA\nzeile 3\n");
    assert!(!clone.join(".git/rebase-merge").exists() && !clone.join(".git/rebase-apply").exists());
    assert_eq!(git_out(&bare, &["rev-parse", "main"]), server_head);
    assert!(w.notifications().contains("Konflikt"), "{}", w.notifications());
    let o = w.env.cli().arg("status").output().unwrap();
    assert!(text(&o).contains("KONFLIKT"), "{}", text(&o));
    // further saving does not sync while stopped
    std::fs::write(clone.join("Neu.kicad_sym"), "neu\n").unwrap();
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(git_out(&bare, &["rev-parse", "main"]), server_head);
    // a manual sync says how to resolve
    let o = w.env.cli().args(["library", "sync"]).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("Lösen"), "{}", text(&o));
    // resolved by hand (here: the server's version kept, own new file again), sync lifts the stop
    git_out(&clone, &["reset", "-q", "--hard", "origin/main"]);
    std::fs::write(clone.join("Neu.kicad_sym"), "neu\n").unwrap();
    let o = w.env.cli().args(["library", "sync"]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(git_out(&bare, &["log", "-1", "--format=%s", "main"]).contains("Neu.kicad_sym"));
    assert!(!w.env.path("state/elager-cli/library-conflict.txt").exists());
    w.secret_nowhere();
    drop(d);
}

#[test]
fn project_open_push_release_and_leftovers() {
    let Some(mut w) = World::new("[Bibliothek]\nAutomatisch=nein\n[Projekte]\nErneuern=1\nNachlauf=1\nWiederholen=600\n") else { return };
    let folder = std::fs::canonicalize(w.docs.join("projects/Netzteil")).unwrap();
    let (code, v) = w.curl("POST", "/api/projects", &w.bearer().iter().map(String::as_str).collect::<Vec<_>>(), Some(&serde_json::json!({"bezeichnung": "Netzteil", "handbuch": folder.display().to_string()}).to_string()));
    assert_eq!(code, 200, "{v}");
    let id = v["id"].as_i64().unwrap();
    let inner = format!("{}/dav/docs/projects/Netzteil/Netzteil.kicad_pro", w.url());
    let link = format!("elager://kicad?url={}&project={id}", url_enc(&inner));
    let cache = w.env.path(&format!("cache/elager-cli/projects/127.0.0.1_{}/{id}", w.port));
    let lock_state = |w: &World| w.curl("GET", &format!("/api/folder-lock?project={id}"), &w.bearer().iter().map(String::as_str).collect::<Vec<_>>(), None).1;
    let d = w.daemon("daemon.log");

    // 1. open, the fake KiCad edits and ends: committed, pushed, released, copy gone
    let o = w.env.cli().args(["open-url", &link]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("KiCad geöffnet: Netzteil.kicad_pro"), "{}", text(&o));
    wait_log("Kopie entfernt", 30, Some(&d), || !cache.exists());
    assert!(std::fs::read_to_string(folder.join("notiz.txt")).unwrap().contains("geaendert"));
    let lib = std::fs::read_to_string(folder.join("lib.txt")).unwrap();
    assert_eq!(lib.trim(), w.env.path("data/elager-cli/library").display().to_string());
    let last = git_out(&folder, &["log", "-1", "--format=%an|%s"]);
    assert!(last.starts_with("anna|Projekt Netzteil: ") && last.contains("notiz.txt"), "{last}");
    assert_eq!(lock_state(&w)["locked"], false, "{}", lock_state(&w));
    assert!(w.notifications().contains("hochgeladen"), "{}", w.notifications());
    // KiCad's backups are not kept: nothing was moved aside
    assert!(rescued(&cache).is_empty(), "{:?}", rescued(&cache));

    // 2. KiCad hands over (the started program ends at once, a fork keeps working):
    // locked meanwhile; the server goes away before KiCad ends: copy and lock stay
    std::fs::write(w.env.path("kicad-wait"), "").unwrap();
    let o = w.env.cli().args(["open-url", &link]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    std::thread::sleep(Duration::from_secs(3));
    assert!(cache.join("Netzteil.kicad_pro").is_file());
    let l = lock_state(&w);
    assert_eq!(l["locked"], true, "{l}");
    assert_eq!(l["lock"]["user"], "anna");
    assert!(l["lock"]["workstation"].is_string(), "{l}");
    let o = w.env.cli().args(["projects", "status"]).output().unwrap();
    assert!(text(&o).contains("KiCad offen"), "{}", text(&o));
    drop(w.server.take());
    std::fs::write(w.env.path("kicad-go"), "").unwrap();
    let meta = cache.join(".git/elager-cli.json");
    wait_log("Hochladen gescheitert", 40, Some(&d), || std::fs::read_to_string(&meta).is_ok_and(|m| m.contains("\"fehler\"")));
    assert!(w.notifications().contains("nicht hochgeladen"), "{}", w.notifications());
    assert!(std::fs::read_to_string(cache.join("notiz.txt")).unwrap().contains("zwei"));
    let o = w.env.cli().args(["projects", "status"]).output().unwrap();
    assert!(text(&o).contains("nicht hochgeladen") && text(&o).contains(&format!("projects push {id}")), "{}", text(&o));
    // the daemon is stopped (the push by hand must not race its retry); the server
    // comes back (a restart ends workstation sessions: log in again)
    drop(d);
    w.start_server();
    // the old session is gone with the restart: the push fails, copy and lock stay
    let o = w.env.cli().args(["projects", "push", &id.to_string()]).output().unwrap();
    assert!(!o.status.success(), "{}", text(&o));
    assert!(cache.join(".git/elager-cli.json").is_file());
    let o = w.env.cli_with_stdin(&["login", "--user", "anna"], "geheim123\n");
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(lock_state(&w)["locked"], true, "die Sperre bleibt");
    let o = w.env.cli().args(["projects", "push", &id.to_string()]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("hochgeladen") && text(&o).contains("freigegeben"), "{}", text(&o));
    assert!(!cache.exists());
    assert!(std::fs::read_to_string(folder.join("notiz.txt")).unwrap().contains("zwei"));
    assert_eq!(lock_state(&w)["locked"], false);
    std::fs::remove_file(w.env.path("kicad-wait")).unwrap();

    // 3. locked by someone else: not opened, the holder named
    let d = w.daemon("daemon2.log");
    let (code, v) = w.curl("POST", &format!("/api/folder-lock?project={id}&workstation=PC-Ben"), &["-u", "ben:geheim123"], None);
    assert_eq!(code, 200, "{v}");
    let o = w.env.cli().args(["open-url", &link]).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("gesperrt von ben am Arbeitsplatz PC-Ben seit"), "{}", text(&o));
    assert!(w.notifications().contains("gesperrt von ben"), "{}", w.notifications());
    assert!(!cache.exists());
    let (code, _) = w.curl("DELETE", &format!("/api/folder-lock?project={id}&workstation=PC-Ben"), &["-u", "ben:geheim123"], None);
    assert_eq!(code, 200);

    // 4. while KiCad runs and no daemon watches, push and discard refuse
    std::fs::write(w.env.path("kicad-wait"), "").unwrap();
    let _ = std::fs::remove_file(w.env.path("kicad-go"));
    let o = w.env.cli().args(["open-url", &link]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let o = w.env.cli().args(["projects", "discard", &id.to_string(), "--yes"]).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "solange KiCad offen ist: {}", text(&o));
    drop(d);
    let ids = id.to_string();
    for args in [vec!["projects", "push", ids.as_str()], vec!["projects", "discard", ids.as_str(), "--yes"]] {
        let o = w.env.cli().args(&args).output().unwrap();
        assert_eq!(o.status.code(), Some(1), "{args:?} bei laufendem KiCad ohne Daemon: {}", text(&o));
        assert!(text(&o).contains("noch in KiCad offen"), "{}", text(&o));
    }
    assert!(cache.join("Netzteil.kicad_pro").is_file());
    assert_eq!(lock_state(&w)["locked"], true);
    // KiCad ends, but the state still says "offen": only the daemon takes it over
    std::fs::write(w.env.path("kicad-go"), "").unwrap();
    wait_for("KiCad-Attrappe beendet", 10, || !cache.join("~Netzteil.kicad_pro.lck").exists());
    let o = w.env.cli().args(["projects", "push", &id.to_string()]).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("Daemon"), "{}", text(&o));
    std::fs::remove_file(w.env.path("kicad-wait")).unwrap();

    // 5. a leftover can be discarded (only with confirmation); a lock that is
    // somebody else's by now stays, and nobody else releases it by client id
    let meta = cache.join(".git/elager-cli.json");
    let m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&meta).unwrap()).unwrap();
    let ws = m["workstation"].as_str().unwrap().to_string();
    std::fs::write(&meta, std::fs::read_to_string(&meta).unwrap().replace("\"offen\"", "\"fehler\"")).unwrap();
    let (code, v) = w.curl("DELETE", &format!("/api/folder-lock?project={id}&workstation={}", url_enc(&ws)), &w.bearer().iter().map(String::as_str).collect::<Vec<_>>(), None);
    assert_eq!(code, 200, "{v}");
    let (code, v) = w.curl("POST", &format!("/api/folder-lock?project={id}&workstation=PC-Ben&client_id=ben-1"), &["-u", "ben:geheim123"], None);
    assert_eq!(code, 200, "{v}");
    for cid in ["fremd", "ben-1"] {
        let (code, v) = w.curl("DELETE", &format!("/api/folder-lock?project={id}&workstation=PC-Ben&client_id={cid}"), &["-u", "root:geheim123"], None);
        assert_eq!(code, 409, "Admin ist kein Halter: {v}");
    }
    let (code, v) = w.curl("DELETE", &format!("/api/folder-lock?project={id}&workstation=PC-Ben&client_id=fremd"), &["-u", "ben:geheim123"], None);
    assert_eq!(code, 409, "fremde Client-ID: {v}");
    let o = w.env.cli().args(["projects", "discard", &id.to_string()]).stdin(Stdio::null()).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "ohne Terminal nur mit --yes: {}", text(&o));
    let o = w.env.cli().args(["projects", "discard", &id.to_string(), "--yes"]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("ben"), "{}", text(&o));
    assert!(!cache.exists());
    let l = lock_state(&w);
    assert_eq!(l["locked"], true, "{l}");
    assert_eq!(l["lock"]["user"], "ben", "{l}");
    let (code, v) = w.curl("DELETE", &format!("/api/folder-lock?project={id}&workstation=PC-Ben&client_id=ben-1"), &["-u", "ben:geheim123"], None);
    assert_eq!(code, 200, "{v}");
    assert_eq!(lock_state(&w)["locked"], false);
    w.secret_nowhere();
}

#[test]
fn library_waits_for_kicad_and_refuses_unmerged() {
    let Some(w) = World::new("[Bibliothek]\nRuhezeit=1\nAbgleich=2\n") else { return };
    let bare = w.env.path("srv/library.git");
    let clone = w.env.path("data/elager-cli/library");
    let d = w.daemon("daemon.log");
    wait_log("Klon der Bibliothek", 30, Some(&d), || clone.join("Basis.kicad_sym").is_file());
    let other = w.env.path("other");
    git_out(w.env.dir.path(), &["clone", "-q", bare.to_str().unwrap(), other.to_str().unwrap()]);
    let ben = |msg: &str| {
        git_out(&other, &["-c", "user.name=ben", "-c", "user.email=ben@x", "commit", "-qam", msg]);
        git_out(&other, &["push", "-q", "origin", "HEAD:main"]);
    };
    // KiCad has a library file open (its lock file): a change on the server is
    // not pulled into the files KiCad holds; an own change is committed locally
    std::fs::write(clone.join("~Basis.kicad_sym.lck"), "{}").unwrap();
    std::fs::write(other.join("Fremd.kicad_sym"), "fremd\n").unwrap();
    git_out(&other, &["add", "Fremd.kicad_sym"]);
    ben("fremd");
    std::fs::write(clone.join("Eigen.kicad_sym"), "eigen\n").unwrap();
    wait_log("lokaler Commit", 30, Some(&d), || git_out(&clone, &["log", "--format=%s"]).contains("Eigen.kicad_sym"));
    std::thread::sleep(Duration::from_secs(6));
    assert!(!clone.join("Fremd.kicad_sym").exists(), "geholt, obwohl KiCad die Bibliothek offen hat");
    assert!(!git_out(&bare, &["log", "--format=%s", "main"]).contains("Eigen"));
    // KiCad closes the file: pulled and pushed
    std::fs::remove_file(clone.join("~Basis.kicad_sym.lck")).unwrap();
    wait_log("Abgleich nach KiCad", 40, Some(&d), || clone.join("Fremd.kicad_sym").is_file() && git_out(&bare, &["log", "--format=%s", "main"]).contains("Eigen"));
    drop(d);

    // a merge with conflict markers left behind by hand: nothing is committed
    git_out(&other, &["pull", "-q", "--rebase", "origin", "main"]);
    std::fs::write(other.join("Basis.kicad_sym"), "zeile 1\nBEN\nzeile 3\n").unwrap();
    ben("ben");
    let server_head = git_out(&bare, &["rev-parse", "main"]);
    std::fs::write(clone.join("Basis.kicad_sym"), "zeile 1\nANNA\nzeile 3\n").unwrap();
    git_out(&clone, &["-c", "user.name=anna", "-c", "user.email=anna@x", "commit", "-qam", "anna"]);
    git_out(&clone, &["fetch", "-q", bare.to_str().unwrap(), "main"]);
    let o = Command::new("git").current_dir(&clone).args(["-c", "user.name=anna", "-c", "user.email=anna@x", "merge", "FETCH_HEAD"]).env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
    assert!(!o.status.success(), "Konflikt erwartet: {}", text(&o));
    assert!(std::fs::read_to_string(clone.join("Basis.kicad_sym")).unwrap().contains("<<<<<<<"));
    for round in ["mit MERGE_HEAD", "ohne MERGE_HEAD"] {
        let o = w.env.cli().args(["library", "sync"]).output().unwrap();
        assert_eq!(o.status.code(), Some(1), "{round}: {}", text(&o));
        assert_eq!(git_out(&bare, &["rev-parse", "main"]), server_head, "{round}");
        assert!(!git_out(&clone, &["log", "-1", "--format=%s"]).starts_with("Bibliothek:"), "{round}: Konfliktmarken committet");
        let _ = std::fs::remove_file(clone.join(".git/MERGE_HEAD"));
    }
    assert!(git_out(&clone, &["diff", "--name-only", "--diff-filter=U"]).contains("Basis.kicad_sym"));
}

#[test]
fn project_guards_and_rescue() {
    let Some(w) = World::new("[Bibliothek]\nAutomatisch=nein\n[Projekte]\nErneuern=1\nNachlauf=1\nWiederholen=600\n") else { return };
    let folder = std::fs::canonicalize(w.docs.join("projects/Netzteil")).unwrap();
    let auth = w.bearer();
    let auth: Vec<&str> = auth.iter().map(String::as_str).collect();
    let (code, v) = w.curl("POST", "/api/projects", &auth, Some(&serde_json::json!({"bezeichnung": "Netzteil", "handbuch": folder.display().to_string()}).to_string()));
    assert_eq!(code, 200, "{v}");
    let id = v["id"].as_i64().unwrap();
    let andere = w.docs.join("projects/Andere");
    std::fs::create_dir_all(&andere).unwrap();
    std::fs::write(andere.join("Andere.kicad_pro"), "{}\n").unwrap();
    let link_to = |rel: &str| format!("elager://kicad?url={}&project={id}", url_enc(&format!("{}/dav/docs/projects/{rel}", w.url())));
    let link = link_to("Netzteil/Netzteil.kicad_pro");
    let cache = w.env.path(&format!("cache/elager-cli/projects/127.0.0.1_{}/{id}", w.port));
    let lock_state = || w.curl("GET", &format!("/api/folder-lock?project={id}"), &auth, None).1;
    let d = w.daemon("daemon.log");

    // a link to a file the repository lacks, or into another folder: refused,
    // and no lock is left behind
    for (rel, why) in [("Netzteil/Fehlt.kicad_pro", "nicht zu finden"), ("Andere/Andere.kicad_pro", "nicht in den Projektordner")] {
        let o = w.env.cli().args(["open-url", &link_to(rel)]).output().unwrap();
        assert!(!o.status.success(), "{rel}: {}", text(&o));
        assert!(text(&o).contains(why), "{rel}: {}", text(&o));
        assert_eq!(lock_state()["locked"], false, "{rel}: {}", lock_state());
        assert!(!cache.exists(), "{rel}");
    }

    // files git did not take (a hidden note) are moved aside, not deleted
    std::fs::write(w.env.path("kicad-extra"), "").unwrap();
    let o = w.env.cli().args(["open-url", &link]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    wait_log("Kopie beiseitegelegt", 30, Some(&d), || !cache.exists());
    std::fs::remove_file(w.env.path("kicad-extra")).unwrap();
    let r = rescued(&cache);
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(std::fs::read_to_string(r[0].join(".notizen")).unwrap(), "privat\n");
    assert_eq!(lock_state()["locked"], false);
    assert!(std::fs::read_to_string(folder.join("notiz.txt")).unwrap().contains("geaendert"));
    assert!(w.notifications().contains(".notizen"), "{}", w.notifications());
    let o = w.env.cli().args(["projects", "status"]).output().unwrap();
    assert!(text(&o).contains("beiseitegelegt") && text(&o).contains(".notizen"), "{}", text(&o));
    std::fs::remove_dir_all(&r[0]).unwrap();

    // a copy with an unpushed commit whose state file got truncated: opening
    // again moves it aside (the commit survives) instead of deleting it
    std::fs::write(w.env.path("kicad-wait"), "").unwrap();
    let o = w.env.cli().args(["open-url", &link]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    wait_for("Sperrdatei der KiCad-Attrappe", 10, || cache.join("~Netzteil.kicad_pro.lck").exists());
    drop(d);
    std::fs::write(cache.join("notiz.txt"), "lokal\n").unwrap();
    git_out(&cache, &["-c", "user.name=anna", "-c", "user.email=anna@x", "commit", "-qam", "lokaler Stand"]);
    std::fs::write(cache.join(".git/elager-cli.json"), "{\"server\": \"ht").unwrap();
    std::fs::write(w.env.path("kicad-go"), "").unwrap();
    wait_for("KiCad-Attrappe beendet", 10, || !cache.join("~Netzteil.kicad_pro.lck").exists());
    std::fs::remove_file(w.env.path("kicad-wait")).unwrap();
    std::fs::remove_file(w.env.path("kicad-go")).unwrap();
    let o = w.env.cli().args(["projects", "status"]).output().unwrap();
    assert!(text(&o).contains("ohne Zustand"), "{}", text(&o));
    let o = w.env.cli().args(["projects", "push", &id.to_string()]).output().unwrap();
    assert!(!o.status.success(), "{}", text(&o));
    let d = w.daemon("daemon2.log");
    std::thread::sleep(Duration::from_secs(4));
    assert!(cache.join(".git").is_dir(), "der Daemon fasst eine Kopie ohne Zustand nicht an");
    let o = w.env.cli().args(["open-url", &link]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    wait_log("neue Kopie hochgeladen", 30, Some(&d), || !cache.exists());
    let r = rescued(&cache);
    assert_eq!(r.len(), 1, "{r:?}");
    assert!(git_out(&r[0], &["log", "-1", "--format=%s"]).contains("lokaler Stand"));
    assert!(!git_out(&folder, &["log", "--format=%s"]).contains("lokaler Stand"));
    assert_eq!(lock_state()["locked"], false, "{}", lock_state());
    assert!(w.notifications().contains("beiseitegelegt"), "{}", w.notifications());
    let o = w.env.cli().args(["projects", "status"]).output().unwrap();
    assert!(text(&o).contains("beiseitegelegt") && text(&o).contains("log --oneline"), "{}", text(&o));
    drop(d);

    // logged out: the link is not opened
    let o = w.env.cli().arg("logout").output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let o = w.env.cli().args(["open-url", &link]).output().unwrap();
    assert!(!o.status.success(), "{}", text(&o));
    assert!(!cache.exists());
}

/// Copies of `cache` that were moved aside (`<id>.rescued-…`).
fn rescued(cache: &Path) -> Vec<PathBuf> {
    let name = cache.file_name().unwrap().to_string_lossy().into_owned();
    let mut v: Vec<PathBuf> = std::fs::read_dir(cache.parent().unwrap())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{name}.rescued-"))))
        .collect();
    v.sort();
    v
}

fn url_enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}
