// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::domain::{projects, DomainError};

#[test]
fn reads_plot_params() {
    let p = plot_params("(kicad_pcb (layers (0 \"F.Cu\" signal) (2 \"In2.Cu\" signal) (1 \"In1.Cu\" signal) (31 \"B.Cu\" signal)) (setup (pad 0)))");
    assert_eq!(p, PlotParams { stored: false, output_dir: String::new(), aux_origin: false, inner: vec!["In1.Cu".into(), "In2.Cu".into()] });
    let p = plot_params("(kicad_pcb (layers (0 \"F.Cu\" signal)) (setup (pcbplotparams (useauxorigin yes) (outputdirectory \"fab\\\\out/\"))))");
    assert!(p.stored && p.aux_origin && p.inner.is_empty());
    assert_eq!(p.output_dir, "fab\\out/");
    assert_eq!(clean_output_dir(&p.output_dir).as_deref(), Some("fab/out"));
    for bad in ["", "/abs", "../x", "a/../b", ".hidden", "${KIPRJMOD}/g", "C:/g", "x-backups"] {
        assert_eq!(clean_output_dir(bad), None, "{bad}");
    }
    assert_eq!(default_layers(&["In1.Cu".into()]), "F.Cu,In1.Cu,B.Cu,F.Paste,B.Paste,F.SilkS,B.SilkS,F.Mask,B.Mask,Edge.Cuts");
}

#[test]
fn picks_set_and_drill_options() {
    let files: Vec<String> = ["a.gbr", "fab/x-F_Cu.gbr", "fab/x-B_Cu.gbr", "alt/v1/y.gbr", "alt/v1/z.gbr"].map(String::from).to_vec();
    // several folders: the plot settings' output folder, else refused naming them
    assert_eq!(existing_set(&files, Some("alt/v1")).unwrap().unwrap().0, "alt/v1");
    assert_eq!(existing_set(&files, Some("")).unwrap().unwrap(), (String::new(), vec!["a.gbr".to_string()]));
    for pref in [None, Some("gerber")] {
        let e = existing_set(&files, pref).unwrap_err();
        assert!(is_conflict(&e, "mehreren Ordnern (./, alt/v1/, fab/)"), "{e:#}");
    }
    // one folder: that one, whatever the plot settings say
    let one = ["g/a.gbr".to_string(), "g/b.gm2".to_string()];
    assert_eq!(existing_set(&one, Some("fab")).unwrap().unwrap(), ("g".to_string(), one.to_vec()));
    assert_eq!(existing_set(&[], Some("fab")).unwrap(), None);
    let none = drill_opts(&[], None);
    assert_eq!(none, DrillOpts { separate: true, inch: false, map: None }, "defaults: PTH/NPTH apart, mm");
    let one = drill_opts(&["g/b.drl".into(), "g/b-drl_map.gbr".into()], Some("M48\n; FORMAT\nINCH,LZ\n"));
    assert_eq!(one, DrillOpts { separate: false, inch: true, map: Some("gerberx2") });
    assert!(drill_opts(&["g/b-PTH.drl".into(), "g/b-NPTH.drl".into()], None).separate);
}

#[cfg(unix)]
const FAKE_CLI: &str = r#"#!/bin/sh
# fake kicad-cli: pcb export gerbers|drill -o DIR ... BOARD
here=$(dirname "$0")
echo "$*" >> "$here/calls.log"
kind=$3
out=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-o" ]; then out="$a"; fi
  prev="$a"
  last="$a"
done
stem=$(basename "$last" .kicad_pcb)
sum=$(cksum < "$last" | cut -d' ' -f1)
case "$kind" in
  gerbers)
    for l in F_Cu B_Cu Edge_Cuts; do printf 'G04 %s %s*\nM02*\n' "$l" "$sum" > "$out/$stem-$l.gbr"; done
    printf 'G04 mech*\nM02*\n' > "$out/$stem.gm2"
    printf 'log\n' > "$out/$stem-report.txt" ;;
  drill)
    printf 'M48\nMETRIC\n%s\nM30\n' "$sum" > "$out/$stem-PTH.drl"
    printf 'M48\nMETRIC\n%s\nM30\n' "$sum" > "$out/$stem-NPTH.drl" ;;
esac
"#;

#[cfg(unix)]
fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=T", "-c", "user.email=t@x"]).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn is_conflict(e: &anyhow::Error, part: &str) -> bool {
    matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Conflict(m)) if m.contains(part))
}

