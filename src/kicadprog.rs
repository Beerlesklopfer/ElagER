// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Finding and starting the local KiCad programs (KiCad, GerbView, kicad-cli)
//! and SolidCraft, plus the per-user cache folder. Free of database and server
//! code: shared by the server (`kicadapp`) and the workstation client
//! (`elager-cli`, which includes this file as its own module).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    Kicad,
    Gerbview,
    Cli,
    SolidCraft,
}

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Tool::Kicad => "kicad",
            Tool::Gerbview => "gerbview",
            Tool::Cli => "kicad-cli",
            Tool::SolidCraft => "solidcraft",
        }
    }
    /// Environment variable that names the program explicitly.
    fn env(self) -> &'static str {
        match self {
            Tool::Kicad => "ELAGER_KICAD",
            Tool::Gerbview => "ELAGER_GERBVIEW",
            Tool::Cli => "ELAGER_KICAD_CLI",
            Tool::SolidCraft => "ELAGER_SOLIDCRAFT",
        }
    }
}

/// A program plus the arguments that come before the files
/// (AppImage applet name, `flatpak run …`, `open -a …`).
#[derive(Clone, Debug)]
pub struct Program {
    pub prog: PathBuf,
    pub pre: Vec<String>,
}

impl Program {
    fn new(prog: impl Into<PathBuf>, pre: &[&str]) -> Self {
        Program { prog: prog.into(), pre: pre.iter().map(|s| s.to_string()).collect() }
    }
    pub fn display(&self) -> String {
        std::iter::once(self.prog.display().to_string()).chain(self.pre.iter().cloned()).collect::<Vec<_>>().join(" ")
    }
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(h) = std::env::var_os("HOME") {
        dirs.push(Path::new(&h).join(".local/bin"));
    }
    dirs.extend(["/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    dirs
}

/// KiCad AppImages (`/opt`, `~/Applications`, `~/.local/bin`), newest name last.
fn appimages() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("/opt")];
    if let Some(h) = std::env::var_os("HOME") {
        dirs.push(Path::new(&h).join("Applications"));
        dirs.push(Path::new(&h).join(".local/bin"));
    }
    let mut found: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    let n = n.to_ascii_lowercase();
                    n.starts_with("kicad") && n.ends_with(".appimage")
                })
        })
        .collect();
    found.sort_by_key(|p| natural(&p.file_name().unwrap_or_default().to_string_lossy()));
    found
}

fn flatpak_installed() -> bool {
    let mut roots = vec![PathBuf::from("/var/lib/flatpak/app/org.kicad.KiCad")];
    if let Some(h) = std::env::var_os("HOME") {
        roots.push(Path::new(&h).join(".local/share/flatpak/app/org.kicad.KiCad"));
    }
    roots.iter().any(|r| r.is_dir())
}

