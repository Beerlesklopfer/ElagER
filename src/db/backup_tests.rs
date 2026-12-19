// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Backup and restore: the formats, SQLite end to end, and – with
//! `ELAGER_TEST_SALES_PG_URL` / `ELAGER_TEST_SALES_MYSQL_URL` (CI job
//! "Verkaufstabellen") – the procedure `elager_backup` on PostgreSQL and
//! MariaDB. Invented data.

use super::*;
use crate::db::{ddl, ddl_backup, ConnectOptions, Db, Row};

// ---------------------------------------------------------------------------
// formats
// ---------------------------------------------------------------------------

#[test]
fn directory_argument() {
    assert_eq!(check_dir("/var/backups/elager/db/").unwrap(), "/var/backups/elager/db");
    assert_eq!(check_dir("/srv/x").unwrap(), "/srv/x");
    assert_eq!(check_dir(r"D:\Sicherung\ElageR\").unwrap(), r"D:\Sicherung\ElageR");
    assert_eq!(check_dir("C:/Sicherung").unwrap(), "C:/Sicherung");
    for bad in [
        "",
        "relativ/ordner",
        "./x",
        "/tmp/a'b",
        "/tmp/a\"b",
        "/tmp/a;b",
        "/tmp/a`b",
        "/tmp/a\nb",
        "/tmp/a\tb",
        "/tmp/a\u{7f}b",
        "/tmp/../etc",
        "/tmp/..",
        r"C:\x\..\y",
        "/",
        "//",
        r"C:\",
        "C:",
    ] {
        assert!(check_dir(bad).is_err(), "{bad:?}");
    }
    assert!(check_dir(&format!("/{}", "a".repeat(400))).is_err());
    assert!(check_dir(&format!("/{}", "a".repeat(398))).is_ok());
    // two dots inside a name are fine
    assert!(check_dir("/tmp/a..b").is_ok());
}

#[test]
fn line_escapes() {
    for s in ["plain", "a\tb\nc\r\\d", "CREATE FUNCTION x() AS $$\nBEGIN\n  RETURN '\\x';\nEND\n$$", "ä€😀", ""] {
        let e = escape_line(s);
        assert!(!e.contains(['\n', '\r', '\t']), "{e:?}");
        assert_eq!(unescape_line(&e), s);
    }
    // PostgreSQL's other escapes
    assert_eq!(unescape_line(r"a\bb\fc\vd\\"), "a\u{8}b\u{c}c\u{b}d\\");
    let st = vec![(Phase::Pre, "CREATE TABLE t (a int)".to_string()), (Phase::Post, "CREATE TRIGGER x\nBEGIN\tEND".to_string())];
    assert_eq!(parse_schema(&render_schema(&st)).unwrap(), st);
    assert!(parse_schema("mid\tx\n").is_err());
    assert!(parse_schema("pre x\n").is_err());
}

#[test]
fn manifest_round_trip() {
    let m = Manifest {
        format: FORMAT,
        backend: "postgresql".into(),
        elager_ddl: Some(41),
        elela: "V4.2.23A04".into(),
        database: "elela".into(),
        created: "2026-12-19T10:11:12".into(),
        tables: vec![("adr".into(), 3), ("elager_meta".into(), 0)],
        complete: true,
    };
    let text = m.render();
    assert!(text.ends_with("complete=1\n"));
    assert_eq!(Manifest::parse(&text).unwrap(), m);
    assert_eq!(m.rows(), 3);
    // as the procedures write it (PostgreSQL COPY text, MariaDB raw lines)
    let pg = "format=1\nbackend=postgresql\nelager_ddl=41\nelela=V4.2\ndatabase=elela\ncreated=2026-12-19T10:11:12\ntable=adr;rows=3\nschema=schema.txt\ncomplete=1\n";
    let p = Manifest::parse(pg).unwrap();
    assert!(p.complete && p.tables == vec![("adr".to_string(), 3)]);
    // incomplete, unknown keys are ignored, bad table names refused
    let inc = Manifest::parse("format=1\nbackend=sqlite\nkuenftig=x\n").unwrap();
    assert!(!inc.complete);
    assert!(Manifest::parse("format=1\ntable=a/b;rows=1\n").is_err());
    assert!(Manifest::parse("format=1\ntable=a;rows=x\n").is_err());
    assert!(Manifest::parse("format=1\nunsinn\n").is_err());
}

#[test]
fn csv_null_empty_quotes_newlines() {
    let rec: Vec<Option<String>> = vec![
        Some("1".into()),
        None,
        Some(String::new()),
        Some("a,b \"c\"".into()),
        Some("zwei\nZeilen\r\nund ä€".into()),
        Some("\\x00ff".into()),
    ];
    let mut text = "id,a,b,c,d,e\n".to_string();
    text.push_str(&csv_line(&rec));
    text.push_str(&csv_line(&[None]));
    text.push_str(&csv_line(&[Some(String::new())]));
    let mut r = CsvReader::new(text.as_bytes());
    assert_eq!(r.next_record().unwrap().unwrap(), ["id", "a", "b", "c", "d", "e"].map(|s| Some(s.to_string())).to_vec());
    assert_eq!(r.next_record().unwrap().unwrap(), rec);
    // a record with one NULL is an empty line
    assert_eq!(r.next_record().unwrap().unwrap(), vec![None]);
    assert_eq!(r.next_record().unwrap().unwrap(), vec![Some(String::new())]);
    assert!(r.next_record().unwrap().is_none());
    // PostgreSQL's CSV with CRLF and a last line without newline
    let mut r = CsvReader::new("a,b\r\n\"1\",\r\n\"2\",\"x\"".as_bytes());
    r.next_record().unwrap();
    assert_eq!(r.next_record().unwrap().unwrap(), vec![Some("1".into()), None]);
    assert_eq!(r.next_record().unwrap().unwrap(), vec![Some("2".into()), Some("x".into())]);
    assert!(CsvReader::new("\"offen\n".as_bytes()).next_record().is_err());
    assert!(CsvReader::new("\"a\"b\n".as_bytes()).next_record().is_err());
    // invalid UTF-8 is an error, not a lossy value
    assert!(CsvReader::new(&b"\"\xff\"\n"[..]).next_record().unwrap_err().to_string().contains("UTF-8"));
    // record by record from a reader with a tiny buffer: values across lines and buffer ends
    let big = format!("{}\n{}", "x".repeat(10_000), "y\"z");
    let text = format!("a,b\n{}{}", csv_line(&[Some(big.clone()), None]), csv_line(&[Some("2".into()), Some("".into())]));
    let mut r = CsvReader::new(std::io::BufReader::with_capacity(7, text.as_bytes()));
    r.next_record().unwrap();
    assert_eq!(r.next_record().unwrap().unwrap(), vec![Some(big), None]);
    assert_eq!(r.next_record().unwrap().unwrap(), vec![Some("2".into()), Some(String::new())]);
    assert!(r.next_record().unwrap().is_none());
    assert_eq!(unhex("\\x00ff10"), Some(vec![0, 255, 16]));
    assert_eq!(unhex("\\x0"), None);
    assert_eq!(unhex("x00"), None);
    assert_eq!(hex(&[0, 255, 16]), "\\x00ff10");
}

#[test]
fn folder_must_be_empty() {
    let dir = tempfile::tempdir().unwrap();
    ensure_empty(dir.path(), false).unwrap();
    std::fs::write(dir.path().join(MANIFEST), "format=1\nbackend=postgresql\ntable=adr;rows=0\ncomplete=0\n").unwrap();
    std::fs::write(dir.path().join("adr.csv"), "id\n").unwrap();
    std::fs::write(dir.path().join(SCHEMA), "").unwrap();
    assert!(ensure_empty(dir.path(), false).unwrap_err().to_string().contains("--replace"));
    // --replace removes only what the old manifest lists: not another CSV file
    std::fs::write(dir.path().join("fremd.csv"), "x").unwrap();
    let e = ensure_empty(dir.path(), true).unwrap_err().to_string();
    assert!(e.contains("fremd.csv") && !e.contains("adr.csv"), "{e}");
    assert!(dir.path().join(MANIFEST).exists(), "nothing removed");
    std::fs::remove_file(dir.path().join("fremd.csv")).unwrap();
    ensure_empty(dir.path(), true).unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    // without a manifest only manifest, schema and checksums are known
    std::fs::write(dir.path().join("adr.csv"), "id\n").unwrap();
    std::fs::write(dir.path().join(SUMS), "").unwrap();
    assert!(ensure_empty(dir.path(), true).unwrap_err().to_string().contains("adr.csv"));
    std::fs::remove_file(dir.path().join("adr.csv")).unwrap();
    ensure_empty(dir.path(), true).unwrap();
}

#[cfg(unix)]
#[test]
fn trusted_folders_and_files() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("s");
    std::fs::create_dir(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    check_trusted(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(check_trusted(&d).unwrap_err().to_string().contains("beschreibbar"));
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o750)).unwrap();
    let f = d.join(MANIFEST);
    std::fs::write(&f, "x").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o620)).unwrap();
    assert!(check_trusted(&f).unwrap_err().to_string().contains("beschreibbar"));
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&d, &link).unwrap();
    assert!(check_trusted(&link).unwrap_err().to_string().contains("symbolischer Link"));
    // new files never replace one, nor follow a link
    std::os::unix::fs::symlink(dir.path().join("ziel"), d.join("a.csv")).unwrap();
    assert!(create_new(&d.join("a.csv")).is_err());
    assert!(!dir.path().join("ziel").exists());
    // a server folder this user may not read is "not visible here", no error
    assert!(visible_here(&d).unwrap());
    assert!(!visible_here(&dir.path().join("fehlt")).unwrap());
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o000)).unwrap();
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        assert!(!visible_here(&d).unwrap());
    }
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
}