/// Main line: the Gerber set is replaced in its folder and committed (stale
/// files removed, other files kept, the folder fast-forwarded); unchanged
/// output makes no commit; stored plot settings are used; a variant's branch
/// moves alone; a locked line, a frozen line and a folder without repository
/// are refused, a repository without board is 404; nothing stays in the
/// temporary folder.
#[cfg(unix)]
#[tokio::test]
async fn regenerates_and_commits_per_line() {
    use std::os::unix::fs::PermissionsExt;
    if !crate::githttp::testutil::git_available() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let docs = d.path().join("docs");
    let root = docs.join("projekte");
    let folder = root.join("Amp");
    std::fs::create_dir_all(folder.join("gerber")).unwrap();
    std::fs::write(folder.join("Amp.kicad_pro"), "{}").unwrap();
    std::fs::write(folder.join("Amp.kicad_pcb"), "(kicad_pcb (layers (0 \"F.Cu\" signal) (1 \"In1.Cu\" signal) (31 \"B.Cu\" signal)) (setup (pad 0)))\n").unwrap();
    std::fs::write(folder.join("gerber/Amp-F_Cu.gbr"), "alt").unwrap();
    std::fs::write(folder.join("gerber/Amp-Alt.gbr"), "veraltet").unwrap();
    std::fs::write(folder.join("gerber/Amp-Alt.gp1"), "veraltet").unwrap();
    std::fs::write(folder.join("gerber/liesmich.txt"), "bleibt").unwrap();
    let folder = std::fs::canonicalize(&folder).unwrap();
    crate::gitrepo::init(&folder, "Test", "host", "Start").await.unwrap();
    let fa = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&std::fs::canonicalize(&root).unwrap());
    let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Amp", "handbuch" => folder.to_string_lossy().into_owned()}).await.unwrap();
    let nv = variants::NewVariant { name: "RPI".into(), base: None, display_name: None };
    variants::create(&db, &Actor::new("t"), id, &folder, &nv).await.unwrap();
    let start = git(&folder, &["rev-parse", "main"]);

    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let cli = bin.join("kicad-cli");
    std::fs::write(&cli, FAKE_CLI).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let work = d.path().join("work");
    let ex = Exporter { progs: vec![Program { prog: cli.clone(), pre: vec![] }], work: work.clone() };
    let mut anna = Actor::new("Anna");
    anna.computer = "pc".into();
    let calls = || std::fs::read_to_string(bin.join("calls.log")).unwrap_or_default();

    // main line: no plot settings → defaults with the inner layer; the set in gerber/ is replaced
    let r = regenerate(&db, &fa, &anna, id, &folder, None, &ex).await.unwrap();
    assert!(r.changed && !r.shared, "{r:?}");
    assert_eq!((r.line.as_str(), r.branch.as_str(), r.dir.as_str(), r.settings, r.board.as_str()), ("main", "main", "gerber", "standard", "Amp.kicad_pcb"));
    assert_eq!(r.source_commit, start);
    // every file kicad-cli wrote (Protel .gm2, a report too); stale ones of any Gerber kind removed
    assert_eq!(r.written, ["gerber/Amp-B_Cu.gbr", "gerber/Amp-Edge_Cuts.gbr", "gerber/Amp-F_Cu.gbr", "gerber/Amp-NPTH.drl", "gerber/Amp-PTH.drl", "gerber/Amp-report.txt", "gerber/Amp.gm2"]);
    assert_eq!(r.removed, ["gerber/Amp-Alt.gbr", "gerber/Amp-Alt.gp1"]);
    let head = git(&folder, &["rev-parse", "main"]);
    assert_eq!(r.commit.as_deref(), Some(head.as_str()));
    assert_eq!(git(&folder, &["log", "-1", "--format=%s|%an|%P", "main"]), format!("Gerber neu erzeugt aus {}|Anna|{start}", &start[..7]));
    assert!(calls().contains("--layers F.Cu,In1.Cu,B.Cu,F.Paste"), "{}", calls());
    assert!(calls().contains("--excellon-separate-th") && calls().contains("--drill-origin absolute"), "{}", calls());
    // the folder (main line's working tree) is at the new commit, clean
    assert!(folder.join("gerber/Amp-PTH.drl").is_file() && folder.join("gerber/Amp.gm2").is_file());
    assert!(!folder.join("gerber/Amp-Alt.gbr").exists() && !folder.join("gerber/Amp-Alt.gp1").exists());
    assert!(std::fs::read_to_string(folder.join("gerber/Amp-F_Cu.gbr")).unwrap().starts_with("G04 F_Cu"));
    assert_eq!(std::fs::read_to_string(folder.join("gerber/liesmich.txt")).unwrap(), "bleibt");
    assert_eq!(git(&folder, &["status", "--porcelain"]), "");
    // the variant's branch did not move
    assert_eq!(git(&folder, &["rev-parse", "variante/RPI"]), start);

    // the same board again: byte-identical, no commit
    let r = regenerate(&db, &fa, &anna, id, &folder, Some("main"), &ex).await.unwrap();
    assert!(!r.changed && r.commit.is_none(), "{r:?}");
    assert!(r.message.contains("unverändert"), "{}", r.message);
    assert_eq!(git(&folder, &["rev-parse", "main"]), head);

    // stored plot settings: --board-plot-params; the existing folder still wins over theirs
    std::fs::write(folder.join("Amp.kicad_pcb"), "(kicad_pcb (layers (0 \"F.Cu\" signal)) (setup (pcbplotparams (useauxorigin yes) (outputdirectory \"fab/\"))))\n").unwrap();
    git(&folder, &["commit", "-q", "-am", "Platine"]);
    let r = regenerate(&db, &fa, &anna, id, &folder, None, &ex).await.unwrap();
    assert!(r.changed && r.settings == "board" && r.dir == "gerber", "{r:?}");
    assert!(calls().contains("--board-plot-params") && calls().contains("--drill-origin plot"), "{}", calls());

    // the variant: only its branch moves (compare-and-swap), the folder stays on main
    let main_before = git(&folder, &["rev-parse", "main"]);
    let r = regenerate(&db, &fa, &anna, id, &folder, Some("rpi"), &ex).await.unwrap();
    assert!(r.changed, "{r:?}");
    assert_eq!((r.line.as_str(), r.branch.as_str(), r.source_commit.as_str()), ("RPI", "variante/RPI", start.as_str()));
    assert_eq!(r.removed, ["gerber/Amp-Alt.gbr", "gerber/Amp-Alt.gp1"]);
    assert_eq!(git(&folder, &["rev-parse", "variante/RPI"]), r.commit.clone().unwrap());
    assert_eq!(git(&folder, &["rev-parse", "main"]), main_before);
    assert_eq!(git(&folder, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(git(&folder, &["show", "variante/RPI:gerber/liesmich.txt"]), "bleibt");

    // the main line locked (KiCad open): 409, nothing changes; the variant has its own lock
    folderlocks::acquire(&db, &fa, &folder, "Ben", None).await.unwrap();
    std::fs::write(folder.join("Amp.kicad_pcb"), "(kicad_pcb (layers (0 \"F.Cu\" signal)) (setup))\n").unwrap();
    git(&folder, &["commit", "-q", "-am", "Platine 2"]);
    let locked = git(&folder, &["rev-parse", "main"]);
    let e = regenerate(&db, &fa, &anna, id, &folder, None, &ex).await.unwrap_err();
    assert!(is_conflict(&e, "gesperrt von Ben"), "{e:#}");
    assert_eq!(git(&folder, &["rev-parse", "main"]), locked);
    let r = regenerate(&db, &fa, &anna, id, &folder, Some("RPI"), &ex).await.unwrap();
    assert!(!r.changed, "{r:?}");

    // a frozen main line: 409
    folderlocks::release(&db, &fa, &folder, &folderlocks::Releaser::Admin("t".into()), false).await.unwrap();
    db.execute_raw(&format!("INSERT INTO projektversion (Projekt_ID, Version, Revision, Bezeichnung) VALUES ({id}, '1.0', 'A', 'Rev A')")).await.unwrap();
    let v = db.scalar("SELECT MAX(ID) FROM projektversion", &[]).await.unwrap().as_i64().unwrap();
    db.execute_raw(&format!("UPDATE projekt SET ProjektVersion_ID = {v} WHERE ID = {id}")).await.unwrap();
    let e = regenerate(&db, &fa, &anna, id, &folder, None, &ex).await.unwrap_err();
    assert!(is_conflict(&e, "eingefroren"), "{e:#}");

    // no repository: 409; a repository without board: 404
    let plain = root.join("Ohne");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::write(plain.join("Ohne.kicad_pro"), "{}").unwrap();
    let plain = std::fs::canonicalize(&plain).unwrap();
    let id2 = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Ohne", "handbuch" => plain.to_string_lossy().into_owned()}).await.unwrap();
    let e = regenerate(&db, &fa, &anna, id2, &plain, None, &ex).await.unwrap_err();
    assert!(is_conflict(&e, "kein Git-Repository"), "{e:#}");
    crate::gitrepo::init(&plain, "Test", "host", "Start").await.unwrap();
    let e = regenerate(&db, &fa, &anna, id2, &plain, None, &ex).await.unwrap_err();
    assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::NotFound(m)) if m.contains(".kicad_pcb")), "{e:#}");

    // the temporary folders are gone
    assert_eq!(std::fs::read_dir(&work).map(|r| r.count()).unwrap_or(0), 0);
}

