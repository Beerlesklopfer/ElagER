// SPDX-FileCopyrightText: 2026 ElagER contributors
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
    /// A forced refresh answered with an export younger than a minute (board and models unchanged).
    pub recent: bool,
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

/// KiCad's model folder next to a kicad-cli outside the system folders, e.g.
/// an unpacked AppImage: `/opt/kicad-10.0.6/bin/kicad-cli` →
/// `/opt/kicad-10.0.6/share/kicad/3dmodels` (if it exists).
fn bundled_models(prog: &Path) -> Option<PathBuf> {
    if !prog.is_absolute() {
        return None;
    }
    let d = prog.parent()?.parent()?.join("share").join("kicad").join("3dmodels");
    d.is_dir().then_some(d)
}

/// KiCad versions whose `KICAD<n>_3DMODEL_DIR` boards may name.
const MODEL_VARS: std::ops::RangeInclusive<u32> = 6..=11;

/// Variables for kicad-cli `prog`: `KICAD<n>_3DMODEL_DIR` pointing to its own
/// model folder ([`bundled_models`]) for every version that is not set
/// already (`is_set`), so a KiCad unpacked to /opt finds its models without
/// setting them by hand.
fn model_env(prog: &Path, is_set: impl Fn(&str) -> bool) -> Vec<(String, PathBuf)> {
    let Some(d) = bundled_models(prog) else { return vec![] };
    MODEL_VARS.map(|n| format!("KICAD{n}_3DMODEL_DIR")).filter(|k| !is_set(k)).map(|k| (k, d.clone())).collect()
}

/// Where kicad-cli looks for 3D models: the `KICAD*_3DMODEL_DIR` variables,
/// the model folder next to each kicad-cli ([`bundled_models`]), the usual
/// install places of KiCad's model package (Debian: `kicad-packages3d`); and
/// the users' own library (`${ELAGER_LIB}`), returned apart: there only the
/// model folders count ([`models_stamp`]).
fn model_roots() -> (Vec<PathBuf>, Option<PathBuf>) {
    let mut roots: Vec<PathBuf> = std::env::vars_os()
        .filter(|(k, _)| k.to_str().is_some_and(|k| k.starts_with("KICAD") && k.ends_with("_3DMODEL_DIR")))
        .map(|(_, v)| PathBuf::from(v))
        .collect();
    roots.extend(candidates(Tool::Cli).iter().filter_map(|p| bundled_models(&p.prog)));
    for d in ["/usr/share/kicad/3dmodels", "/usr/local/share/kicad/3dmodels", "/Applications/KiCad/KiCad.app/Contents/SharedSupport/3dmodels"] {
        roots.push(PathBuf::from(d));
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        // Windows: C:\Program Files\KiCad\<version>\share\kicad\3dmodels
        if let Ok(rd) = std::fs::read_dir(Path::new(&pf).join("KiCad")) {
            roots.extend(rd.flatten().map(|e| e.path().join("share").join("kicad").join("3dmodels")));
        }
    }
    roots.sort();
    roots.dedup();
    let lib = std::env::var_os("ELAGER_LIB").map(PathBuf::from).or_else(|| crate::library::checkout_dir().map(Path::to_path_buf));
    (roots, lib)
}

