// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::domain::Actor;

#[test]
fn selection_takes_only_fabrication_files() {
    for f in [
        "PiZero-UDA1334-PAM8403-F_Cu.gbr",
        "PiZero-UDA1334-PAM8403-PTH.drl",
        "PiZero-UDA1334-PAM8403-NPTH.drl",
        "PiZero-UDA1334-PAM8403-job.gbrjob",
        "PiZero-Edge_Cuts.GM1",
        "gerber/Board-B_Mask.gbs",
        "fab/out/Board.GTL",
    ] {
        assert!(is_gerber(f), "{f}");
    }
    for f in [
        "PiZero-UDA1334-PAM8403.kicad_pcb",
        "PiZero-UDA1334-PAM8403.kicad_sch",
        "PiZero-UDA1334-PAM8403.kicad_pro",
        "bom.csv",
        "gerber/readme.txt",
        "gerber/Board.zip",
        "Board-drl_map.pdf",
        // backups, dot paths, lock and backup files stay out
        "PiZero-backups/Board-F_Cu.gbr",
        ".history/Board-F_Cu.gbr",
        "gerber/.old/Board-F_Cu.gbr",
        "~Board-F_Cu.gbr",
        "Board-F_Cu.gbr~",
    ] {
        assert!(!is_gerber(f), "{f}");
    }
}

#[test]
fn file_name_rule() {
    assert_eq!(zip_name("PiZero-UDA1334-PAM8403", Some("v1.0-B"), "main", Some("abcdef1234")), "PiZero-UDA1334-PAM8403-v1.0-B-gerber.zip");
    assert_eq!(zip_name("PiZero-UDA1334-PAM8403", Some("v1.0-RPI-A"), "RPI", None), "PiZero-UDA1334-PAM8403-v1.0-RPI-A-gerber.zip");
    assert_eq!(zip_name("PiZero-UDA1334-PAM8403", None, "main", Some("abcdef1234")), "PiZero-UDA1334-PAM8403-main-abcdef1-gerber.zip");
    assert_eq!(zip_name("PiZero", None, "RPI", Some("0123456789")), "PiZero-RPI-0123456-gerber.zip");
    assert_eq!(zip_name("Netzteil", None, "main", None), "Netzteil-gerber.zip");
    // characters a file system refuses and whitespace become '_'
    assert_eq!(zip_name(" Netzteil 5V / 2A ", Some("v1-A"), "main", None), "Netzteil_5V_2A-v1-A-gerber.zip");
    assert_eq!(zip_name("..", None, "main", None), "projekt-gerber.zip");
    assert_eq!(state_of("PiZero-UDA1334-PAM8403", "PiZero-UDA1334-PAM8403-v1.0-B-gerber.zip").as_deref(), Some("v1.0-B"));
    assert_eq!(state_of("Netzteil 5V", "Netzteil_5V-main-abcdef1-gerber.zip").as_deref(), Some("main-abcdef1"));
    assert_eq!(state_of("Anderes", "PiZero-v1.0-B-gerber.zip"), None);
    // fabs get ASCII names; order notes from before keep their state
    assert_eq!(zip_name("Fräslift", Some("v1.0-A"), "main", None), "Fraeslift-v1.0-A-gerber.zip");
    assert_eq!(zip_name("Größe µC", None, "main", None), "Groesse_C-gerber.zip");
    assert_eq!(state_of("Fräslift", "Fraeslift-v1.0-A-gerber.zip").as_deref(), Some("v1.0-A"));
    assert_eq!(state_of("Fräslift", "Fräslift-v1.0-A-gerber.zip").as_deref(), Some("v1.0-A"));
}

