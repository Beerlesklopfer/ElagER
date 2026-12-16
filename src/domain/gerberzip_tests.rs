// SPDX-FileCopyrightText: 2026 ElageR contributors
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
    assert_eq!(zip_names(&build(&p, 1 << 20).await.unwrap()), p.files);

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

    for p in [plan(&db, &fa, id, &folder, Some(vid), None).await.unwrap(), plan(&db, &fa, id, &folder, None, Some("main")).await.unwrap()] {
        assert_eq!(p.source, "tag");
        assert_eq!(p.tag.as_deref(), Some("v1.0-A"));
        assert_eq!(p.version_id, Some(vid));
        assert_eq!(p.name, "PiZero-v1.0-A-gerber.zip");
        let z = build(&p, 1 << 20).await.unwrap();
        assert_eq!(zip_names(&z), ["PiZero-F_Cu.gbr", "PiZero-PTH.drl", "PiZero-job.gbrjob", "gerber/PiZero-B_Cu.gbr"]);
        assert_eq!(zip_text(&z, "PiZero-F_Cu.gbr"), "rev A");
    }
    // too large: refused
    let p = plan(&db, &fa, id, &folder, Some(vid), None).await.unwrap();
    assert!(build(&p, 3).await.is_err());
    // a version of another project, a version with the wrong line
    assert!(plan(&db, &fa, id + 1000, &folder, Some(vid), None).await.is_err());
    assert!(plan(&db, &fa, id, &folder, Some(vid), Some("RPI")).await.is_err());
    assert_eq!(plan(&db, &fa, id, &folder, Some(vid), Some("main")).await.unwrap().tag.as_deref(), Some("v1.0-A"));
}