/// Fingerprint of the model folders, by modification times: the direct
/// subfolders (`*.3dshapes`) of each model root; in the users' library only its
/// model folders (`3d`, `3dmodels`, `*.3dshapes`), so a push of symbols or
/// footprints changes nothing. Hidden entries (`.git`) never count.
/// Installing the model package or adding a model changes it; a model file
/// replaced deep inside a folder does not ("Neu erzeugen" covers that).
fn models_stamp(roots: &[PathBuf], lib: Option<&Path>) -> String {
    let mtime = |p: &Path| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let subdirs = |r: &Path| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(r)
            .map(|rd| rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).filter(|p| p.is_dir()).collect())
            .unwrap_or_default();
        v.sort();
        v
    };
    let mut parts: Vec<String> = Vec::new();
    for r in roots {
        // not the root's own time: a hidden entry in it would change that
        parts.push(format!("{}={}", r.display(), r.is_dir()));
        parts.extend(subdirs(r).iter().map(|d| format!("{}={}", d.display(), mtime(d))));
    }
    if let Some(lib) = lib {
        let model_dir = |p: &Path| {
            let n = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            n == "3d" || n == "3dmodels" || n.ends_with(".3dshapes")
        };
        for d in subdirs(lib).into_iter().filter(|d| model_dir(d)) {
            parts.push(format!("{}={}", d.display(), mtime(&d)));
            parts.extend(subdirs(&d).iter().map(|s| format!("{}={}", s.display(), mtime(s))));
        }
    }
    let refs: Vec<&[u8]> = parts.iter().map(|s| s.as_bytes()).collect();
    format!("{:016x}", hash(&refs))
}

/// Timing of [`board_glb_in`]: how long a request waits for an export of
/// another board, and how young an export may be to answer a forced refresh.
#[derive(Clone, Copy)]
struct Timing {
    other_board_wait: std::time::Duration,
    cooldown: std::time::Duration,
}

const TIMING: Timing = Timing { other_board_wait: std::time::Duration::from_secs(20), cooldown: std::time::Duration::from_secs(60) };

/// Export `pcb` as GLB with kicad-cli, cached until the board file changes, or
/// while models were missing, until the model folders change ([`models_stamp`]).
/// `refresh` exports anew ("Neu erzeugen"), except when an export of the same
/// board started after the request came in, or the last one is younger than a
/// minute with the model folders unchanged (`recent`).
pub async fn board_glb(pcb: &Path, refresh: bool) -> anyhow::Result<Board3d> {
    let lib = crate::library::checkout_dir().filter(|_| std::env::var_os("ELAGER_LIB").is_none()).map(Path::to_path_buf);
    let pcb_owned = pcb.to_path_buf();
    let (roots, models_lib) = tokio::task::spawn_blocking(model_roots).await?;
    board_glb_in(&cache_dir().join("board3d"), pcb, refresh, roots, models_lib, TIMING, move |tmp| {
        let (lib, pcb) = (lib.clone(), pcb_owned.clone());
        async move { run_cli_export(&candidates(Tool::Cli), lib.as_deref(), &tmp, &pcb).await }
    })
    .await
}

type Started = std::sync::Mutex<Option<std::collections::HashMap<u64, (std::sync::Arc<tokio::sync::Mutex<()>>, u64)>>>;

/// Per board (cache key): the lock that queues its exports and how many of
/// its exports have started so far. A counter, not a clock: "started after
/// the request" is `starts > ticket`, with no tick in which both look equal.
static BOARDS: Started = std::sync::Mutex::new(None);

fn board_entry<R>(key: u64, f: impl FnOnce(&mut (std::sync::Arc<tokio::sync::Mutex<()>>, u64)) -> R) -> R {
    let mut m = BOARDS.lock().unwrap_or_else(|e| e.into_inner());
    f(m.get_or_insert_with(Default::default).entry(key).or_insert_with(|| (Default::default(), 0)))
}

fn board_lock(key: u64) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    board_entry(key, |e| e.0.clone())
}

/// The ticket of a request: the number of exports of the board started so far.
fn board_ticket(key: u64) -> u64 {
    board_entry(key, |e| e.1)
}

/// Whether an export of the board started after the request with `ticket` came in.
fn started_after(key: u64, ticket: u64) -> bool {
    board_entry(key, |e| e.1 > ticket)
}

fn mark_started(key: u64) {
    board_entry(key, |e| e.1 += 1);
}

/// Writes `data` to `path` through a temporary file and a rename (readers see
/// the old or the new content, never a part).
async fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("")));
    tokio::fs::write(&tmp, data).await?;
    tokio::fs::rename(&tmp, path).await
}

