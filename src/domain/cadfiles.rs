// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! CAD files linked directly to a variant (STEP, SolidCraft, GLB …).
//!
//! EleLa has no field for them, so they live in the ElagER extension table
//! `elager_cad` (extension v2, with `path_hash` since v3, see `db::ddl`), keyed by the variant's IDGUID.
//! Time stamp, user and audit entries are maintained by the table's triggers.

use super::{conflict, invalid, not_found, Actor};
use crate::db::{crud, Db, RowExt, Value};
use crate::files::{FileAccess, Placeholders};
use anyhow::Result;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

pub const TABLE: &str = "elager_cad";
const MAX_PATH: usize = 500;
const MAX_NOTE: usize = 255;

/// Version of the ElagER extension that brings `elager_cad`.
pub const MIN_DDL_VERSION: i64 = 3;

async fn missing_table(db: &Db) -> anyhow::Error {
    if db.schema().await.elager_ddl_version.is_none() {
        conflict("CAD-Dateien an Varianten brauchen die ElagER-Erweiterung in der Datenbank; sie ist nicht installiert – bitte an den Administrator wenden")
    } else {
        conflict("CAD-Dateien an Varianten sind noch nicht eingerichtet: die Tabelle elager_cad wird beim nächsten Start des ElagER-Servers (ohne --readonly) angelegt")
    }
}

/// The database refused a second identical link (unique index), e.g. two clients at once.
fn is_unique_violation(e: &anyhow::Error) -> bool {
    let m = format!("{e:#}").to_lowercase();
    m.contains("unique") || m.contains("duplicate")
}

/// One linked file with its state on this server.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CadFile {
    pub id: i64,
    pub path: String,
    /// step, sc, glb, stl, obj, wrl, fcstd, f3d, other
    pub kind: String,
    pub bemerkung: Option<String>,
    pub ts: Option<String>,
    pub username: Option<String>,
    /// the file exists (path translated like all EleLa paths)
    pub exists: bool,
    /// inside the released document folders (`--doc-root`)
    pub allowed: bool,
    /// the 3D viewer can show it (mesh, STEP or SolidCraft design)
    pub viewable: bool,
}

/// File kind by extension.
pub fn kind_of(path: &str) -> &'static str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
    match name.rsplit_once('.').map(|(_, e)| e).unwrap_or("") {
        "step" | "stp" => "step",
        "sc" => "sc",
        "glb" => "glb",
        "stl" => "stl",
        "obj" => "obj",
        "wrl" | "vrml" => "wrl",
        "fcstd" => "fcstd",
        "f3d" => "f3d",
        _ => "other",
    }
}

