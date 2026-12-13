// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The local KiCad programs: finding and starting KiCad, GerbView and kicad-cli,
//! the 3D export of a board (GLB, cached) and the Gerber set of a project folder.
//! Also SolidCraft, the CAD program for enclosures and mechanical parts.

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
    found.sort_by_key(|p| crate::domain::kicad::natural(&p.file_name().unwrap_or_default().to_string_lossy()));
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
            Tool::Kicad => out.push(Program::new("/usr/bin/open", &["-a", "KiCad"])),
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
            found.sort_by_key(|p| crate::domain::kicad::natural(&p.display().to_string()));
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
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, format!("{} nicht gefunden", tool.name()));
    for p in candidates(tool) {
        match Command::new(&p.prog).args(&p.pre).args(files).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(mut child) => {
                // a program that dies right away (no display when ElageR runs as a service,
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
                // reap the child when it exits, so no zombie is left behind
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(p.display());
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The board file for a project folder or KiCad file: the `.kicad_pcb` next to the project file,
/// else the first one in the folder.
pub fn pcb_file(path: &Path) -> Option<PathBuf> {
    if path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("kicad_pcb")) {
        return Some(path.to_path_buf());
    }
    if let Some(pcb) = crate::domain::kicad::project_file(path).map(|p| p.with_extension("kicad_pcb")).filter(|p| p.is_file()) {
        return Some(pcb);
    }
    let dir = if path.is_dir() { path } else { path.parent()? };
    let mut pcbs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("kicad_pcb")))
        .filter(|p| !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('~') || n.starts_with('_')))
        .collect();
    pcbs.sort();
    pcbs.into_iter().next()
}

/// Per-user cache folder of ElageR.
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