// ---------------------------------------------------------------------------
// SQLite end to end
// ---------------------------------------------------------------------------

/// Only this user may write `p` (restore refuses others' files whatever the umask).
fn private(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = if p.is_dir() { 0o700 } else { 0o600 };
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = p;
}

/// All rows of every table (except elager_temp), sorted, for comparing two databases.
pub(crate) async fn snapshot(db: &Db) -> std::collections::BTreeMap<String, Vec<String>> {
    db.reload_schema().await.unwrap();
    let names: Vec<String> = db.schema().await.tables.values().map(|t| t.name.clone()).filter(|n| n != SKIP_TABLE).collect();
    let mut out = std::collections::BTreeMap::new();
    for t in names {
        let rows: Vec<Row> = db.query(&format!("SELECT * FROM {}", quote_ident(db.backend, &t)), &[]).await.unwrap();
        let mut v: Vec<String> = rows.iter().map(|r| format!("{r:?}")).collect();
        v.sort();
        out.insert(t.to_lowercase(), v);
    }
    out
}

async fn sqlite_db(path: &Path) -> Db {
    Db::connect(ConnectOptions { url: format!("sqlite://{}", path.display()), readonly: false, create: true }).await.unwrap()
}

#[tokio::test]
async fn sqlite_backup_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    db.execute_raw(
        "INSERT INTO param (ParNr, ParName, ValText) VALUES (1, 'DB-Version', 'V4.2.23A04');
         INSERT INTO adr (ID, Bezeichnung, Strasse, Ort, Bemerkung) VALUES
           (1, 'Müller \"Elektro\", GmbH', '', NULL, 'zwei
Zeilen und ein \\ Backslash'),
           (2, 'Ångström ✓', 'Weg 1;2', 'Köln', '');
         INSERT INTO elager_datev (Schluessel, Beraternummer) VALUES ('datev', 1001);
         CREATE TABLE ohne_schluessel (a TEXT, b REAL, c BLOB);
         INSERT INTO ohne_schluessel VALUES ('x', 1.5, x'00ff0a22'), (NULL, 2.0, NULL), ('', -0.25, x'');
         CREATE TABLE zaehler (ID INTEGER PRIMARY KEY AUTOINCREMENT, t TEXT);
         INSERT INTO zaehler (t) VALUES ('a'), ('b'), ('c');
         DELETE FROM zaehler WHERE ID = 3;",
    )
    .await
    .unwrap();
    db.execute_raw("UPDATE adr SET Bezeichnung = Bezeichnung WHERE ID = 2").await.unwrap();
    db.reload_schema().await.unwrap();
    let before = snapshot(&db).await;
    assert!(before["elager_audit"].len() >= 3, "triggers wrote audit rows");

    // read-only, as `elager db backup` opens it
    let url = format!("sqlite://{}", dir.path().join("test.sq3").display());
    let ro = Db::connect(ConnectOptions { url, readonly: true, create: false }).await.unwrap();
    let out = dir.path().join("sicherung");
    let s = backup(&ro, out.to_str().unwrap(), false).await.unwrap();
    assert!(s.sums && s.report().contains("Tabellen"), "{}", s.report());
    let m = read_manifest(&out).unwrap();
    assert_eq!(m.backend, "sqlite");
    assert_eq!(m.elela, "V4.2.23A04");
    assert_eq!(m.elager_ddl, Some(ddl::DDL_VERSION));
    assert!(!m.tables.iter().any(|(t, _)| t == SKIP_TABLE));
    assert_eq!(m.tables.iter().find(|(t, _)| t == "adr").unwrap().1, 2);
    assert!(out.join(SQLITE_COPY).is_file() && out.join("adr.csv").is_file() && out.join(SUMS).is_file());
    assert_eq!(verify_sums(&out).unwrap(), Some(m.tables.len() + 3));
    let adr = std::fs::read_to_string(out.join("adr.csv")).unwrap();
    assert!(adr.contains("\"Müller \"\"Elektro\"\", GmbH\""), "{adr}");
    let raw = std::fs::read_to_string(out.join("ohne_schluessel.csv")).unwrap();
    assert_eq!(raw, "a,b,c\n\"x\",\"1.5\",\"\\x00ff0a22\"\n,\"2.0\",\n\"\",\"-0.25\",\"\\x\"\n");
    // a second backup into the same folder needs --replace
    assert!(backup(&ro, out.to_str().unwrap(), false).await.unwrap_err().to_string().contains("--replace"));
    backup(&ro, out.to_str().unwrap(), true).await.unwrap();

    // restore into a new, empty database
    let target = dir.path().join("neu.sq3");
    let new = sqlite_db(&target).await;
    let r = restore(&new, &out).await.unwrap();
    assert_eq!(r.checked, Some(m.tables.len() + 3));
    assert!(r.report(&out).contains("alle Zeilenzahlen stimmen"));
    let after = snapshot(&new).await;
    assert_eq!(before.keys().collect::<Vec<_>>(), after.keys().collect::<Vec<_>>());
    for (t, rows) in &before {
        assert_eq!(rows, &after[t], "table {t}");
    }
    // the triggers came back (after the data: no new audit rows from the restore) and work
    assert_eq!(new.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    let audit = |d: Db| async move { d.scalar("SELECT COUNT(*) AS n FROM elager_audit", &[]).await.unwrap().as_i64().unwrap() };
    let n = audit(new.clone()).await;
    new.execute_raw("UPDATE adr SET Ort = 'Bonn' WHERE ID = 1").await.unwrap();
    assert_eq!(audit(new.clone()).await, n + 1);
    // AUTOINCREMENT goes on after the deleted 3
    new.execute_raw("INSERT INTO zaehler (t) VALUES ('d')").await.unwrap();
    assert_eq!(new.scalar("SELECT MAX(ID) AS n FROM zaehler", &[]).await.unwrap().as_i64(), Some(4));

    // never into a database with tables
    let e = restore(&new, &out).await.unwrap_err().to_string();
    assert!(e.contains("nicht leer"), "{e}");
    let e = restore(&db, &out).await.unwrap_err().to_string();
    assert!(e.contains("nicht leer"), "{e}");
}

#[tokio::test]
async fn restore_refuses_damaged_backups() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let out = dir.path().join("s");
    backup(&db, out.to_str().unwrap(), false).await.unwrap();
    let empty = |name: &str| {
        let p = dir.path().join(name);
        async move { sqlite_db(&p).await }
    };
    // a changed CSV file: checksum
    let f = out.join("adr.csv");
    let orig = std::fs::read(&f).unwrap();
    std::fs::write(&f, [orig.as_slice(), b"\"9\"\n"].concat()).unwrap();
    let e = restore(&empty("a.sq3").await, &out).await.unwrap_err().to_string();
    assert!(e.contains("Prüfsumme von adr.csv"), "{e}");
    std::fs::write(&f, &orig).unwrap();
    // no manifest / incomplete manifest
    let man = std::fs::read_to_string(out.join(MANIFEST)).unwrap();
    std::fs::remove_file(out.join(SUMS)).unwrap();
    std::fs::write(out.join(MANIFEST), man.replace("complete=1\n", "")).unwrap();
    let e = restore(&empty("b.sq3").await, &out).await.unwrap_err().to_string();
    assert!(e.contains("unvollständig"), "{e}");
    std::fs::remove_file(out.join(MANIFEST)).unwrap();
    let e = restore(&empty("c.sq3").await, &out).await.unwrap_err().to_string();
    assert!(e.contains("keine vollständige ElageR-Sicherung"), "{e}");
    // another backend
    std::fs::write(out.join(MANIFEST), man.replace("backend=sqlite", "backend=postgresql")).unwrap();
    private(&out.join(MANIFEST));
    let e = restore(&empty("d.sq3").await, &out).await.unwrap_err().to_string();
    assert!(e.contains("dieselbe Datenbankart"), "{e}");
    // without SHA256SUMS: restored, the report says only the counts were checked
    std::fs::write(out.join(MANIFEST), &man).unwrap();
    let r = restore(&empty("e.sq3").await, &out).await.unwrap();
    assert!(r.checked.is_none() && r.report(&out).contains("nur die Zeilenzahlen"));
    // a row count that does not match the manifest: checked before the commit
    std::fs::write(out.join(MANIFEST), man.replace("table=tree_typ;rows=0", "table=tree_typ;rows=5")).unwrap();
    let f = empty("f.sq3").await;
    let e = format!("{:#}", restore(&f, &out).await.unwrap_err());
    assert!(e.contains("tree_typ") && e.contains("laut Manifest 5"), "{e}");
    f.reload_schema().await.unwrap();
    assert!(!f.schema().await.has_table("adr"), "nothing committed");
    // a group-writable backup folder is refused
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::write(out.join(MANIFEST), &man).unwrap();
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o770)).unwrap();
        let e = restore(&empty("g.sq3").await, &out).await.unwrap_err().to_string();
        assert!(e.contains("beschreibbar"), "{e}");
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

