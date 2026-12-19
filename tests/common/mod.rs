// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Helpers of the `elager-cli` end-to-end tests: a temporary HOME with XDG
//! folders, the programs started with only these, processes stopped on drop.
#![allow(dead_code)]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

pub const ELAGER: &str = env!("CARGO_BIN_EXE_elager");
pub const CLI: &str = env!("CARGO_BIN_EXE_elager-cli");

pub struct Env {
    pub dir: tempfile::TempDir,
}

pub fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

impl Env {
    pub fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        for d in ["run", "state", "home", "config", "cache", "data", "bin"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        std::fs::set_permissions(dir.path().join("run"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let shim = dir.path().join("bin/notify-send");
        // notifications are recorded, not shown
        std::fs::write(&shim, format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n", dir.path().join("notify.log").display())).unwrap();
        std::fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("ElageR.ini"), "").unwrap();
        Env { dir }
    }
    pub fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }
    pub fn setup(&self, mut c: Command) -> Command {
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
            .env("XDG_DATA_HOME", self.path("data"))
            .env("ELAGER_CLI_STORE", "file")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY");
        c
    }
    pub fn elager(&self) -> Command {
        let mut c = self.setup(Command::new(ELAGER));
        c.arg("--config").arg(self.path("ElageR.ini")).arg("--no-browser");
        c
    }
    pub fn cli(&self) -> Command {
        self.setup(Command::new(CLI))
    }
    pub fn cli_with_stdin(&self, args: &[&str], input: &str) -> Output {
        let mut child = self.cli().args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }
}

pub struct Proc(pub Child, pub PathBuf);

impl Proc {
    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.1).unwrap_or_default()
    }
    pub fn wait_log(&self, what: &str) {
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

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

pub fn spawn(mut c: Command, log: PathBuf) -> Proc {
    let f = std::fs::File::create(&log).unwrap();
    let child = c.stdin(Stdio::null()).stdout(f.try_clone().unwrap()).stderr(f).spawn().unwrap();
    Proc(child, log)
}

/// Writes an executable script (Unix): to a temporary name, closed, made
/// executable, then renamed into place – the file is never executed while open
/// for writing in this process.
#[cfg(unix)]
pub fn write_script(path: &std::path::Path, content: &str) {
    use std::os::unix::fs::PermissionsExt;
    let tmp = path.with_extension("tmp-script");
    std::fs::write(&tmp, content).unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

/// Spawns `cmd`, retrying for a while on "Text file busy" (ETXTBSY): another
/// thread of the test binary may have forked while a script it runs was still
/// open for writing, and the child keeps that descriptor until its own exec.
pub fn spawn_retry(cmd: &mut std::process::Command) -> std::process::Child {
    let mut last = None;
    for _ in 0..50 {
        match cmd.spawn() {
            Ok(c) => return c,
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => panic!("{e}"),
        }
    }
    panic!("{}", last.map(|e| e.to_string()).unwrap_or_default())
}
