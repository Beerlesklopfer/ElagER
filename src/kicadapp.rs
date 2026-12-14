// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The local KiCad programs: finding and starting KiCad, GerbView and kicad-cli,
//! the 3D export of a board (GLB, cached) and the Gerber set of a project folder.
//! Also SolidCraft, the CAD program for enclosures and mechanical parts.

use std::path::{Path, PathBuf};
use std::process::Stdio;

pub use crate::kicadprog::{cache_dir, candidates, launch, Tool};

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

/// Folders kicad-cli looks for 3D models in: the `KICAD*_3DMODEL_DIR`
/// variables, the usual install places of KiCad's model package (Debian:
/// `kicad-packages3d`) and the users' own library checkout (`${ELAGER_LIB}`).
fn model_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = std::env::vars_os()
        .filter(|(k, _)| k.to_str().is_some_and(|k| k.starts_with("KICAD") && k.ends_with("_3DMODEL_DIR")))
        .map(|(_, v)| PathBuf::from(v))
        .collect();
    for d in ["/usr/share/kicad/3dmodels", "/usr/local/share/kicad/3dmodels", "/Applications/KiCad/KiCad.app/Contents/SharedSupport/3dmodels"] {
        roots.push(PathBuf::from(d));
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        // Windows: C:\Program Files\KiCad\<version>\share\kicad\3dmodels
        if let Ok(rd) = std::fs::read_dir(Path::new(&pf).join("KiCad")) {
            roots.extend(rd.flatten().map(|e| e.path().join("share").join("kicad").join("3dmodels")));
        }
    }
    if let Some(lib) = std::env::var_os("ELAGER_LIB").map(PathBuf::from).or_else(|| crate::library::checkout_dir().map(Path::to_path_buf)) {
        roots.push(lib);
    }
    roots.sort();
    roots.dedup();
    roots
}

/// Fingerprint of the model folders: each root and its direct subfolders
/// (`*.3dshapes`) with their modification times. Installing the model package
/// or adding a model folder changes it; a model file replaced deep inside an
/// existing folder does not ("Neu erzeugen" covers that).
fn models_stamp(roots: &[PathBuf]) -> String {
    let mtime = |p: &Path| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let mut parts: Vec<Vec<u8>> = Vec::new();
    for r in roots {
        parts.push(format!("{}={}", r.display(), mtime(r)).into_bytes());
        let mut subs: Vec<PathBuf> = std::fs::read_dir(r).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
        subs.sort();
        for d in subs {
            parts.push(format!("{}={}", d.display(), mtime(&d)).into_bytes());
        }
    }
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    format!("{:016x}", hash(&refs))
}

/// Export `pcb` as GLB with kicad-cli, cached until the board file changes, or
/// while models were missing, until the model folders change ([`models_stamp`]).
/// `refresh` exports anew in any case ("Neu erzeugen"), but an export of the
/// same board that finished after the request came in is taken as it is.
pub async fn board_glb(pcb: &Path, refresh: bool) -> anyhow::Result<Board3d> {
    let lib = crate::library::checkout_dir().filter(|_| std::env::var_os("ELAGER_LIB").is_none()).map(Path::to_path_buf);
    let pcb_owned = pcb.to_path_buf();
    let roots = tokio::task::spawn_blocking(model_roots).await?;
    board_glb_in(&cache_dir().join("board3d"), pcb, refresh, roots, move |tmp| {
        let (lib, pcb) = (lib.clone(), pcb_owned.clone());
        async move { run_cli_export(&candidates(Tool::Cli), lib.as_deref(), &tmp, &pcb).await }
    })
    .await
}

/// When each board's last export finished (cache key → time), for taking a
/// fresh export instead of starting the same one again.
static FINISHED: std::sync::Mutex<Option<std::collections::HashMap<u64, std::time::Instant>>> = std::sync::Mutex::new(None);

fn finished_after(key: u64, t: std::time::Instant) -> bool {
    FINISHED.lock().map(|m| m.as_ref().and_then(|m| m.get(&key)).is_some_and(|f| *f >= t)).unwrap_or(false)
}

fn mark_finished(key: u64) {
    if let Ok(mut m) = FINISHED.lock() {
        m.get_or_insert_with(Default::default).insert(key, std::time::Instant::now());
    }
}