/// [`board_glb`] with the cache folder, the model folders, the timing and the
/// exporter (writes the GLB to the given file, returns its log) passed in.
#[allow(clippy::too_many_arguments)]
async fn board_glb_in<F, Fut>(dir: &Path, pcb: &Path, refresh: bool, roots: Vec<PathBuf>, lib: Option<PathBuf>, timing: Timing, export: F) -> anyhow::Result<Board3d>
where
    F: Fn(PathBuf) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<String>>,
{
    // one export at a time: kicad-cli loads every 3D model of the board
    static EXPORTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    // the moment the request came in: before the first await, so a request is
    // registered before any export it may share can start
    let path_key = hash(&[pcb.as_os_str().as_encoded_bytes()]);
    let asked = board_ticket(path_key);
    let meta = tokio::fs::metadata(pcb).await?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let ver_key = hash(&[&mtime.to_le_bytes(), &meta.len().to_le_bytes()]);
    let glb = dir.join(format!("{path_key:016x}-{ver_key:016x}.glb"));
    let side = glb.with_extension("missing");
    let stamp_file = glb.with_extension("models");
    let stamp_now = || {
        let (r, l) = (roots.clone(), lib.clone());
        async move { tokio::task::spawn_blocking(move || models_stamp(&r, l.as_deref())).await.unwrap_or_default() }
    };
    // the cached export, if any; `need_stamp`: only while the model folders are unchanged
    let (glb_r, side_r, stamp_r, stamp_now_r) = (&glb, &side, &stamp_file, &stamp_now);
    let cached = move |need_stamp: bool| async move {
        if !glb_r.is_file() {
            return None;
        }
        let missing: Vec<String> = tokio::fs::read_to_string(side_r).await.unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(String::from).collect();
        if need_stamp || !missing.is_empty() {
            let stored = tokio::fs::read_to_string(stamp_r).await.unwrap_or_default();
            if stored != stamp_now_r().await {
                return None;
            }
        }
        Some(Board3d { glb: glb_r.clone(), missing, recent: false })
    };
    // a forced refresh right after an export of the unchanged board and models: that export
    let young = || async {
        let age = tokio::fs::metadata(&glb).await.ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok());
        age.is_some_and(|a| a < timing.cooldown)
    };
    if !refresh {
        if let Some(b) = cached(false).await {
            return Ok(b);
        }
    } else if young().await {
        if let Some(b) = cached(true).await {
            return Ok(Board3d { recent: true, ..b });
        }
    }
    // exports of the same board queue without a limit (the running one is about to answer);
    // another board's export is waited for a bounded time only
    let lock = board_lock(path_key);
    let _board = lock.lock().await;
    if !refresh || started_after(path_key, asked) {
        if let Some(b) = cached(false).await {
            return Ok(b);
        }
    }
    let _permit = match tokio::time::timeout(timing.other_board_wait, EXPORTS.acquire()).await {
        Ok(p) => p?,
        Err(_) => anyhow::bail!("Ein anderer 3D-Export läuft noch – bitte später erneut versuchen"),
    };
    mark_started(path_key);
    tokio::fs::create_dir_all(dir).await?;
    let tmp = dir.join(format!("{path_key:016x}.tmp.glb"));
    let stamp = stamp_now().await;
    let log = match export(tmp.clone()).await {
        Ok(l) if tmp.is_file() => l,
        Ok(_) => anyhow::bail!("kicad-cli hat keine Datei geschrieben"),
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
    };
    let missing = missing_models(&log);
    write_atomic(&side, missing.join(",").as_bytes()).await?;
    write_atomic(&stamp_file, stamp.as_bytes()).await?;
    // replaces a served export of the same state in one step: a reader never misses it
    tokio::fs::rename(&tmp, &glb).await?;
    // older exports of the same board are no longer needed
    if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
        let prefix = format!("{path_key:016x}-");
        let current = format!("{path_key:016x}-{ver_key:016x}.");
        while let Ok(Some(e)) = rd.next_entry().await {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with(&prefix) && !n.starts_with(&current) {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
    Ok(Board3d { glb, missing, recent: false })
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
        if let Some((k, v)) = crate::kicadprog::utf8_locale() {
            cmd.env(k, v);
        }
        // the users' own libraries: models written as ${ELAGER_LIB}/… resolve on the server
        if let Some(lib) = lib {
            cmd.env("ELAGER_LIB", lib);
        }
        // a KiCad unpacked outside the system folders: its own model folder
        for (k, v) in model_env(&p.prog, |k| std::env::var_os(k).is_some_and(|v| !v.is_empty())) {
            cmd.env(k, v);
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
    /// folders change, a complete export is not, two forced refreshes that
    /// came in before an export started share one export (the second waits
    /// past the other-board limit) but never take one that started before
    /// them, a refresh right after an export answers with it (`recent`), and
    /// the served file is replaced, never missing.
    #[tokio::test]
    async fn board3d_cache_and_refresh() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};
        use std::time::Duration;
        let d = tempfile::tempdir().unwrap();
        let cache = d.path().join("cache");
        let models = d.path().join("3dmodels");
        std::fs::create_dir_all(&models).unwrap();
        let pcb = d.path().join("Amp.kicad_pcb");
        std::fs::write(&pcb, "(kicad_pcb)").unwrap();
        let runs = Arc::new(AtomicUsize::new(0));
        let log = Arc::new(Mutex::new(String::from("Could not add 3D model for R1.\nFile not found: /x/R.step\n")));
        // `hold` (write-locked) keeps an export from finishing, `entered` counts the exports begun
        let hold = Arc::new(tokio::sync::RwLock::new(()));
        let entered = Arc::new(AtomicUsize::new(0));
        // the fake export takes longer than a request waits for another board
        let slow = Timing { other_board_wait: Duration::from_millis(100), cooldown: Duration::ZERO };
        let export = || {
            let (runs, log, hold, entered) = (runs.clone(), log.clone(), hold.clone(), entered.clone());
            move |tmp: PathBuf| {
                let (runs, log, hold, entered) = (runs.clone(), log.clone(), hold.clone(), entered.clone());
                async move {
                    entered.fetch_add(1, Ordering::SeqCst);
                    drop(hold.read().await);
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    runs.fetch_add(1, Ordering::SeqCst);
                    std::fs::write(&tmp, b"glTF").unwrap();
                    Ok(log.lock().unwrap().clone())
                }
            }
        };
        let get = |refresh: bool, timing: Timing| {
            let (cache, pcb, models) = (cache.clone(), pcb.clone(), models.clone());
            let ex = export();
            async move { board_glb_in(&cache, &pcb, refresh, vec![models], None, timing, ex).await.unwrap() }
        };
        let n = || runs.load(Ordering::SeqCst);

        let b = get(false, slow).await;
        assert_eq!((n(), b.missing.clone(), b.recent), (1, vec!["R1".to_string()], false));
        assert!(b.glb.is_file());
        get(false, slow).await;
        assert_eq!(n(), 1, "cached");
        // within the cool-down a refresh answers with the young export
        let b = get(true, Timing { cooldown: Duration::from_secs(60), ..slow }).await;
        assert_eq!((n(), b.recent), (1, true));
        // the served file stays readable while a refresh replaces it
        let reader = {
            let glb = b.glb.clone();
            tokio::spawn(async move {
                for _ in 0..40 {
                    assert!(glb.is_file(), "the served export vanished during the refresh");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
        };
        let b = get(true, slow).await;
        assert_eq!((n(), b.recent), (2, false), "refresh exports anew");
        reader.await.unwrap();
        // the model package arrives: a new model folder, the board is exported again
        log.lock().unwrap().clear();
        std::fs::create_dir(models.join("Resistor_SMD.3dshapes")).unwrap();
        let b = get(false, slow).await;
        assert_eq!((n(), b.missing.len()), (3, 0));
        // complete: further model folders do not matter
        std::fs::create_dir(models.join("Capacitor_SMD.3dshapes")).unwrap();
        get(false, slow).await;
        assert_eq!(n(), 3);
        // two forced refreshes at once, both in while an older export runs: they do
        // not take that one (it started before them), they share the next one; the
        // second waits longer than the other-board limit for it and takes it
        let gate = hold.clone().write_owned().await;
        let begun = entered.load(Ordering::SeqCst);
        let (_, (a, b, ())) = tokio::join!(get(true, slow), async {
            while entered.load(Ordering::SeqCst) == begun {
                tokio::task::yield_now().await;
            }
            tokio::join!(get(true, slow), get(true, slow), async move {
                // both requests have been polled (came in) before the gate opens
                tokio::task::yield_now().await;
                drop(gate);
            })
        });
        assert_eq!(n(), 5, "older export not taken, the two share one");
        assert_eq!(a.glb, b.glb);
        // a changed board is exported, older exports are removed
        std::fs::write(&pcb, "(kicad_pcb (version 2))").unwrap();
        let b = get(false, slow).await;
        assert_eq!(n(), 6);
        let glbs = std::fs::read_dir(&cache).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "glb")).count();
        assert_eq!(glbs, 1);
        assert!(b.glb.is_file());
    }

    /// The model fingerprint: hidden entries never count; in the users'
    /// library only its model folders.
    #[test]
    fn models_stamp_ignores_git_and_library_rest() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("3dmodels");
        let lib = d.path().join("library");
        for p in [root.join("A.3dshapes"), lib.join("sym"), lib.join("3d"), lib.join(".git")] {
            std::fs::create_dir_all(p).unwrap();
        }
        let stamp = || models_stamp(std::slice::from_ref(&root), Some(&lib));
        let s0 = stamp();
        // a library push of symbols, footprints or git internals: unchanged
        std::fs::create_dir(lib.join("sym").join("neu")).unwrap();
        std::fs::create_dir(lib.join("Eigen.pretty")).unwrap();
        std::fs::create_dir(lib.join(".git").join("objects")).unwrap();
        std::fs::create_dir(root.join(".cache")).unwrap();
        assert_eq!(stamp(), s0);
        // a new model in the library's model folder, a new model package folder: changed
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(lib.join("3d").join("X.step"), "").unwrap();
        let s1 = stamp();
        assert_ne!(s1, s0);
        std::fs::create_dir(root.join("B.3dshapes")).unwrap();
        assert_ne!(stamp(), s1);
    }

    /// A KiCad unpacked to /opt: its own model folder, as root and as
    /// `KICAD<n>_3DMODEL_DIR` for kicad-cli unless set already.
    #[test]
    fn bundled_model_folder() {
        let d = tempfile::tempdir().unwrap();
        let kicad = d.path().join("kicad-10.0.6");
        std::fs::create_dir_all(kicad.join("bin")).unwrap();
        let cli = kicad.join("bin").join("kicad-cli");
        assert_eq!(bundled_models(&cli), None, "no model folder");
        assert!(model_env(&cli, |_| false).is_empty());
        let models = kicad.join("share").join("kicad").join("3dmodels");
        std::fs::create_dir_all(&models).unwrap();
        assert_eq!(bundled_models(&cli), Some(models.clone()));
        assert_eq!(bundled_models(Path::new("kicad-cli")), None, "found on PATH: no folder known");
        let env = model_env(&cli, |k| k == "KICAD9_3DMODEL_DIR");
        let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"KICAD10_3DMODEL_DIR") && keys.contains(&"KICAD8_3DMODEL_DIR"), "{keys:?}");
        assert!(!keys.contains(&"KICAD9_3DMODEL_DIR"), "a set variable is kept");
        assert!(env.iter().all(|(_, v)| *v == models));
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