#[test]
fn order_note_line() {
    let z = "P-v1.0-A-gerber.zip";
    assert_eq!(note_of(&format!("bitte schnell\nGerber: {z}")).as_deref(), Some(z));
    assert_eq!(note_of(&format!("bitte schnell\r\nGerber: {z}\r\n")).as_deref(), Some(z));
    assert_eq!(note_of("bitte schnell"), None);
    // a user's own line starting with "Gerber:" is no reference
    let user = "eilig\r\nGerber: 1,6 mm, HASL";
    assert_eq!(note_of(user), None);
    assert_eq!(note_of("Gerber: alt.zip"), None);
    assert_eq!(note_of("Gerber: -gerber.zip"), None);
    // ... and stays untouched: removing changes nothing, a reference is appended after it
    assert_eq!(with_note(Some(user), None).as_deref(), Some(user));
    assert_eq!(with_note(Some(user), Some(z)), Some(format!("{user}\r\nGerber: {z}")));
    assert_eq!(with_note(None, Some(z)), Some(format!("Gerber: {z}")));
    // only the reference line is replaced; line endings and what follows stay
    assert_eq!(
        with_note(Some("bitte schnell\r\nGerber: P-v1.0-A-gerber.zip\r\nLieferung an Tor 2\r\n"), Some("P-v1.0-B-gerber.zip")).as_deref(),
        Some("bitte schnell\r\nGerber: P-v1.0-B-gerber.zip\r\nLieferung an Tor 2\r\n")
    );
    assert_eq!(
        with_note(Some("bitte schnell\nGerber: P-v1.0-A-gerber.zip\nTor 2"), None).as_deref(),
        Some("bitte schnell\nTor 2")
    );
    assert_eq!(with_note(Some(&format!("{user}\r\nGerber: {z}")), None).as_deref(), Some(user));
    assert_eq!(with_note(Some("bitte\n"), Some(z)), Some(format!("bitte\nGerber: {z}")));
    assert_eq!(with_note(Some(&format!("Gerber: {z}")), None), None);
}

