// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::domain::projects::{self, BomImport};
use crate::domain::{lineview, DomainError};
use std::path::Path;

fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=T", "-c", "user.email=t@x"]).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn conflict_with(e: &anyhow::Error, part: &str) -> bool {
    matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Conflict(m)) if m.contains(part))
}

async fn ins(db: &Db, t: &str, d: crate::db::crud::Data) -> i64 {
    let mut tx = db.begin("t").await.unwrap();
    let id = crud::insert(&mut tx, t, &d).await.unwrap();
    tx.commit().await.unwrap();
    id
}

async fn count(db: &Db, sql: &str, id: i64) -> i64 {
    db.scalar(sql, &[Value::Int(id)]).await.unwrap().as_i64().unwrap()
}

/// A project folder with its repository and the variant RPI, whose branch got
/// one commit of its own (pushed from a scratch clone, as elager-cli does).
async fn setup(d: &Path) -> (Db, i64, std::path::PathBuf) {
    std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    let db = crate::db::test_db(d).await;
    let folder = d.join("projekte/Amp");
    std::fs::create_dir_all(folder.join("gerber")).unwrap();
    std::fs::write(folder.join("liesmich.txt"), "Hauptlinie").unwrap();
    std::fs::write(folder.join("gerber/Amp-F_Cu.gbr"), "main").unwrap();
    let folder = std::fs::canonicalize(&folder).unwrap();
    crate::gitrepo::init(&folder, "Test", "host", "Start").await.unwrap();
    let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Amp", "handbuch" => folder.to_string_lossy().into_owned()}).await.unwrap();
    let nv = variants::NewVariant { name: "RPI".into(), base: None, display_name: None };
    variants::create(&db, &Actor::new("t"), id, &folder, &nv).await.unwrap();
    commit_on_variant(d, &folder, "RPI-Stand 1");
    (db, id, folder)
}

fn commit_on_variant(d: &Path, folder: &Path, text: &str) {
    let w = d.join(format!("klon-{}", text.len()));
    let _ = std::fs::remove_dir_all(&w);
    git(d, &["clone", "-q", &folder.to_string_lossy(), &w.to_string_lossy()]);
    git(&w, &["checkout", "-q", "variante/RPI"]);
    std::fs::write(w.join("liesmich.txt"), text).unwrap();
    git(&w, &["commit", "-qam", text]);
    git(&w, &["push", "-q", "origin", "variante/RPI"]);
    std::fs::remove_dir_all(&w).unwrap();
}