/// v41 → current (v42 the backup procedure): nothing to add for it on SQLite, the version rises; the upgrade runs twice without harm.
#[tokio::test]
async fn upgrade_to_v42() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    for _ in 0..2 {
        db.execute_raw("UPDATE elager_meta SET val = 41 WHERE name = 'ddl_version'").await.unwrap();
        db.reload_schema().await.unwrap();
        assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(41));
        assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    }
    assert!(ddl::DDL_VERSION >= PROCEDURE_DDL_VERSION, "the procedure came with v42, later versions keep it");
    // the procedure is part of the upgrade on the servers, and of uninstall
    for b in [Backend::Postgres, Backend::MySql] {
        let up = ddl::upgrade_statements(b);
        assert!(up.iter().any(|s| s.contains("elager_backup(")), "{b:?}");
        assert!(ddl::uninstall_statements(b, &[], false).iter().any(|s| s.contains("elager_backup")), "{b:?}");
    }
}

// ---------------------------------------------------------------------------
// PostgreSQL and MariaDB (CI job "Verkaufstabellen")
// ---------------------------------------------------------------------------

/// URL of database `name` on the server of `url`.
fn with_database(url: &str, name: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (url, None),
    };
    let cut = base.rfind('/').expect("URL with database");
    let mut u = format!("{}/{name}", &base[..cut]);
    if let Some(q) = query {
        u.push('?');
        u.push_str(q);
    }
    u
}