/// Normalises a path as entered: trimmed, without surrounding quotes; a `file://`
/// URL becomes a path (percent-decoded, `file:///C:/x` → `C:/x`).
/// Key of a path for the uniqueness per variant, the same on every database:
/// Windows paths (drive letter, UNC, backslash, EleLa placeholder `($…)`) compare
/// without case and with either slash, other paths exactly.
pub fn path_key(path: &str) -> String {
    let b = path.as_bytes();
    let windows = (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || path.contains('\\') || path.starts_with("//") || path.starts_with("($");
    if windows {
        path.replace('\\', "/").to_lowercase()
    } else {
        path.to_string()
    }
}

/// `elager_cad.path_hash`: SHA-256 (hex) of [`path_key`].
pub fn path_hash(path: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(path_key(path).as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn normalize(path: &str) -> String {
    let s = path.trim().trim_matches('"').trim();
    let Some(url) = s.strip_prefix("file://") else { return s.to_string() };
    let p = percent_encoding::percent_decode_str(url).decode_utf8_lossy().into_owned();
    // `file://localhost/x` → `/x`
    let p = p.strip_prefix("localhost").map(str::to_string).unwrap_or(p);
    let b = p.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        return p[1..].to_string();
    }
    p
}

/// UNC path (`\\server\share`, `//server/share`) after translation.
fn is_unc(p: &Path) -> bool {
    let s = p.to_string_lossy();
    s.starts_with("\\\\") || s.starts_with("//")
}

/// State of a file on this server: (exists, allowed, viewable). Existence is only
/// reported inside the released document folders, so the listing cannot probe
/// arbitrary paths; a UNC path not mapped by `--path-map` is not touched at all
/// (no network access on every display) unless a document root is itself UNC.
pub fn file_state(fa: &FileAccess, ph: &Placeholders, raw: &str) -> (bool, bool, bool) {
    let Some(t) = fa.translate(raw, ph) else { return (false, false, false) };
    // canonical roots: Windows `\\?\UNC\server\…` (`\\?\C:\…` is local), Unix `//server/…`
    let unc_root = |r: &std::path::PathBuf| {
        let r = r.to_string_lossy();
        r.starts_with("\\\\?\\UNC\\") || r.starts_with("//")
    };
    if is_unc(&t) && !fa.roots.iter().any(unc_root) {
        return (false, false, false);
    }
    match fa.resolve(raw, ph) {
        Some(c) => {
            let exists = c.is_file();
            let viewable = exists && (kind_of(&c.to_string_lossy()) == "sc" || crate::files::mesh_for(fa, &c).is_some());
            (exists, true, viewable)
        }
        None => (false, false, false),
    }
}

/// Same for an already local path (3D models found through footprints).
pub fn local_state(fa: &FileAccess, p: &Path) -> (bool, bool) {
    match std::fs::canonicalize(p) {
        Ok(c) if c.is_file() && fa.allowed(&c) => (true, crate::files::mesh_for(fa, &c).is_some()),
        _ => (false, false),
    }
}

/// Extension v3 is installed (version recorded and the table exists; v2 lacks
/// `path_hash` and waits for the upgrade by `serve`). A table
/// without the version may still be under construction by a concurrent upgrade.
pub async fn available(db: &Db) -> bool {
    let s = db.schema().await;
    s.elager_ddl_version.is_some_and(|v| v >= MIN_DDL_VERSION) && s.has_table(TABLE)
}

/// Stored rows (without file checks) per variant GUID.
pub async fn rows_by_guid(db: &Db, guids: &[String]) -> Result<HashMap<String, Vec<crate::db::Row>>> {
    let mut out: HashMap<String, Vec<crate::db::Row>> = HashMap::new();
    if guids.is_empty() || !available(db).await {
        return Ok(out);
    }
    let marks = vec!["?"; guids.len()].join(", ");
    let params: Vec<Value> = guids.iter().map(|g| Value::Text(g.clone())).collect();
    let rows = db
        .query(&format!("SELECT * FROM elager_cad WHERE variante_guid IN ({marks}) ORDER BY path"), &params)
        .await?;
    for r in rows {
        if let Some(g) = r.text("variante_guid") {
            out.entry(g).or_default().push(r);
        }
    }
    Ok(out)
}

/// Turns stored rows into [`CadFile`]s (file system checks; call off the async workers).
pub fn with_state(fa: &FileAccess, ph: &Placeholders, rows: &[crate::db::Row]) -> Vec<CadFile> {
    rows.iter()
        .map(|r| {
            let path = r.text("path").unwrap_or_default();
            let (exists, allowed, viewable) = file_state(fa, ph, &path);
            CadFile {
                id: r.int("id").unwrap_or_default(),
                kind: r.text("kind").unwrap_or_else(|| kind_of(&path).to_string()),
                bemerkung: r.text("bemerkung"),
                ts: r.get("ts").and_then(Value::to_text),
                username: r.text("username"),
                path,
                exists,
                allowed,
                viewable,
            }
        })
        .collect()
}

/// Files of the given variants (by GUID), checked against the file system.
pub async fn files_by_guid(db: &Db, fa: &FileAccess, guids: &[String]) -> Result<HashMap<String, Vec<CadFile>>> {
    let rows = rows_by_guid(db, guids).await?;
    if rows.is_empty() {
        return Ok(HashMap::new());
    }
    let ph = super::projects::placeholders(db).await?;
    let fa = fa.clone();
    Ok(tokio::task::spawn_blocking(move || rows.into_iter().map(|(g, r)| (g, with_state(&fa, &ph, &r))).collect()).await?)
}

/// Links a file to variant `variant_id`. Returns the new row's ID.
pub async fn link(db: &Db, actor: &Actor, variant_id: i64, path: &str, bemerkung: Option<&str>) -> Result<i64> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet (--readonly) – CAD-Dateien können nicht zugeordnet werden"));
    }
    if !available(db).await {
        return Err(missing_table(db).await);
    }
    let path = normalize(path);
    if path.is_empty() {
        return Err(invalid("Pfad der CAD-Datei fehlt"));
    }
    if path.chars().count() > MAX_PATH {
        return Err(invalid(format!("Pfad ist zu lang (höchstens {MAX_PATH} Zeichen)")));
    }
    let note = bemerkung.map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(MAX_NOTE).collect::<String>());
    let mut tx = db.begin(&actor.user).await?;
    // Locked, not just read (lock order, see Db::begin_stock): `delete_variant`
    // and `delete_part` lock the variant before dropping its links, so a link
    // either commits first and is removed with the variant, or waits and finds
    // the variant gone. A share lock would not do: it is compatible with their
    // `FOR NO KEY UPDATE`, and the link would be left without its variant.
    let guid = crud::lock_row(&mut tx, "bauteilvariante", variant_id)
        .await?
        .ok_or_else(|| not_found(format!("Variante #{variant_id} nicht gefunden")))?
        .text("idguid")
        .filter(|g| !g.trim().is_empty())
        .ok_or_else(|| conflict(format!("Variante #{variant_id} hat keine IDGUID – CAD-Dateien lassen sich nicht zuordnen")))?;
    let hash = path_hash(&path);
    let key = [Value::Text(guid.clone()), Value::Text(hash.clone())];
    let dup = tx.scalar("SELECT ID FROM elager_cad WHERE variante_guid = ? AND path_hash = ?", &key).await?;
    if dup.as_i64().is_some() {
        return Err(conflict(format!("Die Datei {path} ist dieser Variante bereits zugeordnet")));
    }
    let ins = tx
        .execute(
            "INSERT INTO elager_cad (variante_guid, path, path_hash, kind, bemerkung) VALUES (?, ?, ?, ?, ?)",
            &[
                Value::Text(guid),
                Value::Text(path.clone()),
                Value::Text(hash),
                Value::Text(kind_of(&path).into()),
                note.map(Value::Text).unwrap_or(Value::Null),
            ],
        )
        .await;
    match ins {
        Err(e) if is_unique_violation(&e) => return Err(conflict(format!("Die Datei {path} ist dieser Variante bereits zugeordnet"))),
        r => r?,
    };
    let id = tx
        .scalar("SELECT ID FROM elager_cad WHERE variante_guid = ? AND path_hash = ?", &key)
        .await?
        .as_i64()
        .ok_or_else(|| anyhow::anyhow!("CAD-Datei wurde nicht gespeichert"))?;
    tx.commit().await?;
    Ok(id)
}