/// The working state of a variant comes from its branch head, read-only,
/// one copy per commit; the project folder stays on the main line.
#[tokio::test]
async fn variant_head_as_read_only_copy() {
    if !crate::githttp::testutil::git_available() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (db, id, folder) = setup(d.path()).await;
    let cache = d.path().join("cache");
    let s1 = lineview::snapshot(&db, id, &folder, &cache, "rpi").await.unwrap();
    assert_eq!((s1.line.as_str(), s1.branch.as_str()), ("RPI", "variante/RPI"));
    assert_eq!(s1.commit, git(&folder, &["rev-parse", "variante/RPI"]));
    let p1 = Path::new(&s1.path);
    assert_eq!(std::fs::read_to_string(p1.join("liesmich.txt")).unwrap(), "RPI-Stand 1");
    assert_eq!(std::fs::read_to_string(p1.join("gerber/Amp-F_Cu.gbr")).unwrap(), "main");
    assert!(std::fs::metadata(p1.join("liesmich.txt")).unwrap().permissions().readonly());
    assert!(!p1.join(".git").exists());
    // the folder is untouched: still the main line
    assert_eq!(std::fs::read_to_string(folder.join("liesmich.txt")).unwrap(), "Hauptlinie");
    assert_eq!(git(&folder, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(lineview::commit_of_copy(&p1.join("liesmich.txt"), id, "RPI").as_deref(), Some(&s1.commit[..16]));
    // the same head: the same copy
    assert_eq!(lineview::snapshot(&db, id, &folder, &cache, "RPI").await.unwrap().path, s1.path);
    // the head moved: a new copy, the older one stays for a while (a view may read it)
    commit_on_variant(d.path(), &folder, "RPI-Stand 2!");
    let s2 = lineview::snapshot(&db, id, &folder, &cache, "RPI").await.unwrap();
    assert_ne!(s2.path, s1.path);
    assert_eq!(std::fs::read_to_string(Path::new(&s2.path).join("liesmich.txt")).unwrap(), "RPI-Stand 2!");
    assert!(p1.is_dir());
    // main line and unknown variants have no copy
    assert!(lineview::snapshot(&db, id, &folder, &cache, "main").await.is_err());
    assert!(lineview::snapshot(&db, id, &folder, &cache, "BPI").await.is_err());
    assert!(lineview::root_schematic(Path::new(&s2.path)).is_none());
    assert_eq!(lineview::remove_unused(&cache, std::time::Duration::ZERO), 2);
}

/// A variant has its own BOM: import, availability, summary, linking and
/// deleting positions; the main line's positions stay apart; a frozen
/// variant's BOM is not changed; deleting the variant removes it.
#[tokio::test]
async fn bill_of_materials_per_variant() {
    if !crate::githttp::testutil::git_available() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (db, id, folder) = setup(d.path()).await;
    let a = Actor::new("Anna");
    let csv = "Reference,Value,Footprint\nR1 R2,10k,Resistor_SMD:R_0805\nC1,100n,C_0805\n";
    let imp = |line: Option<&str>, replace: bool, dry: bool| BomImport { csv: csv.into(), replace, dry_run: dry, line: line.map(String::from), ..Default::default() };

    // a preview writes nothing
    let r = projects::import_bom(&db, &a, id, &imp(Some("RPI"), true, true)).await.unwrap();
    assert_eq!((r.lines.len(), r.imported), (3, 0));
    assert!(positions(&db, id, "RPI").await.unwrap().is_empty());
    let r = projects::import_bom(&db, &a, id, &imp(Some("rpi"), true, false)).await.unwrap();
    assert_eq!(r.imported, 3);
    let pos = positions(&db, id, "RPI").await.unwrap();
    let syms: Vec<String> = pos.iter().map(|p| format!("{}={}", p.text("symbol").unwrap_or_default(), p.text("wert").unwrap_or_default())).collect();
    assert_eq!(syms, ["C1=100n", "R1=10k", "R2=10k"]);
    assert_eq!(pos[0].int("kennz"), Some(1));
    // the main line's BOM is EleLa's and stays empty
    assert_eq!(count(&db, "SELECT COUNT(*) AS n FROM projektpos WHERE Projekt_ID = ?", id).await, 0);
    let main = projects::availability_in(&db, id, &Source::Main, 1.0).await.unwrap();
    assert!(main.lines.is_empty() && main.unlinked.is_empty());
    // adding without replace continues the numbering
    projects::import_bom(&db, &a, id, &imp(Some("RPI"), false, false)).await.unwrap();
    let pos = positions(&db, id, "RPI").await.unwrap();
    assert_eq!(pos.len(), 6);
    assert_eq!(pos.last().unwrap().int("kennz"), Some(6));
    projects::import_bom(&db, &a, id, &imp(Some("RPI"), true, false)).await.unwrap();
    let pos = positions(&db, id, "RPI").await.unwrap();
    assert_eq!(pos.len(), 3);

    // link R1 and R2: the availability check of the variant needs 2 per board
    // (the part comes after the import: nothing matched it there)
    let part = ins(&db, "bauteil", crate::data! {"tree_typ_id" => 0, "bezeichnung" => "R 10 KOhm"}).await;
    let v0805 = ins(&db, "bauteilvariante", crate::data! {"bauteil_id" => part, "bezeichnung" => "0805"}).await;
    let rs: Vec<i64> = pos.iter().filter(|p| p.text("wert").as_deref() == Some("10k")).filter_map(|p| p.int("id")).collect();
    assert_eq!(assign(&db, &a, id, "RPI", &rs, Some(v0805)).await.unwrap(), 2);
    assert_eq!(assign(&db, &a, id, "RPI", &rs, Some(v0805)).await.unwrap(), 0);
    let src = source(&db, id, Some("RPI")).await.unwrap();
    let av = projects::availability_in(&db, id, &src, 3.0).await.unwrap();
    assert_eq!(av.lines.len(), 1);
    assert_eq!((av.lines[0].variante_id, av.lines[0].need, av.lines[0].missing), (Some(v0805), 6.0, 6.0));
    assert_eq!(av.unlinked.len(), 1);
    assert!(!av.complete);
    let sum = projects::summary_in(&db, id, &src, 1.0).await.unwrap();
    assert_eq!(sum.lines.len(), 2);
    assert_eq!(sum.lines.iter().find(|l| l.variante_id == Some(v0805)).unwrap().werte, ["10k"]);
    // production refuses without stock (nothing booked)
    assert!(projects::produce_in(&db, &a, id, &src, 1.0, false).await.is_err());

    // positions of other lines or projects are refused
    assert!(source(&db, id, Some("BPI")).await.is_err());
    // a line given empty is refused, never taken for the main line
    assert!(matches!(source(&db, id, Some(" ")).await.unwrap_err().downcast_ref::<DomainError>(), Some(DomainError::Invalid(_))));
    assert_eq!(source(&db, id, None).await.unwrap(), Source::Main);
    assert_eq!(source(&db, id, Some("MAIN")).await.unwrap(), Source::Main);
    let e = projects::import_bom(&db, &a, id, &BomImport { csv: csv.into(), line: Some(String::new()), ..Default::default() }).await.unwrap_err();
    assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Invalid(_))), "{e:#}");
    let nv = variants::NewVariant { name: "BPI".into(), base: None, display_name: None };
    variants::create(&db, &a, id, &folder, &nv).await.unwrap();
    projects::import_bom(&db, &a, id, &imp(Some("BPI"), true, false)).await.unwrap();
    let other = positions(&db, id, "BPI").await.unwrap()[0].int("id").unwrap();
    let e = assign(&db, &a, id, "RPI", &[rs[0], other], None).await.unwrap_err();
    assert!(e.to_string().contains("gehört nicht zur Variante RPI"), "{e}");
    assert_eq!(positions(&db, id, "RPI").await.unwrap().iter().filter(|p| p.int("bauteilvariante_id") == Some(v0805)).count(), 2, "all or nothing");
    let main_pos = ins(&db, "projektpos", crate::data! {"projekt_id" => id, "symbol" => "X1"}).await;
    assert!(assign(&db, &a, id, "RPI", &[main_pos + 1000], None).await.is_err());
    // deleting one position
    let c1 = pos.iter().find(|p| p.text("symbol").as_deref() == Some("C1")).and_then(|p| p.int("id")).unwrap();
    delete_position(&db, &a, id, "RPI", c1).await.unwrap();
    assert_eq!(positions(&db, id, "RPI").await.unwrap().len(), 2);
    assert!(delete_position(&db, &a, id, "RPI", c1).await.is_err());

    // a frozen variant keeps its BOM
    let l = variants::find(&db, id, Some("RPI")).await.unwrap();
    let mut tx = db.begin("t").await.unwrap();
    variants::set_frozen(&mut tx, l.id.unwrap(), Some(4711)).await.unwrap();
    tx.commit().await.unwrap();
    let e = projects::import_bom(&db, &a, id, &imp(Some("RPI"), true, false)).await.unwrap_err();
    assert!(conflict_with(&e, "eingefroren"), "{e:#}");
    assert!(assign(&db, &a, id, "RPI", &rs, None).await.is_err());
    // reading and checking stay possible
    assert_eq!(positions(&db, id, "RPI").await.unwrap().len(), 2);
    let src = source(&db, id, Some("RPI")).await.unwrap();
    assert!(projects::availability_in(&db, id, &src, 1.0).await.is_ok());
    let mut tx = db.begin("t").await.unwrap();
    variants::set_frozen(&mut tx, l.id.unwrap(), None).await.unwrap();
    tx.commit().await.unwrap();

    // deleting the variant takes its BOM along
    let fa = crate::files::FileAccess::default();
    variants::delete(&db, &fa, &a, id, Some(&folder), "RPI").await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) AS n FROM elager_linienpos WHERE Projekt_ID = ?", id).await, 3, "BPI keeps its own");
}