/// Two requests for the same line at once: one export, the second takes its
/// result (shared); one commit only.
#[cfg(unix)]
#[tokio::test]
async fn two_requests_share_one_export() {
    use std::os::unix::fs::PermissionsExt;
    if !crate::githttp::testutil::git_available() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let folder = d.path().join("docs/projekte/Duo");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("Duo.kicad_pcb"), "(kicad_pcb (layers (0 \"F.Cu\" signal)) (setup))\n").unwrap();
    let folder = std::fs::canonicalize(&folder).unwrap();
    crate::gitrepo::init(&folder, "Test", "host", "Start").await.unwrap();
    let fa = crate::files::FileAccess::new(&[d.path().join("docs")], &[]).unwrap();
    let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Duo", "handbuch" => folder.to_string_lossy().into_owned()}).await.unwrap();
    let start = git(&folder, &["rev-parse", "main"]);
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let cli = bin.join("kicad-cli");
    // a slow kicad-cli: the second request comes in while the first exports
    std::fs::write(&cli, FAKE_CLI.replacen("kind=$3", "kind=$3\nsleep 0.3", 1)).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ex = Exporter { progs: vec![Program { prog: cli, pre: vec![] }], work: d.path().join("work") };
    let a = Actor::new("Anna");
    let (r1, r2) = tokio::join!(regenerate(&db, &fa, &a, id, &folder, None, &ex), regenerate(&db, &fa, &a, id, &folder, None, &ex));
    let (r1, r2) = (r1.unwrap(), r2.unwrap());
    assert_eq!(r1.commit, r2.commit);
    assert!(r1.shared != r2.shared, "{r1:?} {r2:?}");
    assert_eq!((r1.dir.as_str(), r1.settings), ("gerber", "standard"), "no set, no plot settings: gerber/");
    let gerbers = std::fs::read_to_string(bin.join("calls.log")).unwrap().lines().filter(|l| l.contains(" gerbers ")).count();
    assert_eq!(gerbers, 1, "one export");
    assert_eq!(git(&folder, &["rev-list", "--count", &format!("{start}..main")]), "1");
}