/// A fresh, empty database `name` next to the test database.
async fn fresh_database(admin: &Db, url: &str, name: &str) -> Db {
    let q = |n: &str| match admin.backend {
        Backend::MySql => format!("`{n}`"),
        _ => format!("\"{n}\""),
    };
    admin.execute_raw(&format!("DROP DATABASE IF EXISTS {}", q(name))).await.unwrap();
    admin.execute_raw(&format!("CREATE DATABASE {}", q(name))).await.unwrap();
    Db::connect(ConnectOptions { url: with_database(url, name), readonly: false, create: false }).await.unwrap()
}

/// Tables with what a backup must keep: NULL against empty text, quotes, commas,
/// newlines, backslashes, Unicode, bytes, a table without key, a sequence / an
/// AUTO_INCREMENT behind a deleted row, a unique index, a CHECK, a foreign key,
/// the ElageR triggers.
async fn server_source(db: &Db) {
    let (id, bytes, float, ts) = match db.backend {
        Backend::Postgres => ("ID BIGSERIAL PRIMARY KEY", "BYTEA", "DOUBLE PRECISION", "TIMESTAMP(3)"),
        _ => ("ID BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY", "LONGBLOB", "DOUBLE", "DATETIME(3)"),
    };
    for s in [
        format!(
            "CREATE TABLE teil (ID INTEGER NOT NULL PRIMARY KEY, IDGUID VARCHAR(38), IDGUIDT {float}, AendDatum {ts}, \
             Bezeichnung VARCHAR(100) NOT NULL, Notiz TEXT, Menge NUMERIC(12,3) CHECK (Menge >= 0), Bild {bytes})"
        ),
        "CREATE UNIQUE INDEX teil_bez_ux ON teil (Bezeichnung)".to_string(),
        format!("CREATE TABLE lager ({id}, Teil_ID INTEGER NOT NULL, Fach VARCHAR(20), FOREIGN KEY (Teil_ID) REFERENCES teil (ID))"),
        "CREATE TABLE ohne_schluessel (a VARCHAR(20), b INTEGER)".to_string(),
        "CREATE TABLE param (ParNr INTEGER NOT NULL PRIMARY KEY, ValText VARCHAR(250))".to_string(),
    ] {
        db.execute_raw(&s).await.unwrap();
    }
    ddl::run(db, &ddl::base_statements(db.backend, &["teil".to_string()])).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 42 WHERE name = 'ddl_version'").await.unwrap();
    let probe = match db.backend {
        Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    // the v42 statements twice: idempotent
    for _ in 0..2 {
        assert!(db.locked_unless(&[], probe, &ddl_backup::statements(db.backend)).await.unwrap());
    }
    let blob = match db.backend {
        Backend::Postgres => "'\\x00ff0a22'::bytea",
        _ => "X'00FF0A22'",
    };
    let nl = match db.backend {
        Backend::Postgres => "E'zwei\\nZeilen \\\\ mit Backslash'",
        _ => "'zwei\\nZeilen \\\\ mit Backslash'",
    };
    for s in [
        "INSERT INTO param (ParNr, ValText) VALUES (1, 'V4.2.23A04')".to_string(),
        format!("INSERT INTO teil (ID, Bezeichnung, Notiz, Menge, Bild) VALUES (1, 'Müller \"Elektro\", GmbH', {nl}, 1.5, {blob})"),
        "INSERT INTO teil (ID, Bezeichnung, Notiz, Menge, Bild) VALUES (2, 'Ångström ✓', '', 0, NULL)".to_string(),
        "INSERT INTO teil (ID, Bezeichnung, Notiz, Menge) VALUES (3, 'Semikolon; Komma, Tab\tEnde', NULL, NULL)".to_string(),
        "INSERT INTO lager (Teil_ID, Fach) VALUES (1, 'A1'), (2, NULL), (3, '')".to_string(),
        "DELETE FROM lager WHERE Fach = ''".to_string(),
        "INSERT INTO ohne_schluessel (a, b) VALUES ('x', 1), (NULL, NULL), ('', 0)".to_string(),
        "UPDATE teil SET Bezeichnung = Bezeichnung WHERE ID = 2".to_string(),
    ] {
        db.execute_raw(&s).await.unwrap();
    }
    db.reload_schema().await.unwrap();
}

/// The files the procedure wrote on the database server, copied here through
/// the database (pg_read_file / LOAD_FILE: the runner does not see the
/// container's file system).
async fn fetch_files(db: &Db, server_dir: &str, local: &Path) -> Manifest {
    let read = |name: String| async move {
        let path = format!("{server_dir}/{name}");
        let v = match db.backend {
            Backend::Postgres => db.scalar("SELECT pg_read_file(?) AS f", &[Value::Text(path.clone())]).await.unwrap(),
            _ => db.scalar("SELECT LOAD_FILE(?) AS f", &[Value::Text(path.clone())]).await.unwrap(),
        };
        match v {
            Value::Text(s) => s.into_bytes(),
            Value::Blob(b) => b,
            other => panic!("{path}: {other:?} (Datei nicht lesbar?)"),
        }
    };
    std::fs::create_dir_all(local).unwrap();
    private(local);
    let man = read(MANIFEST.to_string()).await;
    std::fs::write(local.join(MANIFEST), &man).unwrap();
    private(&local.join(MANIFEST));
    let m = Manifest::parse(std::str::from_utf8(&man).unwrap()).unwrap();
    let mut files: Vec<String> = m.tables.iter().map(|(t, _)| csv_name(t)).collect();
    files.push(SCHEMA.to_string());
    for f in files {
        let bytes = read(f.clone()).await;
        std::fs::write(local.join(&f), bytes).unwrap();
        private(&local.join(&f));
    }
    write_sums(local, &backup_files(&m, false)).unwrap();
    m
}

async fn server_suite(url: String) {
    let admin = Db::connect(ConnectOptions { url: url.clone(), readonly: false, create: false }).await.unwrap();
    let src = fresh_database(&admin, &url, "elager_bk_src").await;
    Box::pin(server_source(&src)).await;
    let before = snapshot(&src).await;

    // only the owner may call the function (PostgreSQL)
    if src.backend == Backend::Postgres {
        let public = src.scalar("SELECT has_function_privilege('public', 'elager_backup(text)', 'EXECUTE') AS p", &[]).await.unwrap();
        assert_eq!(public.as_i64(), Some(0), "EXECUTE for PUBLIC revoked");
    }
    // bad folders are refused by the procedure itself
    for bad in ["relativ", "/tmp/x'; DROP TABLE teil; --", "/tmp/../etc", "/"] {
        let sql = match src.backend {
            Backend::Postgres => "SELECT elager_backup(?) AS r",
            _ => "CALL elager_backup(?)",
        };
        let e = src.query(sql, &[Value::Text(bad.into())]).await.unwrap_err();
        assert!(format!("{e:#}").contains("elager_backup:"), "{bad}: {e:#}");
    }
    assert!(src.schema().await.has_table("teil"), "nothing dropped");

    // MariaDB writes only where secure_file_priv allows it (empty: anywhere)
    let server_dir = match src.backend {
        Backend::MySql => match src.scalar("SELECT @@secure_file_priv AS d", &[]).await.unwrap() {
            Value::Null => panic!("secure_file_priv ist NULL: MariaDB schreibt keine Dateien"),
            v => match v.to_text().unwrap_or_default().trim_end_matches('/') {
                "" => "/tmp".to_string(),
                d => d.to_string(),
            },
        },
        _ => "/tmp".to_string(),
    };
    let answer = Box::pin(call_procedure(&src, &server_dir)).await.unwrap();
    assert!(answer.contains("Tabellen") && answer.contains("Zeilen"), "{answer}");
    let tmp = tempfile::tempdir().unwrap();
    let local = tmp.path().join("sicherung");
    let m = Box::pin(fetch_files(&src, &server_dir, &local)).await;
    assert_eq!(m.backend, backend_key(src.backend));
    assert_eq!(m.elela, "V4.2.23A04");
    assert_eq!(m.elager_ddl, Some(42));
    let rows = |t: &str| m.tables.iter().find(|(n, _)| n.eq_ignore_ascii_case(t)).map(|(_, n)| *n);
    assert_eq!((rows("teil"), rows("lager"), rows("ohne_schluessel")), (Some(3), Some(2), Some(3)));
    let teil = std::fs::read_to_string(local.join("teil.csv")).unwrap();
    assert!(teil.contains("\"Müller \"\"Elektro\"\", GmbH\"") && teil.contains("\\x00ff0a22"), "{teil}");
    let schema = parse_schema(&std::fs::read_to_string(local.join(SCHEMA)).unwrap()).unwrap();
    assert!(schema.iter().any(|(p, s)| *p == Phase::Post && s.to_lowercase().contains("foreign key")), "{schema:#?}");
    assert!(schema.iter().any(|(p, s)| *p == Phase::Post && s.contains("teil_bez_ux")), "{schema:#?}");

    // a second call into the same folder: PostgreSQL overwrites, MariaDB refuses
    match src.backend {
        Backend::Postgres => {
            // outside a transaction (READ COMMITTED): the function locks the tables instead
            let r = src.scalar("SELECT elager_backup(?) AS r", &[Value::Text(server_dir.clone())]).await.unwrap();
            assert!(r.to_text().unwrap().contains("gesichert"));
        }
        _ => {
            let e = Box::pin(call_procedure(&src, &server_dir)).await.unwrap_err();
            let e = explain(e, src.backend, &server_dir).to_string();
            assert!(e.contains("überschreibt keine Dateien"), "{e}");
        }
    }

    // restore into a new, empty database
    let dst = fresh_database(&admin, &url, "elager_bk_dst").await;
    let r = Box::pin(restore(&dst, &local)).await.unwrap();
    assert!(r.checked.is_some());
    let after = snapshot(&dst).await;
    assert_eq!(before.keys().collect::<Vec<_>>(), after.keys().collect::<Vec<_>>());
    for (t, v) in &before {
        assert_eq!(v, &after[t], "table {t}");
    }
    // constraints, sequence/AUTO_INCREMENT and triggers came back
    assert!(dst.execute_raw("INSERT INTO teil (ID, Bezeichnung) VALUES (9, 'Ångström ✓')").await.is_err(), "unique index");
    for d in [&src, &dst] {
        d.execute_raw("INSERT INTO lager (Teil_ID, Fach) VALUES (1, 'neu')").await.unwrap();
    }
    let id = |d: &Db| {
        let d = d.clone();
        async move { d.scalar("SELECT MAX(ID) AS n FROM lager", &[]).await.unwrap().as_i64() }
    };
    assert_eq!(id(&src).await, id(&dst).await, "same next ID");
    assert_eq!(id(&dst).await, Some(4), "after the deleted 3");
    // after the ID check: a failed insert uses up a PostgreSQL sequence value
    assert!(dst.execute_raw("INSERT INTO lager (Teil_ID) VALUES (99)").await.is_err(), "foreign key");
    let audit = |d: &Db| {
        let d = d.clone();
        async move { d.scalar("SELECT COUNT(*) AS n FROM elager_audit", &[]).await.unwrap().as_i64().unwrap() }
    };
    let n = audit(&dst).await;
    assert_eq!(n, before["elager_audit"].len() as i64, "no audit rows from the restore");
    dst.execute_raw("UPDATE teil SET Notiz = 'x' WHERE ID = 3").await.unwrap();
    assert_eq!(audit(&dst).await, n + 1, "stamp/audit trigger restored");
    if dst.backend == Backend::Postgres {
        let public = dst.scalar("SELECT has_function_privilege('public', 'elager_backup(text)', 'EXECUTE') AS p", &[]).await.unwrap();
        assert_eq!(public.as_i64(), Some(0), "EXECUTE for PUBLIC revoked after the restore");
    }
    // never into a database with tables
    assert!(Box::pin(restore(&dst, &local)).await.unwrap_err().to_string().contains("nicht leer"));

    // MariaDB: a line longer than max_allowed_packet (HEX doubles a blob) stops the
    // backup with table and row, before that table's file is written, instead of
    // a line with missing fields. aaa_gross is the first table, so the check runs
    // before the "file exists" of the earlier backup in the same folder.
    if src.backend == Backend::MySql {
        let max = src.scalar("SELECT CAST(@@max_allowed_packet AS SIGNED) AS m", &[]).await.unwrap().as_i64().unwrap();
        if max <= 64 << 20 {
            src.execute_raw("CREATE TABLE aaa_gross (ID INTEGER NOT NULL PRIMARY KEY, b LONGBLOB)").await.unwrap();
            src.execute_raw(&format!("INSERT INTO aaa_gross VALUES (7, REPEAT(X'AB', {}))", max / 2 + 1)).await.unwrap();
            let e = format!("{:#}", explain(Box::pin(call_procedure(&src, &server_dir)).await.unwrap_err(), src.backend, &server_dir));
            assert!(e.contains("aaa_gross") && e.contains("Zeile 7") && e.contains("max_allowed_packet"), "{e}");
            src.execute_raw("DROP TABLE aaa_gross").await.unwrap();
        } else {
            eprintln!("max_allowed_packet = {max}: Test der überlangen Zeile übersprungen");
        }
    }

    // uninstall removes the procedure
    for s in ddl_backup::uninstall_statements(src.backend) {
        src.execute_raw(&s).await.unwrap();
    }
    let left = match src.backend {
        Backend::Postgres => src.scalar("SELECT COUNT(*) AS n FROM pg_proc WHERE proname = 'elager_backup'", &[]).await.unwrap(),
        _ => src
            .scalar("SELECT COUNT(*) AS n FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = DATABASE() AND ROUTINE_NAME = 'elager_backup'", &[])
            .await
            .unwrap(),
    };
    assert_eq!(left.as_i64(), Some(0));
    let e = explain(Box::pin(call_procedure(&src, &server_dir)).await.unwrap_err(), src.backend, &server_dir).to_string();
    assert!(e.contains("fehlt"), "{e}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_postgres() {
    let Some(url) = std::env::var("ELAGER_TEST_SALES_PG_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(std::env::var_os("ELAGER_TEST_SALES_REQUIRED").is_none(), "ELAGER_TEST_SALES_PG_URL fehlt, ELAGER_TEST_SALES_REQUIRED ist gesetzt");
        return;
    };
    Box::pin(server_suite(url)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_mysql() {
    let Some(url) = std::env::var("ELAGER_TEST_SALES_MYSQL_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(std::env::var_os("ELAGER_TEST_SALES_REQUIRED").is_none(), "ELAGER_TEST_SALES_MYSQL_URL fehlt, ELAGER_TEST_SALES_REQUIRED ist gesetzt");
        return;
    };
    Box::pin(server_suite(url)).await;
}