fn hash(parts: &[&[u8]]) -> u64 {
    // FNV-1a: stable across Rust versions, enough for cache keys
    let mut h: u64 = 0xcbf29ce484222325;
    for p in parts {
        for b in p.iter().chain(&[0xff]) {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

/// Result of a 3D export: the GLB file and the designators whose 3D model was not found.
pub struct Board3d {
    pub glb: PathBuf,
    pub missing: Vec<String>,
}

/// Designators whose 3D model kicad-cli could not load. KiCad writes its messages in the
/// language set in KiCad, so this does not read the wording: a message line is followed by
/// a line naming the model file, and the designator is the word of the form `RV1` in it.
fn missing_models(log: &str) -> Vec<String> {
    const MODEL: [&str; 6] = [".step", ".stp", ".wrl", ".wrz", ".igs", ".iges"];
    let lines: Vec<&str> = log.lines().collect();
    let is_ref = |w: &str| {
        let letters = w.chars().take_while(|c| c.is_ascii_alphabetic()).count();
        letters > 0 && letters < w.len() && w[letters..].starts_with(|c: char| c.is_ascii_digit()) && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let mut out: Vec<String> = lines
        .windows(2)
        .filter(|w| {
            let next = w[1].to_ascii_lowercase();
            MODEL.iter().any(|m| next.contains(m)) && !MODEL.iter().any(|m| w[0].to_ascii_lowercase().contains(m))
        })
        .flat_map(|w| w[0].split_whitespace().map(|t| t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')).filter(|t| is_ref(t)).map(String::from).collect::<Vec<_>>())
        .collect();
    out.sort_by_key(|r| crate::domain::kicad::natural(r));
    out.dedup();
    out
}

/// Export `pcb` as GLB with kicad-cli, cached until the board file changes.
pub async fn board_glb(pcb: &Path) -> anyhow::Result<Board3d> {
    // one export at a time: kicad-cli loads every 3D model of the board
    static EXPORTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let meta = tokio::fs::metadata(pcb).await?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let path_key = hash(&[pcb.as_os_str().as_encoded_bytes()]);
    let ver_key = hash(&[&mtime.to_le_bytes(), &meta.len().to_le_bytes()]);
    let dir = cache_dir().join("board3d");
    let glb = dir.join(format!("{path_key:016x}-{ver_key:016x}.glb"));
    let side = glb.with_extension("missing");
    // a cached board does not wait; a new export waits a bounded time for the running one
    if glb.is_file() {
        let missing = tokio::fs::read_to_string(&side).await.unwrap_or_default();
        return Ok(Board3d { glb, missing: missing.split(',').filter(|s| !s.is_empty()).map(String::from).collect() });
    }
    let _permit = match tokio::time::timeout(std::time::Duration::from_secs(20), EXPORTS.acquire()).await {
        Ok(p) => p?,
        Err(_) => anyhow::bail!("Ein anderer 3D-Export läuft noch – bitte später erneut versuchen"),
    };
    if glb.is_file() {
        let missing = tokio::fs::read_to_string(&side).await.unwrap_or_default();
        return Ok(Board3d { glb, missing: missing.split(',').filter(|s| !s.is_empty()).map(String::from).collect() });
    }
    tokio::fs::create_dir_all(&dir).await?;
    let tmp = dir.join(format!("{path_key:016x}.tmp.glb"));
    let progs = candidates(Tool::Cli);
    if progs.is_empty() {
        anyhow::bail!("kicad-cli nicht gefunden (KiCad 9 oder neuer installieren oder ELAGER_KICAD_CLI setzen)");
    }
    let mut err = String::new();
    for p in progs {
        let mut cmd = tokio::process::Command::new(&p.prog);
        cmd.args(&p.pre)
            .args(["pcb", "export", "glb", "-f", "--subst-models", "--include-tracks", "--include-pads", "--include-silkscreen", "--include-soldermask", "-o"])
            .arg(&tmp)
            .arg(pcb)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        // the users' own libraries: models written as ${ELAGER_LIB}/… resolve on the server
        if let Some(lib) = crate::library::checkout_dir().filter(|_| std::env::var_os("ELAGER_LIB").is_none()) {
            cmd.env("ELAGER_LIB", lib);
        }
        let out = match tokio::time::timeout(std::time::Duration::from_secs(300), cmd.output()).await {
            Err(_) => {
                err = "kicad-cli hat nach 5 Minuten nicht geantwortet".into();
                let _ = tokio::fs::remove_file(&tmp).await;
                break;
            }
            Ok(Err(e)) => {
                err = format!("{}: {e}", p.display());
                continue;
            }
            Ok(Ok(o)) => o,
        };
        let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if !out.status.success() || !tmp.is_file() {
            let tail: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).collect();
            err = format!("kicad-cli: {}", tail[tail.len().saturating_sub(3)..].join(" / "));
            let _ = tokio::fs::remove_file(&tmp).await;
            break;
        }
        // older exports of the same board are no longer needed
        if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
            let prefix = format!("{path_key:016x}-");
            while let Ok(Some(e)) = rd.next_entry().await {
                if e.file_name().to_string_lossy().starts_with(&prefix) {
                    let _ = tokio::fs::remove_file(e.path()).await;
                }
            }
        }
        let missing = missing_models(&log);
        tokio::fs::write(&side, missing.join(",")).await?;
        tokio::fs::rename(&tmp, &glb).await?;
        return Ok(Board3d { glb, missing });
    }
    anyhow::bail!(if err.is_empty() { "kicad-cli nicht startbar".to_string() } else { err })
}

/// Extensions of Gerber and drill files that make up a fabrication set.
fn is_fab_file(name: &str) -> bool {
    crate::files::classify(name) == "gerber" && !name.to_ascii_lowercase().ends_with(".gbrjob")
}

/// The Gerber set of a project folder: the directory (the folder itself or below it, not in
/// backups) holding the most Gerber/drill files, with those files sorted by name.
pub fn gerber_set(fa: &crate::files::FileAccess, root: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    let mut by_dir: std::collections::BTreeMap<PathBuf, Vec<PathBuf>> = Default::default();
    for (f, _) in crate::files::find_files(fa, root, 4, 5000) {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let in_backup = f.strip_prefix(root).ok().is_some_and(|rel| {
            rel.components().any(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase().contains("backup"))
        });
        if is_fab_file(&name) && !in_backup {
            if let Some(d) = f.parent() {
                by_dir.entry(d.to_path_buf()).or_default().push(f);
            }
        }
    }
    // most files wins; on a tie the shallower directory
    let (dir, mut files) = by_dir.into_iter().max_by(|a, b| a.1.len().cmp(&b.1.len()).then(b.0.components().count().cmp(&a.0.components().count())))?;
    files.sort();
    Some((dir, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_missing_models() {
        let en = "Could not add 3D model for RV1.\nFile not found: ${KICAD10_3DMODEL_DIR}/P.3dshapes/PT-10.step\nCould not add 3D model for J1.\nFile not found: /x/J.wrl\nBinary GLTF file 'b.glb' created.";
        assert_eq!(missing_models(en), vec!["J1", "RV1"]);
        let de = "3D-Modell für D4 konnte nicht hinzugefügt werden.\nDatei nicht gefunden: ${KICAD9_3DMODEL_DIR}/Diode_THT.3dshapes/D_DO-15.wrl\nExportiert in 0.8 s";
        assert_eq!(missing_models(de), vec!["D4"]);
    }

    #[test]
    fn finds_pcb_and_gerbers() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("Amp");
        std::fs::create_dir_all(root.join("gerber")).unwrap();
        std::fs::create_dir_all(root.join("Amp-backups")).unwrap();
        for f in ["Amp.kicad_pro", "Amp.kicad_pcb", "Other.kicad_pcb", "x.gbr", "gerber/a-F_Cu.gbr", "gerber/a-B_Cu.gbr", "gerber/a.drl", "gerber/a-job.gbrjob"] {
            std::fs::write(root.join(f), "").unwrap();
        }
        for i in 0..5 {
            std::fs::write(root.join(format!("Amp-backups/{i}.gbr")), "").unwrap();
        }
        assert_eq!(pcb_file(&root).unwrap(), root.join("Amp.kicad_pcb"));
        let fa = crate::files::FileAccess::new(&[d.path().to_path_buf()], &[]).unwrap();
        let (dir, files) = gerber_set(&fa, &root.canonicalize().unwrap()).unwrap();
        assert!(dir.ends_with("gerber"));
        assert_eq!(files.len(), 3);
    }
}