/// Removes a link (the file itself stays).
pub async fn unlink(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet (--readonly) – CAD-Dateien können nicht entfernt werden"));
    }
    if !available(db).await {
        return Err(missing_table(db).await);
    }
    let mut tx = db.begin(&actor.user).await?;
    let n = tx.execute("DELETE FROM elager_cad WHERE ID = ?", &[Value::Int(id)]).await?.rows_affected;
    if n == 0 {
        return Err(not_found(format!("CAD-Zuordnung #{id} nicht gefunden")));
    }
    tx.commit().await?;
    Ok(())
}

/// Inside a variant/part deletion: drops the links of the variants matched by
/// `where_sql` (on `bauteilvariante`).
pub async fn delete_for_variants(tx: &mut crate::db::Tx, where_sql: &str, params: &[Value]) -> Result<()> {
    if tx.schema.has_table(TABLE) {
        tx.execute(
            &format!("DELETE FROM elager_cad WHERE variante_guid IN (SELECT IDGUID FROM bauteilvariante WHERE {where_sql})"),
            params,
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::db::{ConnectOptions, Db};

    const ELELA_SCHEMA: &str = include_str!("../../reference/elela_v4_schema_sqlite.sql");

    /// Fresh EleLa SQLite database in `dir` (no extension installed).
    pub async fn elela_db(dir: &Path) -> (Db, String) {
        let url = format!("sqlite://{}", dir.join("t.sq3").display());
        let db = Db::connect(ConnectOptions { url: url.clone(), readonly: false, create: true }).await.unwrap();
        db.execute_raw(ELELA_SCHEMA).await.unwrap();
        db.reload_schema().await.unwrap();
        (db, url)
    }

    /// Installs extension v1 as it was before this version (triggers + audit, no elager_cad).
    async fn install_v1(db: &Db) {
        let tables = crate::db::ddl::stamped_tables(&*db.schema().await);
        crate::db::ddl::run(db, &crate::db::ddl::base_statements(db.backend, &tables)).await.unwrap();
        db.reload_schema().await.unwrap();
        assert_eq!(db.schema().await.elager_ddl_version, Some(1));
        assert!(!db.schema().await.has_table(TABLE));
    }

    async fn part_with_variant(db: &Db) -> (i64, i64) {
        let a = Actor::new("tester");
        let mut tx = db.begin(&a.user).await.unwrap();
        tx.execute("INSERT INTO tree_typ (ID, Bezeichnung) VALUES (1, 'Typ')", &[]).await.unwrap();
        tx.execute("INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (1, 1, 'Buchse')", &[]).await.unwrap();
        tx.execute("INSERT INTO bauteilvariante (ID, Bauteil_ID, Bezeichnung) VALUES (7, 1, 'ohne Gehäuse')", &[]).await.unwrap();
        tx.commit().await.unwrap();
        (1, 7)
    }

    #[tokio::test]
    async fn upgrade_link_list_delete() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = elela_db(dir.path()).await;
        install_v1(&db).await;

        // v1 → v3 creates the table, twice is harmless (also the statements themselves)
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(1));
        assert_eq!(db.schema().await.elager_ddl_version, Some(crate::db::ddl::DDL_VERSION));
        assert!(db.schema().await.has_table(TABLE));
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), None);
        let v = crate::db::ddl::DDL_VERSION;
        assert_eq!(db.locked_ddl(99, &crate::db::ddl::upgrade_statements(db.backend)).await.unwrap(), Some(v));
        db.execute_raw(&format!("UPDATE elager_meta SET val = {v} WHERE name = 'ddl_version'")).await.unwrap();
        db.reload_schema().await.unwrap();

        let (part, var) = part_with_variant(&db).await;
        let docs = dir.path().join("docs");
        std::fs::create_dir(&docs).unwrap();
        let step = docs.join("Buchse.step");
        std::fs::write(&step, "ISO-10303-21;").unwrap();
        let wrl = docs.join("Buchse.wrl");
        std::fs::write(&wrl, "#VRML").unwrap();
        let a = Actor::new("tester");
        let id = link(&db, &a, var, &format!(" \"{}\" ", step.display()), Some("Gehäuse")).await.unwrap();
        link(&db, &a, var, &wrl.display().to_string(), None).await.unwrap();
        link(&db, &a, var, "/nirgends/fehlt.sc", None).await.unwrap();
        let e = link(&db, &a, var, &step.display().to_string(), None).await.unwrap_err();
        assert!(e.to_string().contains("bereits zugeordnet"), "{e}");
        // Windows paths compare without case and slash direction, on every database
        link(&db, &a, var, "C:\\X\\a.step", None).await.unwrap();
        assert!(link(&db, &a, var, "c:/x/A.STEP", None).await.unwrap_err().to_string().contains("bereits"));
        unlink(&db, &a, db.scalar("SELECT ID FROM elager_cad WHERE path = 'C:\\X\\a.step'", &[]).await.unwrap().as_i64().unwrap())
            .await
            .unwrap();
        assert!(link(&db, &a, var, "  ", None).await.is_err());
        assert!(link(&db, &a, 999, "/x.step", None).await.unwrap_err().to_string().contains("nicht gefunden"));

        // triggers stamped time and user, and wrote the audit
        let r = db.query_one("SELECT * FROM elager_cad WHERE ID = ?", &[Value::Int(id)]).await.unwrap().unwrap();
        assert_eq!(r.text("username").as_deref(), Some("tester"));
        assert!(r.get("ts").and_then(Value::to_text).is_some());
        assert_eq!(r.text("kind").as_deref(), Some("step"));
        let n = db.scalar("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_cad' AND op = 'I' AND username = 'tester'", &[]).await.unwrap();
        assert_eq!(n.as_i64(), Some(4));

        // listing in the CAD data of the part
        let fa = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap();
        let cad = crate::domain::ecad::part_cad(&db, &fa, part, false).await.unwrap();
        let files = &cad.variants[0].files;
        assert!(cad.files_available);
        assert_eq!(files.len(), 3);
        let by = |k: &str| files.iter().find(|f| f.kind == k).unwrap().clone();
        let (s, w, m) = (by("step"), by("wrl"), by("sc"));
        assert!(s.exists && s.allowed && s.viewable);
        assert_eq!(s.bemerkung.as_deref(), Some("Gehäuse"));
        assert!(w.exists && w.allowed && !w.viewable, "VRML without mesh next to it");
        assert!(!m.exists && !m.allowed && !m.viewable);

        // unlink
        unlink(&db, &a, m.id).await.unwrap();
        assert!(unlink(&db, &a, m.id).await.is_err());
        let n = db.scalar("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_cad' AND op = 'D'", &[]).await.unwrap();
        assert_eq!(n.as_i64(), Some(2));

        // deleting the variant removes its links
        crate::domain::parts::delete_variant(&db, &a, var).await.unwrap();
        let n = db.scalar("SELECT COUNT(*) FROM elager_cad", &[]).await.unwrap();
        assert_eq!(n.as_i64(), Some(0));
    }

    #[tokio::test]
    async fn part_delete_removes_links() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = elela_db(dir.path()).await;
        crate::db::ddl::install(&db).await.unwrap();
        assert_eq!(db.schema().await.elager_ddl_version, Some(crate::db::ddl::DDL_VERSION));
        let (part, var) = part_with_variant(&db).await;
        let a = Actor::new("tester");
        link(&db, &a, var, "/x/a.step", None).await.unwrap();
        crate::domain::parts::delete_part(&db, &a, part).await.unwrap();
        assert_eq!(db.scalar("SELECT COUNT(*) FROM elager_cad", &[]).await.unwrap().as_i64(), Some(0));
    }

    #[tokio::test]
    async fn readonly_and_missing_table() {
        let dir = tempfile::tempdir().unwrap();
        let (db, url) = elela_db(dir.path()).await;
        install_v1(&db).await;
        let (part, var) = part_with_variant(&db).await;
        let a = Actor::new("tester");
        // v1 without upgrade: no files, writes refused with a German hint
        let e = link(&db, &a, var, "/x/a.step", None).await.unwrap_err();
        assert!(e.to_string().contains("elager_cad"), "{e}");
        let cad = crate::domain::ecad::part_cad(&db, &FileAccess::default(), part, false).await.unwrap();
        assert!(!cad.files_available && cad.variants[0].files.is_empty());
        drop(db);

        // read-only: no DDL, no writes
        let ro = Db::connect(ConnectOptions { url, readonly: true, create: false }).await.unwrap();
        assert_eq!(crate::db::ddl::upgrade(&ro).await.unwrap(), None);
        assert!(!ro.schema().await.has_table(TABLE));
        let e = link(&ro, &a, var, "/x/a.step", None).await.unwrap_err();
        assert!(e.to_string().contains("schreibgeschützt"), "{e}");
        assert!(unlink(&ro, &a, 1).await.unwrap_err().to_string().contains("schreibgeschützt"));
    }

    /// A v2 database (table unique by path, no path_hash, EleLa-deleted variant left
    /// links behind) is raised to v3: hashes filled, case duplicates of Windows paths
    /// merged, orphans removed, and a variant deleted by another program loses its links.
    #[tokio::test]
    async fn upgrade_v2_to_v3_and_cleanup_trigger() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = elela_db(dir.path()).await;
        install_v1(&db).await;
        let (_, var) = part_with_variant(&db).await;
        let guid = db.scalar("SELECT IDGUID FROM bauteilvariante WHERE ID = ?", &[Value::Int(var)]).await.unwrap().to_text().unwrap();
        // v2 as shipped before: unique (variante_guid, path), no path_hash
        db.execute_raw(
            "CREATE TABLE elager_cad (ID INTEGER NOT NULL PRIMARY KEY, variante_guid VARCHAR(38) NOT NULL, \
             path VARCHAR(500) NOT NULL, kind VARCHAR(20), bemerkung VARCHAR(255), ts DATETIME, username VARCHAR(100)); \
             CREATE UNIQUE INDEX elager_cad_UX ON elager_cad(variante_guid, path); \
             UPDATE elager_meta SET val = 2 WHERE name = 'ddl_version'",
        )
        .await
        .unwrap();
        for (g, p) in [(guid.as_str(), "/a/b.step"), (guid.as_str(), "C:\\X\\a.step"), (guid.as_str(), "c:/x/A.STEP"), ("{GONE}", "/x.sc")] {
            db.execute_raw(&format!("INSERT INTO elager_cad (variante_guid, path, ts) VALUES ('{g}', '{p}', '2020-01-01 00:00:00.000')"))
                .await
                .unwrap();
        }
        db.reload_schema().await.unwrap();
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(2));
        assert_eq!(db.schema().await.elager_ddl_version, Some(crate::db::ddl::DDL_VERSION));
        let rows = db.query("SELECT * FROM elager_cad ORDER BY ID", &[]).await.unwrap();
        let paths: Vec<_> = rows.iter().map(|r| r.text("path").unwrap()).collect();
        assert_eq!(paths, ["/a/b.step", "C:\\X\\a.step"], "case duplicate and orphan removed");
        assert!(rows.iter().all(|r| r.text("path_hash") == Some(path_hash(&r.text("path").unwrap()))));
        // the migration neither stamped nor audited the existing rows
        assert!(rows.iter().all(|r| r.get("ts").and_then(Value::to_text).is_some_and(|t| t.starts_with("2020"))));
        // a link far longer than 191 characters next to one with the same prefix
        let a = Actor::new("tester");
        let long = format!("/{}/Gehaeuse_v", "x".repeat(300));
        link(&db, &a, var, &format!("{long}1.step"), None).await.unwrap();
        link(&db, &a, var, &format!("{long}2.step"), None).await.unwrap();
        // EleLa (no ElagER code involved) deletes the variant: the trigger drops its links
        db.execute_raw(&format!("DELETE FROM bauteilvariante WHERE ID = {var}")).await.unwrap();
        assert_eq!(db.scalar("SELECT COUNT(*) FROM elager_cad", &[]).await.unwrap().as_i64(), Some(0));
    }

    #[test]
    fn path_keys() {
        assert_eq!(path_key("C:\\X\\A.step"), "c:/x/a.step");
        assert_eq!(path_key("\\\\srv\\Share\\B.STEP"), "//srv/share/b.step");
        assert_eq!(path_key("($P)\\Teil.sc"), "($p)/teil.sc");
        assert_eq!(path_key("/home/A.step"), "/home/A.step", "POSIX paths keep their case");
        assert_eq!(path_hash("C:/x/a.step"), path_hash("c:\\X\\A.STEP"));
        assert_ne!(path_hash("/a/A.step"), path_hash("/a/a.step"));
        assert_eq!(path_hash("").len(), 64);
    }

    #[test]
    fn kinds_and_normalising() {
        assert_eq!(kind_of("/a/B.STEP"), "step");
        assert_eq!(kind_of("C:\\x\\y.stp"), "step");
        assert_eq!(kind_of("g.sc"), "sc");
        assert_eq!(kind_of("g.FCStd"), "fcstd");
        assert_eq!(kind_of("a.dir/noext"), "other");
        assert_eq!(normalize("  \"file:///a/b.step\" "), "/a/b.step");
        assert_eq!(normalize("file:///C:/x/Mein%20Teil.step"), "C:/x/Mein Teil.step");
        assert_eq!(normalize("file://localhost/a%25b.sc"), "/a%b.sc");
        assert_eq!(normalize("/plain/50%20.sc"), "/plain/50%20.sc");
    }

    #[test]
    fn ddl_for_all_dialects() {
        use crate::db::Backend;
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = crate::db::ddl::upgrade_statements(b).join(";\n");
            assert!(s.contains("CREATE TABLE IF NOT EXISTS elager_cad"), "{b:?}");
            assert!(s.contains("variante_guid VARCHAR(38) NOT NULL"), "{b:?}");
            assert!(s.contains(&format!("'ddl_version', {}", crate::db::ddl::DDL_VERSION)), "{b:?}");
            assert!(s.contains("path_hash VARCHAR(64)") && s.contains("(variante_guid, path_hash)"), "{b:?}");
            assert!(s.contains("elager_cad_cleanup AFTER DELETE ON bauteilvariante"), "{b:?}");
            assert!(s.contains("rid bigint") || b != Backend::Postgres);
            assert!(s.contains("INSERT INTO elager_audit"), "{b:?}");
            let all = crate::db::ddl::install_statements(b, &["bauteil".to_string()]).join(";\n");
            assert!(all.contains("elager_cad"), "{b:?}");
            let un = crate::db::ddl::uninstall_statements(b, &["bauteil".to_string()], true).join(";\n");
            assert!(un.contains("elager_cad") && !un.contains("DROP TABLE IF EXISTS elager_cad"), "{b:?}");
            assert!(un.contains("elager_cad_cleanup"), "{b:?}");
            if b == Backend::Postgres {
                assert!(!s.contains(crate::db::ddl::TRY), "no failing statement inside a PostgreSQL transaction");
            }
            assert!(!s.contains("CREATE INDEX IF NOT EXISTS elager_cad_var"), "{b:?}: unique index suffices");
            // base (v1) ends with version 1, the upgrade sets the current one
            let base = crate::db::ddl::base_statements(b, &["bauteil".to_string()]).join(";\n");
            assert!(base.contains("'ddl_version', 1,") && !base.contains("elager_cad"), "{b:?}");
        }
        let my = crate::db::ddl::upgrade_statements(crate::db::Backend::MySql).join(";\n");
        assert!(!my.contains("path(191)") && my.contains("DEFAULT CHARSET=utf8mb4"), "unique by hash, not a path prefix");
    }

    /// Inserts a type and updates it through crud; returns (AendDatum, IDGUID, IDGUIDT) after
    /// insert and AendDatum after the update.
    async fn crud_round(db: &Db) -> (Option<String>, Option<String>, Option<f64>, Option<String>) {
        let mut tx = db.begin("tester").await.unwrap();
        let id = crud::insert(&mut tx, "tree_typ", &crate::data! {"bezeichnung" => "Crud-Test"}).await.unwrap();
        tx.commit().await.unwrap();
        let r = db.query_one("SELECT * FROM tree_typ WHERE ID = ?", &[Value::Int(id)]).await.unwrap().unwrap();
        let first = r.get("aenddatum").and_then(Value::to_text);
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        let mut tx = db.begin("tester").await.unwrap();
        crud::update(&mut tx, "tree_typ", id, &crate::data! {"bezeichnung" => "Crud-Test 2"}).await.unwrap();
        tx.commit().await.unwrap();
        let r2 = db.query_one("SELECT * FROM tree_typ WHERE ID = ?", &[Value::Int(id)]).await.unwrap().unwrap();
        let mut tx = db.begin("tester").await.unwrap();
        crud::delete(&mut tx, "tree_typ", id).await.unwrap();
        tx.commit().await.unwrap();
        (first, r.text("idguid"), r.get("idguidt").and_then(Value::as_f64), r2.get("aenddatum").and_then(Value::to_text))
    }

    #[tokio::test]
    async fn crud_stamps_maintenance_fields() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = elela_db(dir.path()).await;
        // without extension: the application stamps
        let (a, g, t, u) = crud_round(&db).await;
        assert!(a.is_some() && g.is_some() && t.is_some() && u.is_some() && u != a);
        // with extension: IDGUID from the trigger, the change time from ElagER
        crate::db::ddl::install(&db).await.unwrap();
        let (a, g, t, u) = crud_round(&db).await;
        assert!(a.is_some(), "AendDatum set on INSERT");
        assert!(g.is_some_and(|g| g.starts_with('{') && g.len() == 38), "IDGUID from the trigger");
        assert!(t.is_some(), "IDGUIDT set on INSERT");
        assert!(u.is_some() && u != a, "UPDATE renews AendDatum: {a:?} → {u:?}");
        // a row written by another program (no stamp) is still completed by the trigger
        db.execute_raw("INSERT INTO tree_typ (Bezeichnung) VALUES ('Fremd')").await.unwrap();
        let r = db.query_one("SELECT * FROM tree_typ WHERE Bezeichnung = 'Fremd'", &[]).await.unwrap().unwrap();
        assert!(r.text("aenddatum").is_some() && r.text("idguid").is_some() && r.float("idguidt").is_some(), "{r:?}");
    }

    /// The database server's clock does not stamp ElagER's rows: a trigger that
    /// fills a wrong time (a server clock in 2020, as seen on a PDC) is not used,
    /// AendDatum and IDGUIDT come from ElagER's clock like `Datum` of a booking.
    #[tokio::test]
    async fn change_time_from_the_application_clock() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = elela_db(dir.path()).await;
        crate::db::ddl::install(&db).await.unwrap();
        // the extension's triggers, but with a database clock stuck in 2020
        let wrong = "'2020-06-22 15:49:34.961'";
        // one batch on one connection of the pool (drop and create must not be split)
        db.execute_raw(&format!(
            "DROP TRIGGER IF EXISTS elager_tree_typ_ai; DROP TRIGGER IF EXISTS elager_tree_typ_au; \
             CREATE TRIGGER elager_tree_typ_ai AFTER INSERT ON tree_typ BEGIN \
             UPDATE tree_typ SET AendDatum = COALESCE(NEW.AendDatum, {wrong}), IDGUIDT = COALESCE(NEW.IDGUIDT, 44004.659), \
               IDGUID = COALESCE(NEW.IDGUID, '{{00000000-0000-4000-8000-000000000000}}') \
             WHERE ID = NEW.ID AND (NEW.AendDatum IS NULL OR NEW.IDGUID IS NULL OR NEW.IDGUIDT IS NULL); END; \
             CREATE TRIGGER elager_tree_typ_au AFTER UPDATE ON tree_typ WHEN NOT (OLD.IDGUID IS NULL AND NEW.IDGUID IS NOT NULL) BEGIN \
             UPDATE tree_typ SET AendDatum = {wrong}, IDGUIDT = 44004.659 WHERE ID = NEW.ID AND NEW.AendDatum IS OLD.AendDatum; END;"
        ))
        .await
        .unwrap();
        db.reload_schema().await.unwrap();
        assert!(db.schema().await.table("tree_typ").unwrap().stamped);
        let close_to_now = |a: &Option<String>, t: Option<f64>| {
            let a = a.as_deref().and_then(crate::db::value::parse_datetime).expect("AendDatum");
            let age = (crate::db::value::now() - a).num_seconds().abs();
            assert!(age < 60, "AendDatum from ElagER's clock, not the database's: {a}");
            let t = t.expect("IDGUIDT");
            assert!((t - crate::db::value::delphi_datetime(a)).abs() < 1e-6, "IDGUIDT matches AendDatum: {t} / {a}");
        };
        let (a, _, t, u) = crud_round(&db).await;
        close_to_now(&a, t);
        let u = u.as_deref().and_then(crate::db::value::parse_datetime).expect("AendDatum after update");
        assert!((crate::db::value::now() - u).num_seconds().abs() < 60, "update stamped by ElagER: {u}");
    }

    /// Stamping is decided per table: a table without the ElagER trigger (added by a
    /// later EleLa update, or after `db uninstall`) is stamped by the application.
    #[tokio::test]
    async fn stamping_per_table() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = elela_db(dir.path()).await;
        crate::db::ddl::install(&db).await.unwrap();
        db.execute_raw(
            "CREATE TABLE neu_tab (ID INTEGER NOT NULL PRIMARY KEY, Bezeichnung VARCHAR(50), \
             AendDatum DATETIME, IDGUID CHAR(38), IDGUIDT DOUBLE)",
        )
        .await
        .unwrap();
        db.reload_schema().await.unwrap();
        {
            let s = db.schema().await;
            assert!(s.table("tree_typ").unwrap().stamped, "installed trigger is seen");
            assert!(!s.table("neu_tab").unwrap().stamped, "new table has none");
        }
        let mut tx = db.begin("tester").await.unwrap();
        let id = crud::insert(&mut tx, "neu_tab", &crate::data! {"bezeichnung" => "x"}).await.unwrap();
        tx.commit().await.unwrap();
        let r = db.query_one("SELECT * FROM neu_tab WHERE ID = ?", &[Value::Int(id)]).await.unwrap().unwrap();
        assert!(r.text("idguid").is_some_and(|g| g.len() == 38), "application stamps IDGUID");
        assert!(r.get("aenddatum").and_then(Value::to_text).is_some() && r.get("idguidt").and_then(Value::as_f64).is_some());
        // after uninstall every table is stamped by the application again
        crate::db::ddl::uninstall(&db, false).await.unwrap();
        assert!(!db.schema().await.table("tree_typ").unwrap().stamped);
        let (a, g, t, _) = crud_round(&db).await;
        assert!(a.is_some() && g.is_some() && t.is_some());
    }

    /// Against a disposable PostgreSQL (`ELAGER_TEST_PG=postgres://…`), skipped otherwise:
    /// concurrent v1 → v2 upgrades and trigger-maintained fields through crud.
    #[tokio::test]
    async fn postgres_upgrade_and_triggers() {
        let Ok(url) = std::env::var("ELAGER_TEST_PG") else { return };
        let open = || Db::connect(ConnectOptions { url: url.clone(), readonly: false, create: false });
        let db = open().await.unwrap();
        assert!(db.schema().await.elager_ddl_version.is_some(), "test database needs the extension");
        // back to v1 without elager_cad
        db.execute_raw("DROP TABLE IF EXISTS elager_cad").await.unwrap();
        db.execute_raw("DROP FUNCTION IF EXISTS elager_cad_stamp() CASCADE").await.unwrap();
        db.execute_raw("DROP FUNCTION IF EXISTS elager_cad_audit_fn() CASCADE").await.unwrap();
        db.execute_raw("UPDATE elager_meta SET val = 1 WHERE name = 'ddl_version'").await.unwrap();
        let mut dbs = Vec::new();
        for _ in 0..4 {
            dbs.push(open().await.unwrap());
        }
        let res = futures_join_all(dbs.iter().map(crate::db::ddl::upgrade).collect()).await;
        let ran = res.iter().filter(|r| matches!(r, Ok(Some(1)))).count();
        assert!(res.iter().all(|r| r.is_ok()), "{:?}", res.iter().filter_map(|r| r.as_ref().err()).map(|e| format!("{e:#}")).collect::<Vec<_>>());
        assert_eq!(ran, 1, "exactly one start upgrades");
        for d in &dbs {
            assert!(available(d).await);
        }
        db.reload_schema().await.unwrap();
        let (a, g, t, u) = crud_round(&db).await;
        assert!(a.is_some() && g.is_some() && t.is_some(), "INSERT trigger");
        assert!(u.is_some() && u != a, "UPDATE trigger renews AendDatum: {a:?} → {u:?}");
        // link round trip on PostgreSQL
        let var = db.scalar("SELECT MIN(ID) FROM bauteilvariante", &[]).await.unwrap().as_i64().unwrap();
        let actor = Actor::new("tester");
        let id = link(&db, &actor, var, "/x/pg-test.step", None).await.unwrap();
        let r = db.query_one("SELECT * FROM elager_cad WHERE ID = ?", &[Value::Int(id)]).await.unwrap().unwrap();
        assert_eq!(r.text("username").as_deref(), Some("tester"));
        assert!(r.get("ts").is_some_and(|v| !matches!(v, Value::Null)));
        assert!(link(&db, &actor, var, "/x/pg-test.step", None).await.unwrap_err().to_string().contains("bereits"));
        unlink(&db, &actor, id).await.unwrap();

        // back to v2 (unique by path, no path_hash) with a case duplicate of a Windows path
        let guid = db.scalar("SELECT idguid FROM bauteilvariante WHERE id = ?", &[Value::Int(var)]).await.unwrap().to_text().unwrap();
        for s in [
            "DROP INDEX IF EXISTS elager_cad_hash_ux",
            "ALTER TABLE elager_cad DROP COLUMN path_hash",
            "ALTER TABLE elager_cad ADD CONSTRAINT elager_cad_ux UNIQUE (variante_guid, path)",
            "DROP TRIGGER IF EXISTS elager_cad_cleanup ON bauteilvariante",
            "UPDATE elager_meta SET val = 2 WHERE name = 'ddl_version'",
        ] {
            db.execute_raw(s).await.unwrap();
        }
        for p in ["C:\\PG\\a.step", "c:/pg/A.STEP"] {
            db.execute_raw(&format!("INSERT INTO elager_cad (variante_guid, path) VALUES ('{guid}', '{p}')")).await.unwrap();
        }
        db.reload_schema().await.unwrap();
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(2));
        let rows = db.query("SELECT * FROM elager_cad WHERE variante_guid = ? AND path ILIKE '%pg%a.step'", &[Value::Text(guid)]).await.unwrap();
        assert_eq!(rows.len(), 1, "case duplicate merged");
        assert_eq!(rows[0].text("path_hash"), Some(path_hash("c:/pg/a.step")));
        let trig = db.scalar("SELECT COUNT(*) FROM pg_trigger WHERE tgname = 'elager_cad_cleanup'", &[]).await.unwrap();
        assert_eq!(trig.as_i64(), Some(1));
        db.execute_raw(&format!("DELETE FROM elager_cad WHERE id = {}", rows[0].int("id").unwrap())).await.unwrap();
    }

    /// Runs futures concurrently (no extra dependency).
    async fn futures_join_all<F: std::future::Future>(fs: Vec<F>) -> Vec<F::Output> {
        let mut set = Vec::new();
        for f in fs {
            set.push(Box::pin(f));
        }
        let mut out: Vec<Option<F::Output>> = set.iter().map(|_| None).collect();
        std::future::poll_fn(|cx| {
            let mut pending = false;
            for (i, f) in set.iter_mut().enumerate() {
                if out[i].is_none() {
                    match f.as_mut().poll(cx) {
                        std::task::Poll::Ready(v) => out[i] = Some(v),
                        std::task::Poll::Pending => pending = true,
                    }
                }
            }
            if pending { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }
        })
        .await;
        out.into_iter().map(Option::unwrap).collect()
    }
}