/// Every way to start `tool` on this machine, best first.
pub fn candidates(tool: Tool) -> Vec<Program> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os(tool.env()).filter(|p| !p.is_empty()) {
        out.push(Program::new(p, &[]));
    }
    if tool == Tool::SolidCraft {
        if cfg!(target_os = "macos") {
            out.push(Program::new("/Applications/SolidCraft.app/Contents/MacOS/solidcraft", &[]));
        } else if cfg!(windows) {
            for (var, sub) in [("LOCALAPPDATA", "Programs\\SolidCraft"), ("ProgramFiles", "SolidCraft"), ("ProgramW6432", "SolidCraft")] {
                if let Some(base) = std::env::var_os(var) {
                    out.push(Program::new(Path::new(&base).join(sub).join("solidcraft.exe"), &[]));
                }
            }
        } else {
            out.extend(search_dirs().into_iter().map(|d| d.join("solidcraft")).find(|p| p.is_file()).map(|p| Program::new(p, &[])));
        }
        out.retain(|p| p.prog.is_file());
        return out;
    }
    if cfg!(target_os = "macos") {
        let base = Path::new("/Applications/KiCad");
        match tool {
            Tool::Kicad => {
                // the program inside the bundle first: a child that can be waited
                // for and that has the project file in its command line (elager-cli
                // watches it); `open -a` hands over and ends at once
                out.push(Program::new(base.join("KiCad.app/Contents/MacOS/kicad"), &[]));
                if let Some(h) = std::env::var_os("HOME") {
                    out.push(Program::new(Path::new(&h).join("Applications/KiCad/KiCad.app/Contents/MacOS/kicad"), &[]));
                }
                out.push(Program::new("/usr/bin/open", &["-a", "KiCad"]));
            }
            Tool::Gerbview => out.push(Program::new(base.join("GerbView.app/Contents/MacOS/gerbview"), &[])),
            Tool::Cli => out.push(Program::new(base.join("KiCad.app/Contents/MacOS/kicad-cli"), &[])),
            Tool::SolidCraft => {} // handled above
        }
        out.retain(|p| p.prog.is_file());
    } else if cfg!(windows) {
        for base in ["ProgramFiles", "ProgramW6432"].iter().filter_map(std::env::var_os) {
            let mut found: Vec<PathBuf> = std::fs::read_dir(Path::new(&base).join("KiCad"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path().join("bin").join(format!("{}.exe", tool.name())))
                .filter(|p| p.is_file())
                .collect();
            found.sort_by_key(|p| natural(&p.display().to_string()));
            if let Some(p) = found.pop() {
                out.push(Program::new(p, &[]));
            }
        }
    } else {
        if let Some(p) = search_dirs().into_iter().map(|d| d.join(tool.name())).find(|p| p.is_file()) {
            out.push(Program::new(p, &[]));
        }
        if let Some(a) = appimages().pop() {
            out.push(Program::new(a, &[tool.name()]));
        }
        if flatpak_installed() {
            if let Some(fp) = search_dirs().into_iter().map(|d| d.join("flatpak")).find(|p| p.is_file()) {
                let cmd = format!("--command={}", tool.name());
                match tool {
                    Tool::Kicad => out.push(Program::new(fp, &["run", "org.kicad.KiCad"])),
                    _ => out.push(Program::new(fp, &["run", &cmd, "org.kicad.KiCad"])),
                }
            }
        }
    }
    out
}

/// Start `tool` with `files`, detached; returns the program that was started.
pub fn launch(tool: Tool, files: &[PathBuf]) -> std::io::Result<String> {
    let (how, mut child) = try_spawn(candidates(tool), tool, files, &[], &[])?;
    // reap the child when it exits, so no zombie is left behind
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(how)
}

/// Start `tool` with `files` and the extra environment `env`; returns the
/// program that was started and its process, which the caller waits for (it
/// may have ended already, successfully, e.g. after handing over to a running
/// instance). A program named in the tool's environment variable
/// (`ELAGER_KICAD`, …) is the only one tried: no fall back to another installed
/// version that the caller would then watch instead. `prefix`: a command the
/// program is started through (e.g. `systemd-run --user --scope … --`, so it
/// does not live in the caller's service and survives its end); when that
/// fails, the program is started directly. On Unix it gets its own session.
/// (Used by elager-cli.)
#[allow(dead_code)]
pub fn spawn(tool: Tool, files: &[PathBuf], env: &[(&str, &std::ffi::OsStr)], prefix: &[String]) -> std::io::Result<(String, std::process::Child)> {
    let mut list = candidates(tool);
    if std::env::var_os(tool.env()).is_some_and(|p| !p.is_empty()) {
        list.truncate(1);
    }
    try_spawn(list, tool, files, env, prefix)
}

fn try_spawn(list: Vec<Program>, tool: Tool, files: &[PathBuf], env: &[(&str, &std::ffi::OsStr)], prefix: &[String]) -> std::io::Result<(String, std::process::Child)> {
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, format!("{} nicht gefunden", tool.name()));
    let attempts: Vec<&[String]> = if prefix.is_empty() { vec![&[]] } else { vec![prefix, &[]] };
    for p in list {
      for pre in &attempts {
        let mut cmd = match pre.split_first() {
            Some((first, rest)) => {
                let mut c = Command::new(first);
                c.args(rest).arg(&p.prog);
                c
            }
            None => Command::new(&p.prog),
        };
        cmd.args(&p.pre).args(files).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some((k, v)) = utf8_locale() {
            cmd.env(k, v);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        #[cfg(unix)]
        if !prefix.is_empty() || !env.is_empty() {
            use std::os::unix::process::CommandExt;
            // SAFETY: setsid() is async-signal-safe and touches no Rust state.
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
        }
        // Windows: its own process group, no console – it outlives the daemon
        // and a Ctrl-C in the daemon's terminal does not reach it
        #[cfg(windows)]
        if !prefix.is_empty() || !env.is_empty() {
            use std::os::windows::process::CommandExt;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        }
        match cmd.spawn() {
            Ok(mut child) => {
                // a program that dies right away (no display when ElagER runs as a service,
                // broken install) has not opened anything: try the next one, report the error
                let until = std::time::Instant::now() + std::time::Duration::from_millis(400);
                let mut failed = None;
                while std::time::Instant::now() < until {
                    match child.try_wait() {
                        Ok(Some(st)) if !st.success() => {
                            failed = Some(st);
                            break;
                        }
                        Ok(Some(_)) => break,
                        Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                        Err(_) => break,
                    }
                }
                if let Some(st) = failed {
                    last = std::io::Error::other(format!("{} endete sofort ({st}) – fehlt die grafische Sitzung (DISPLAY/WAYLAND_DISPLAY)?", p.display()));
                    continue;
                }
                return Ok((p.display(), child));
            }
            Err(e) => last = e,
        }
      }
    }
    Err(last)
}