/// The main line is `main` and must be checked out in the folder (never a
/// variant); a variant's branch must not be; uncommitted board changes, a
/// folder that cannot be scanned for lock files and a read-only database
/// are refused for the main line; nothing moves.
#[cfg(unix)]
#[tokio::test]
async fn refuses_wrong_checkout_dirty_board_and_readonly() {
    use std::os::unix::fs::PermissionsExt;
    if !crate::githttp::testutil::git_available() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let docs = d.path().join("docs");
    let root = docs.join("projekte");
    let folder = root.join("Mix");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("Mix.kicad_pcb"), "(kicad_pcb (layers (0 \"F.Cu\" signal)) (setup))\n").unwrap();
    let folder = std::fs::canonicalize(&folder).unwrap();
    crate::gitrepo::init(&folder, "Test", "host", "Start").await.unwrap();
    let fa = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&std::fs::canonicalize(&root).unwrap());
    let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Mix", "handbuch" => folder.to_string_lossy().into_owned()}).await.unwrap();
    let nv = variants::NewVariant { name: "X".into(), base: None, display_name: None };
    variants::create(&db, &Actor::new("t"), id, &folder, &nv).await.unwrap();
    let start = git(&folder, &["rev-parse", "main"]);
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let cli = bin.join("kicad-cli");
    std::fs::write(&cli, FAKE_CLI).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ex = Exporter { progs: vec![Program { prog: cli, pre: vec![] }], work: d.path().join("work") };
    let a = Actor::new("Anna");
    let heads = || (git(&folder, &["rev-parse", "main"]), git(&folder, &["rev-parse", "variante/X"]));

    // the variant checked out in the folder: main refused (never the variant's branch), the variant too
    git(&folder, &["checkout", "-q", "variante/X"]);
    let e = regenerate(&db, &fa, &a, id, &folder, None, &ex).await.unwrap_err();
    assert!(is_conflict(&e, "ist variante/X ausgecheckt, nicht main"), "{e:#}");
    let e = regenerate(&db, &fa, &a, id, &folder, Some("X"), &ex).await.unwrap_err();
    assert!(is_conflict(&e, "Zweig variante/X ausgecheckt"), "{e:#}");
    assert_eq!(heads(), (start.clone(), start.clone()));
    // a gerber set made by the main line's export never lands on the variant
    assert!(git(&folder, &["ls-tree", "-r", "--name-only", "variante/X"]).lines().all(|f| !f.starts_with("gerber/")));

    // main checked out, the board changed but not committed: main refused, the variant goes
    git(&folder, &["checkout", "-q", "main"]);
    std::fs::write(folder.join("Mix.kicad_pcb"), "(kicad_pcb (layers (0 \"F.Cu\" signal)) (setup) (gr_line))\n").unwrap();
    let e = regenerate(&db, &fa, &a, id, &folder, None, &ex).await.unwrap_err();
    assert!(is_conflict(&e, "Nicht eingecheckte Änderungen an der Platine"), "{e:#}");
    assert_eq!(git(&folder, &["rev-parse", "main"]), start);
    let r = regenerate(&db, &fa, &a, id, &folder, Some("X"), &ex).await.unwrap();
    assert!(r.changed && r.branch == "variante/X", "{r:?}");
    git(&folder, &["checkout", "-q", "--", "Mix.kicad_pcb"]);
    // an untracked top-level KiCad file counts too; a KiCad lock file is the lock check's
    std::fs::write(folder.join("Neu.kicad_sch"), "(kicad_sch)").unwrap();
    let e = regenerate(&db, &fa, &a, id, &folder, None, &ex).await.unwrap_err();
    assert!(is_conflict(&e, "Nicht eingecheckte Änderungen"), "{e:#}");
    std::fs::remove_file(folder.join("Neu.kicad_sch")).unwrap();

    // a subfolder that cannot be read: the lock files cannot be checked
    let closed = folder.join("zu");
    std::fs::create_dir(&closed).unwrap();
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(&closed).is_ok(); // root reads it anyway
    let res = regenerate(&db, &fa, &a, id, &folder, None, &ex).await;
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !readable {
        let e = res.unwrap_err();
        assert!(is_conflict(&e, "Sperrdateien nicht prüfbar"), "{e:#}");
        assert_eq!(git(&folder, &["rev-parse", "main"]), start);
    }
    std::fs::remove_dir(&closed).unwrap();

    // a read-only database: refused before anything
    let mut ro = db.clone();
    ro.readonly = true;
    let e = regenerate(&ro, &fa, &a, id, &folder, None, &ex).await.unwrap_err();
    assert!(is_conflict(&e, "schreibgeschützt"), "{e:#}");

    // all fine: main is regenerated and fast-forwarded
    let r = regenerate(&db, &fa, &a, id, &folder, None, &ex).await.unwrap();
    assert!(r.changed && r.branch == "main", "{r:?}");
    assert_eq!(git(&folder, &["rev-parse", "main"]), r.commit.unwrap());
}

/// Leftover temporary folders: only old entries of the folder go.
#[test]
fn removes_old_leftovers_only() {
    let d = tempfile::tempdir().unwrap();
    let base = d.path().join("gerber-regen");
    std::fs::create_dir_all(base.join("1-2-3/out")).unwrap();
    std::fs::write(base.join("1-2-3/out/a.gbr"), "x").unwrap();
    std::fs::write(d.path().join("daneben"), "x").unwrap();
    assert_eq!(remove_old_in(&base, Duration::from_secs(3600)), 0, "fresh: kept");
    assert!(base.join("1-2-3").is_dir());
    assert_eq!(remove_old_in(&base, Duration::ZERO), 1);
    assert!(!base.join("1-2-3").exists() && base.is_dir() && d.path().join("daneben").is_file());
    assert_eq!(remove_old_in(&d.path().join("fehlt"), Duration::ZERO), 0);
}