fn zip_names(bytes: &[u8]) -> Vec<String> {
    let z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut v: Vec<String> = z.file_names().map(|n| n.unwrap().to_string()).filter(|n| !n.ends_with('/')).collect();
    v.sort();
    v
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

/// Fabs want the files at the top of the ZIP; folders only on a name clash.
#[test]
fn flat_names_drop_folders_unless_names_clash() {
    let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(super::flat_names(&p(&["gerber/Fräslift-F_Cu.gbr", "Fräslift-PTH.drl"])), ["Fraeslift-F_Cu.gbr", "Fraeslift-PTH.drl"]);
    assert_eq!(super::flat_names(&p(&["a/x.gbr", "b/x.gbr", "y.drl"])), ["a_x.gbr", "b_x.gbr", "y.drl"]);
    // names that only differ by an umlaut meet after spelling them out
    assert_eq!(super::flat_names(&p(&["Fräs.gbr", "Fraes.gbr", "Ü/µ€.gbr"])), ["Fraes.gbr", "Fraes-2.gbr", "_.gbr"]);
    // a joined name that is taken already gets a number; plain names win
    assert_eq!(super::flat_names(&p(&["a/x.gbr", "a_x.gbr", "b/x.gbr"])), ["a_x-2.gbr", "a_x.gbr", "b_x.gbr"]);
    assert_eq!(super::flat_names(&p(&["a_b/x.gbr", "a/b/x.gbr", "x.gbr"])), ["a_b_x.gbr", "a_b_x-2.gbr", "x.gbr"]);
    // case is ignored (Windows unpacks X.GBR over x.gbr)
    assert_eq!(super::flat_names(&p(&["a/X.GBR", "x.gbr"])), ["a_X.GBR", "x.gbr"]);
    let many = p(&["a/x.gbr", "a_x.gbr", "a_x-2.gbr", "A/x.gbr", "b/x", "b_x", "c/b/x"]);
    let flat = super::flat_names(&many);
    let mut lower: Vec<String> = flat.iter().map(|n| n.to_lowercase()).collect();
    lower.sort();
    lower.dedup();
    assert_eq!(lower.len(), many.len(), "{flat:?}");
    assert!(flat.iter().all(|n| !n.contains('/')), "{flat:?}");
}

fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    w.add_directory("gerber/", opts).unwrap();
    for (n, c) in files {
        w.start_file(*n, opts).unwrap();
        w.write_all(c.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// Folder entries go, names are flat ASCII; the job file follows
/// renamed Gerber files and stays byte for byte when nothing was renamed.
#[test]
fn flatten_renames_entries_and_job_paths() {
    let job = r#"{"Header":{"x":1},"FilesAttributes":[{"Path":"Fräslift-F_Cu.gbr","FileFunction":"Copper,L1,Top"},{"Path":"Fräslift-B_Cu.gbr"}]}"#;
    let files = [
        ("Fräslift-F_Cu.gbr", "alt"),
        ("gerber/Fräslift-F_Cu.gbr", "F"),
        ("gerber/Fräslift-B_Cu.gbr", "B"),
        ("gerber/Fräslift-job.gbrjob", job),
    ];
    let paths: Vec<String> = files.iter().map(|f| f.0.to_string()).collect();
    let z = super::flatten(&zip_of(&files), &paths).unwrap();
    assert_eq!(zip_names(&z), ["Fraeslift-B_Cu.gbr", "Fraeslift-F_Cu.gbr", "Fraeslift-job.gbrjob", "gerber_Fraeslift-F_Cu.gbr"]);
    assert_eq!(zip_text(&z, "gerber_Fraeslift-F_Cu.gbr"), "F");
    // central directory: every name is plain ASCII
    let mut seen = 0;
    for at in (0..z.len() - 46).filter(|&i| z[i..i + 4] == [0x50, 0x4b, 0x01, 0x02]) {
        let flags = u16::from_le_bytes([z[at + 8], z[at + 9]]);
        let len = u16::from_le_bytes([z[at + 28], z[at + 29]]) as usize;
        let name = &z[at + 46..at + 46 + len];
        assert!(name.is_ascii() && flags & 0x0800 == 0, "{}", String::from_utf8_lossy(name));
        seen += 1;
    }
    assert_eq!(seen, 4);
    let v: serde_json::Value = serde_json::from_str(&zip_text(&z, "Fraeslift-job.gbrjob")).unwrap();
    assert_eq!(v["FilesAttributes"][0]["Path"], "gerber_Fraeslift-F_Cu.gbr");
    assert_eq!(v["FilesAttributes"][0]["FileFunction"], "Copper,L1,Top");
    assert_eq!(v["FilesAttributes"][1]["Path"], "Fraeslift-B_Cu.gbr");
    // only the umlaut spelled out: the job file follows it
    let z = super::flatten(&zip_of(&files[1..]), &paths[1..]).unwrap();
    let v: serde_json::Value = serde_json::from_str(&zip_text(&z, "Fraeslift-job.gbrjob")).unwrap();
    assert_eq!(v["FilesAttributes"][0]["Path"], "Fraeslift-F_Cu.gbr");
    // nothing renamed: the job file goes in unchanged
    let ascii_job = job.replace("Fräslift", "Lift");
    let plain = [("gerber/Lift-F_Cu.gbr", "F"), ("gerber/Lift-job.gbrjob", ascii_job.as_str())];
    let plain_paths: Vec<String> = plain.iter().map(|f| f.0.to_string()).collect();
    let z = super::flatten(&zip_of(&plain), &plain_paths).unwrap();
    assert_eq!(zip_text(&z, "Lift-job.gbrjob"), ascii_job);
    // an entry the plan does not name is refused
    assert!(super::flatten(&zip_of(&files), &paths[1..]).is_err());
}

fn zip_text(bytes: &[u8], name: &str) -> String {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

/// The released tag is packed (not the working tree, not a newer commit);
/// without a release the head of the line; only Gerber files go in.
#[tokio::test]
async fn packs_the_released_tag_from_git() {
    if !crate::githttp::testutil::git_available() {
        eprintln!("git fehlt – Test übersprungen");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("PiZero");
    std::fs::create_dir_all(folder.join("gerber")).unwrap();
    std::fs::create_dir_all(folder.join("PiZero-backups")).unwrap();
    for (n, c) in [
        ("PiZero.kicad_pcb", "(kicad_pcb)"),
        ("PiZero.kicad_sch", "(kicad_sch)"),
        ("PiZero-F_Cu.gbr", "rev A"),
        ("PiZero-PTH.drl", "M48"),
        ("PiZero-job.gbrjob", "{}"),
        ("gerber/PiZero-B_Cu.gbr", "B"),
        ("gerber/notes.txt", "x"),
        ("PiZero-backups/PiZero-F_Cu.gbr", "alt"),
    ] {
        std::fs::write(folder.join(n), c).unwrap();
    }
    let folder = std::fs::canonicalize(&folder).unwrap();
    std::fs::create_dir_all(tmp.path().join("db")).unwrap();
    let db = crate::db::test_db(&tmp.path().join("db")).await;
    let id = crate::domain::projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "PiZero", "handbuch" => folder.to_string_lossy().into_owned()})
        .await
        .unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let fa = FileAccess::new(std::slice::from_ref(&root), &[]).unwrap();

    // without a repository: the files on disk
    let p = plan(&db, &fa, id, &folder, None, None).await.unwrap();
    assert_eq!(p.source, "folder");
    assert_eq!(p.name, "PiZero-gerber.zip");
    assert_eq!(p.files, ["PiZero-F_Cu.gbr", "PiZero-PTH.drl", "PiZero-job.gbrjob", "gerber/PiZero-B_Cu.gbr"]);
    assert_eq!(zip_names(&build(&p, 1 << 20).await.unwrap()), sorted(p.entries.clone()));

    // a symlink in the repository (mode 120000) never goes in
    #[cfg(unix)]
    std::os::unix::fs::symlink("PiZero-F_Cu.gbr", folder.join("PiZero-Link.gbr")).unwrap();
    let first = crate::gitrepo::init(&folder, "Test", "host", "Start").await.unwrap();
    #[cfg(unix)]
    assert!(crate::gitrepo::must_t(&folder, &["ls-files", "-s", "PiZero-Link.gbr"], None, crate::gitrepo::TIMEOUT).await.unwrap().text().starts_with("120000"));
    // without a release: the head of the main line
    let p = plan(&db, &fa, id, &folder, None, None).await.unwrap();
    assert_eq!(p.source, "head");
    assert_eq!(p.name, format!("PiZero-main-{}-gerber.zip", &first[..7]));
    assert_eq!(p.files, ["PiZero-F_Cu.gbr", "PiZero-PTH.drl", "PiZero-job.gbrjob", "gerber/PiZero-B_Cu.gbr"]);

    // release A, then a newer commit and an uncommitted change
    let c = crate::gitrepo::create_tag(&folder, "v1.0-A", "Rev A", "Test", "host").await.unwrap();
    db.execute_raw(&format!(
        "INSERT INTO projektversion (Projekt_ID, Version, Revision, Bezeichnung, Info) VALUES ({id}, '1.0', 'A', 'Version 1.0 Rev. A', 'git v1.0-A {c}')"
    ))
    .await
    .unwrap();
    let vid = db.scalar("SELECT MAX(ID) FROM projektversion", &[]).await.unwrap().as_i64().unwrap();
    std::fs::write(folder.join("PiZero-F_Cu.gbr"), "rev B").unwrap();
    std::fs::write(folder.join("PiZero-In1_Cu.gbr"), "neu").unwrap();
    crate::gitrepo::must_t(&folder, &["add", "-A"], None, crate::gitrepo::TIMEOUT).await.unwrap();
    crate::gitrepo::must_t(&folder, &["-c", "user.name=T", "-c", "user.email=t@x", "commit", "-q", "-m", "B"], None, crate::gitrepo::TIMEOUT).await.unwrap();
    std::fs::write(folder.join("PiZero-F_Cu.gbr"), "Arbeitskopie").unwrap();

    // the version chosen: its tag
    let p = plan(&db, &fa, id, &folder, Some(vid), None).await.unwrap();
    assert_eq!(p.source, "tag");
    assert_eq!(p.tag.as_deref(), Some("v1.0-A"));
    assert_eq!(p.version_id, Some(vid));
    assert_eq!(p.name, "PiZero-v1.0-A-gerber.zip");
    let z = build(&p, 1 << 20).await.unwrap();
    assert_eq!(zip_names(&z), ["PiZero-B_Cu.gbr", "PiZero-F_Cu.gbr", "PiZero-PTH.drl", "PiZero-job.gbrjob"]);
    assert_eq!(zip_text(&z, "PiZero-F_Cu.gbr"), "rev A");
    // no version ("Arbeitsstand"): the head of the line, not the newer release
    // and not the uncommitted change
    let head = crate::gitrepo::branch_commit(&folder, "main").await.unwrap().or(crate::gitrepo::branch_commit(&folder, "master").await.unwrap()).unwrap();
    for p in [plan(&db, &fa, id, &folder, None, None).await.unwrap(), plan(&db, &fa, id, &folder, None, Some("main")).await.unwrap()] {
        assert_eq!((p.source, p.tag.as_deref(), p.version_id), ("head", None, None));
        assert_eq!(p.commit.as_deref(), Some(head.as_str()));
        assert_eq!(p.name, format!("PiZero-main-{}-gerber.zip", &head[..7]));
        let z = build(&p, 1 << 20).await.unwrap();
        assert_eq!(zip_names(&z), ["PiZero-B_Cu.gbr", "PiZero-F_Cu.gbr", "PiZero-In1_Cu.gbr", "PiZero-PTH.drl", "PiZero-job.gbrjob"]);
        assert_eq!(zip_text(&z, "PiZero-F_Cu.gbr"), "rev B");
    }
    // too large: refused
    let p = plan(&db, &fa, id, &folder, Some(vid), None).await.unwrap();
    assert!(build(&p, 3).await.is_err());
    // a version of another project, a version with the wrong line
    assert!(plan(&db, &fa, id + 1000, &folder, Some(vid), None).await.is_err());
    assert!(plan(&db, &fa, id, &folder, Some(vid), Some("RPI")).await.is_err());
    assert_eq!(plan(&db, &fa, id, &folder, Some(vid), Some("main")).await.unwrap().tag.as_deref(), Some("v1.0-A"));
}

/// The newest release came before the Gerber files (they exist only at the
/// head): "Arbeitsstand" packs the head; the release chosen explicitly has
/// none (404, no fallback to another state).
#[tokio::test]
async fn working_state_packs_the_head_when_the_release_has_no_gerbers() {
    if !crate::githttp::testutil::git_available() {
        eprintln!("git fehlt – Test übersprungen");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("Audio");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("Audio.kicad_pcb"), "(kicad_pcb)").unwrap();
    let folder = std::fs::canonicalize(&folder).unwrap();
    std::fs::create_dir_all(tmp.path().join("db")).unwrap();
    let db = crate::db::test_db(&tmp.path().join("db")).await;
    let id = crate::domain::projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Audio", "handbuch" => folder.to_string_lossy().into_owned()})
        .await
        .unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let fa = FileAccess::new(std::slice::from_ref(&root), &[]).unwrap();
    crate::gitrepo::init(&folder, "Test", "host", "Start").await.unwrap();
    let c = crate::gitrepo::create_tag(&folder, "v1.0-B", "Rev B", "Test", "host").await.unwrap();
    db.execute_raw(&format!(
        "INSERT INTO projektversion (Projekt_ID, Version, Revision, Bezeichnung, Info) VALUES ({id}, '1.0', 'B', 'Version 1.0 Rev. B', 'git v1.0-B {c}')"
    ))
    .await
    .unwrap();
    let vid = db.scalar("SELECT MAX(ID) FROM projektversion", &[]).await.unwrap().as_i64().unwrap();
    // the Gerber files come after the release
    std::fs::create_dir_all(folder.join("gerber")).unwrap();
    std::fs::write(folder.join("gerber/Audio-F_Cu.gbr"), "G04*").unwrap();
    std::fs::write(folder.join("gerber/Audio-PTH.drl"), "M48").unwrap();
    crate::gitrepo::must_t(&folder, &["add", "-A"], None, crate::gitrepo::TIMEOUT).await.unwrap();
    crate::gitrepo::must_t(&folder, &["-c", "user.name=T", "-c", "user.email=t@x", "commit", "-q", "-m", "Gerber"], None, crate::gitrepo::TIMEOUT).await.unwrap();

    for p in [plan(&db, &fa, id, &folder, None, None).await.unwrap(), plan(&db, &fa, id, &folder, None, Some("main")).await.unwrap()] {
        assert_eq!(p.source, "head", "{p:?}");
        assert_eq!(p.files, ["gerber/Audio-F_Cu.gbr", "gerber/Audio-PTH.drl"]);
        assert!(p.name.starts_with("Audio-main-") && p.name.ends_with("-gerber.zip"), "{}", p.name);
        assert_eq!(zip_names(&build(&p, 1 << 20).await.unwrap()), sorted(p.entries.clone()));
    }
    // a variant branch checked out in the folder: the main line stays main
    let git = |args: &'static [&'static str]| {
        let f = folder.clone();
        async move { crate::gitrepo::must_t(&f, args, None, crate::gitrepo::TIMEOUT).await.unwrap() }
    };
    let main = crate::gitrepo::checked_out_branch(&folder).await.unwrap().unwrap();
    let main_commit = crate::gitrepo::branch_commit(&folder, &main).await.unwrap().unwrap();
    git(&["checkout", "-q", "-b", "variante/RPI"]).await;
    std::fs::write(folder.join("gerber/Audio-B_Cu.gbr"), "RPI").unwrap();
    git(&["add", "-A"]).await;
    git(&["-c", "user.name=T", "-c", "user.email=t@x", "commit", "-q", "-m", "RPI"]).await;
    let p = plan(&db, &fa, id, &folder, None, None).await.unwrap();
    assert_eq!(p.commit.as_deref(), Some(main_commit.as_str()));
    assert_eq!(p.files, ["gerber/Audio-F_Cu.gbr", "gerber/Audio-PTH.drl"]);
    // the main branch named master (older repositories): found as well
    if main == "main" {
        git(&["branch", "-m", "main", "master"]).await;
        let p = plan(&db, &fa, id, &folder, None, Some("main")).await.unwrap();
        assert_eq!(p.commit.as_deref(), Some(main_commit.as_str()));
    }

    let p = plan(&db, &fa, id, &folder, Some(vid), None).await.unwrap();
    assert_eq!((p.source, p.tag.as_deref()), ("tag", Some("v1.0-B")));
    assert!(p.files.is_empty());
    let e = build(&p, 1 << 20).await.unwrap_err();
    assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::NotFound(_))), "{e}");
}

/// `git archive` names a non-ASCII path in UTF-8; the flat ZIP spells it in ASCII.
#[tokio::test]
async fn flatten_spells_umlaut_names_from_git_in_ascii() {
    if !crate::githttp::testutil::git_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("Fräslift");
    std::fs::create_dir_all(folder.join("gerber")).unwrap();
    std::fs::write(folder.join("gerber/Fräslift-F_Cu.gbr"), "F").unwrap();
    let folder = std::fs::canonicalize(&folder).unwrap();
    crate::gitrepo::init(&folder, "Test", "host", "Start").await.unwrap();
    let paths = vec!["gerber/Fräslift-F_Cu.gbr".to_string()];
    let nested = crate::gitrepo::archive_paths_zip(&folder, "HEAD", &paths).await.unwrap();
    let z = super::flatten(&nested, &paths).unwrap();
    assert_eq!(zip_names(&z), ["Fraeslift-F_Cu.gbr"]);
    assert_eq!(zip_text(&z, "Fraeslift-F_Cu.gbr"), "F");
}