/// Locale for a KiCad child process. KiCad (wxWidgets) decodes its arguments
/// with the C library's locale; under a service without `LANG` that is "C",
/// and a path such as `Fräslift` arrives as `Fr??slift`. When the current
/// locale is not UTF-8, the child gets `LC_CTYPE=C.UTF-8` (Linux, always present
/// with glibc 2.35+, Debian/Ubuntu and RHEL/Fedora long before, and musl; a
/// system without it falls back to "C" as before). Only the character set
/// changes: the language of KiCad's messages still follows `LANG`/`LC_MESSAGES`.
/// A non-UTF-8 `LC_ALL` would override `LC_CTYPE`, so then `LC_ALL` itself
/// becomes `C.UTF-8` (messages in English; the 3D export reads English
/// and German kicad-cli output). Elsewhere nothing is changed.
pub fn utf8_locale() -> Option<(&'static str, &'static str)> {
    utf8_locale_for(|k| std::env::var(k).ok())
}

fn utf8_locale_for(get: impl Fn(&str) -> Option<String>) -> Option<(&'static str, &'static str)> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    // POSIX: the first non-empty of LC_ALL, LC_CTYPE, LANG decides the charset
    let cur = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|k| get(k).filter(|v| !v.is_empty()));
    let utf8 = cur.is_some_and(|v| {
        let v = v.to_ascii_lowercase();
        v.contains("utf-8") || v.contains("utf8")
    });
    if utf8 {
        None
    } else if get("LC_ALL").is_some_and(|v| !v.is_empty()) {
        Some(("LC_ALL", "C.UTF-8"))
    } else {
        Some(("LC_CTYPE", "C.UTF-8"))
    }
}

/// Per-user cache folder of ElagER.
pub fn cache_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Caches"))
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or(home.map(|h| h.join(".cache")))
    };
    base.unwrap_or_else(std::env::temp_dir).join("elager")
}

/// Sort key "name, number, rest" (KiCad 8 before KiCad 10).
fn natural(r: &str) -> (String, u64, String) {
    let prefix: String = r.chars().take_while(|c| !c.is_ascii_digit()).collect();
    let rest = &r[prefix.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (prefix, digits.parse().unwrap_or(0), rest[digits.len()..].to_string())
}

#[cfg(all(test, target_os = "linux"))]
mod locale_tests {
    use super::utf8_locale_for;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn utf8_forced_only_without_utf8_locale() {
        assert_eq!(utf8_locale_for(env(&[])), Some(("LC_CTYPE", "C.UTF-8")));
        assert_eq!(utf8_locale_for(env(&[("LANG", "C")])), Some(("LC_CTYPE", "C.UTF-8")));
        // only the charset: LANG keeps the message language
        assert_eq!(utf8_locale_for(env(&[("LANG", "de_DE.ISO-8859-15")])), Some(("LC_CTYPE", "C.UTF-8")));
        assert_eq!(utf8_locale_for(env(&[("LC_CTYPE", "C"), ("LANG", "de_DE.UTF-8")])), Some(("LC_CTYPE", "C.UTF-8")));
        assert_eq!(utf8_locale_for(env(&[("LANG", "de_DE.UTF-8")])), None);
        assert_eq!(utf8_locale_for(env(&[("LC_ALL", ""), ("LANG", "C.utf8")])), None);
        // LC_ALL wins over LANG
        assert_eq!(utf8_locale_for(env(&[("LC_ALL", "POSIX"), ("LANG", "de_DE.UTF-8")])), Some(("LC_ALL", "C.UTF-8")));
        assert_eq!(utf8_locale_for(env(&[("LC_CTYPE", "en_US.UTF-8")])), None);
    }
}