/// [`board_glb`] with the cache folder, the model folders and the exporter
/// (writes the GLB to the given file, returns its log) passed in.
async fn board_glb_in<F, Fut>(dir: &Path, pcb: &Path, refresh: bool, roots: Vec<PathBuf>, export: F) -> anyhow::Result<Board3d>
where
    F: Fn(PathBuf) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<String>>,
{
    // one export at a time: kicad-cli loads every 3D model of the board
    static EXPORTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let asked = std::time::Instant::now();
    let meta = tokio::fs::metadata(pcb).await?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let path_key = hash(&[pcb.as_os_str().as_encoded_bytes()]);
    let ver_key = hash(&[&mtime.to_le_bytes(), &meta.len().to_le_bytes()]);
    let glb = dir.join(format!("{path_key:016x}-{ver_key:016x}.glb"));
    let side = glb.with_extension("missing");
    let stamp_file = glb.with_extension("models");
    let cached = || async {
        if !glb.is_file() {
            return None;
        }
        let missing: Vec<String> = tokio::fs::read_to_string(&side).await.unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(String::from).collect();
        // models were missing: still good only while the model folders are unchanged
        if !missing.is_empty() {
            let stored = tokio::fs::read_to_string(&stamp_file).await.unwrap_or_default();
            let r = roots.clone();
            let now = tokio::task::spawn_blocking(move || models_stamp(&r)).await.unwrap_or_default();
            if stored != now {
                return None;
            }
        }
        Some(Board3d { glb: glb.clone(), missing })
    };
    // a cached board does not wait; a new export waits a bounded time for the running one
    if !refresh {
        if let Some(b) = cached().await {
            return Ok(b);
        }
    }
    let _permit = match tokio::time::timeout(std::time::Duration::from_secs(20), EXPORTS.acquire()).await {
        Ok(p) => p?,
        Err(_) => anyhow::bail!("Ein anderer 3D-Export läuft noch – bitte später erneut versuchen"),
    };
    // meanwhile exported by someone else: a forced refresh takes it only if it is newer than the request
    if !refresh || finished_after(path_key, asked) {
        if let Some(b) = cached().await {
            return Ok(b);
        }
    }
    tokio::fs::create_dir_all(dir).await?;
    let tmp = dir.join(format!("{path_key:016x}.tmp.glb"));
    let r = roots.clone();
    let stamp = tokio::task::spawn_blocking(move || models_stamp(&r)).await?;
    let log = match export(tmp.clone()).await {
        Ok(l) if tmp.is_file() => l,
        Ok(_) => {
            anyhow::bail!("kicad-cli hat keine Datei geschrieben")
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
    };
    // older exports of the same board are no longer needed
    if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
        let prefix = format!("{path_key:016x}-");
        while let Ok(Some(e)) = rd.next_entry().await {
            if e.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
    let missing = missing_models(&log);
    tokio::fs::write(&side, missing.join(",")).await?;
    tokio::fs::write(&stamp_file, stamp).await?;
    tokio::fs::rename(&tmp, &glb).await?;
    mark_finished(path_key);
    Ok(Board3d { glb, missing })
}

/// Runs kicad-cli's GLB export of `pcb` into `tmp`; returns its log.
async fn run_cli_export(progs: &[crate::kicadprog::Program], lib: Option<&Path>, tmp: &Path, pcb: &Path) -> anyhow::Result<String> {
    if progs.is_empty() {
        anyhow::bail!("kicad-cli nicht gefunden (KiCad 9 oder neuer installieren oder ELAGER_KICAD_CLI setzen)");
    }
    let mut err = String::new();
    for p in progs {
        let mut cmd = tokio::process::Command::new(&p.prog);
        cmd.args(&p.pre)
            .args(["pcb", "export", "glb", "-f", "--subst-models", "--include-tracks", "--include-pads", "--include-silkscreen", "--include-soldermask", "-o"])
            .arg(tmp)
            .arg(pcb)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        // the users' own libraries: models written as ${ELAGER_LIB}/… resolve on the server
        if let Some(lib) = lib {
            cmd.env("ELAGER_LIB", lib);
        }
        let out = match tokio::time::timeout(std::time::Duration::from_secs(300), cmd.output()).await {
            Err(_) => {
                err = "kicad-cli hat nach 5 Minuten nicht geantwortet".into();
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
            break;
        }
        return Ok(log);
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

    /// The 3D cache: a cached board is not exported again, "Neu erzeugen"
    /// (refresh) exports anew, missing models are retried once the model
    /// folders change, a complete export is not, and two forced refreshes at
    /// once export only once.
    #[tokio::test]
    async fn board3d_cache_and_refresh() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};
        let d = tempfile::tempdir().unwrap();
        let cache = d.path().join("cache");
        let models = d.path().join("3dmodels");
        std::fs::create_dir_all(&models).unwrap();
        let pcb = d.path().join("Amp.kicad_pcb");
        std::fs::write(&pcb, "(kicad_pcb)").unwrap();
        let runs = Arc::new(AtomicUsize::new(0));
        let log = Arc::new(Mutex::new(String::from("Could not add 3D model for R1.\nFile not found: /x/R.step\n")));
        let export = || {
            let (runs, log) = (runs.clone(), log.clone());
            move |tmp: PathBuf| {
                let (runs, log) = (runs.clone(), log.clone());
                async move {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    runs.fetch_add(1, Ordering::SeqCst);
                    std::fs::write(&tmp, b"glTF").unwrap();
                    Ok(log.lock().unwrap().clone())
                }
            }
        };
        let get = |refresh: bool| {
            let (cache, pcb, models) = (cache.clone(), pcb.clone(), models.clone());
            let ex = export();
            async move { board_glb_in(&cache, &pcb, refresh, vec![models], ex).await.unwrap() }
        };
        let n = || runs.load(Ordering::SeqCst);

        let b = get(false).await;
        assert_eq!((n(), b.missing.clone()), (1, vec!["R1".to_string()]));
        assert!(b.glb.is_file());
        get(false).await;
        assert_eq!(n(), 1, "cached");
        get(true).await;
        assert_eq!(n(), 2, "refresh exports anew");
        // the model package arrives: a new model folder, the board is exported again
        log.lock().unwrap().clear();
        std::fs::create_dir(models.join("Resistor_SMD.3dshapes")).unwrap();
        let b = get(false).await;
        assert_eq!((n(), b.missing.len()), (3, 0));
        // complete: further model folders do not matter
        std::fs::create_dir(models.join("Capacitor_SMD.3dshapes")).unwrap();
        get(false).await;
        assert_eq!(n(), 3);
        // two forced refreshes at once: one export, the other takes it
        let (a, b) = tokio::join!(get(true), get(true));
        assert_eq!(n(), 4);
        assert_eq!(a.glb, b.glb);
        // a changed board is exported, older exports are removed
        std::fs::write(&pcb, "(kicad_pcb (version 2))").unwrap();
        let b = get(false).await;
        assert_eq!(n(), 5);
        let glbs = std::fs::read_dir(&cache).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "glb")).count();
        assert_eq!(glbs, 1);
        assert!(b.glb.is_file());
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
