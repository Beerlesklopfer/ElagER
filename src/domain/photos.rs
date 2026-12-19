// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Pictures (EleLa table `foto`): store, assign as main picture, delete.
//!
//! EleLa's convention, the same for every owner table: the main picture of a
//! row is its `Foto_ID` and has `ID_ID` NULL; further pictures of that row
//! point to the main picture (`ID_ID` = main picture's `ID`, not the row's).
//! `Tabelle` names the owner kind (EleLa's short names, e.g. `bvari`).
//!
//! Box templates (`elager_kistenart`, ElagER's own table, `Foto_ID` from
//! extension v13) follow the same convention; their pictures carry the table
//! name `elager_kistenart` in `Tabelle`, a name EleLa does not know.

use super::{invalid, not_found, Actor};
use anyhow::Result;
use crate::db::{crud, Db, RowExt, Value};

/// Largest picture accepted (bytes).
pub const MAX_BYTES: usize = 10 * 1024 * 1024;

/// What a picture can belong to: API name, table, `foto.Tabelle`, German label.
pub const KINDS: &[(&str, &str, &str, &str)] = &[
    ("part", "bauteil", "bauteil", "Bauteil"),
    ("variant", "bauteilvariante", "bvari", "Variante"),
    ("package", "gehause", "gehause", "Gehäuse"),
    ("box", "kiste", "kiste", "Kiste"),
    ("address", "adr", "adr", "Adresse"),
    ("project", "projekt", "projekt", "Projekt"),
    ("category", "tree_typ", "tree_Typ", "Kategorie"),
    ("box_kind", "elager_kistenart", "elager_kistenart", "Kistenvorlage"),
];

/// The owner table must have its `Foto_ID` column (box templates only from
/// extension v13 on).
fn check_table(schema: &crate::db::Schema, table: &str, label: &str) -> Result<()> {
    if schema.has_col(table, "foto_id") {
        Ok(())
    } else if table.starts_with("elager_") {
        Err(invalid(format!("Bilder zur {label} brauchen die ElagER-Erweiterung v13 (Spalte {table}.Foto_ID)")))
    } else {
        Err(invalid(format!("Die Tabelle {table} hat keine Spalte Foto_ID")))
    }
}


pub fn kind(name: &str) -> Result<(&'static str, &'static str, &'static str)> {
    KINDS
        .iter()
        .find(|k| k.0 == name)
        .map(|k| (k.1, k.2, k.3))
        .ok_or_else(|| invalid(format!("Unbekannte Art '{name}' (erlaubt: {})", KINDS.iter().map(|k| k.0).collect::<Vec<_>>().join(", "))))
}

/// EleLa's `BildTyp` from the file content. Only formats EleLa can show.
pub fn sniff(b: &[u8]) -> Result<&'static str> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Ok("JPG")
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok("PNG")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Ok("GIF")
    } else if b.starts_with(b"BM") && b.len() > 26 {
        Ok("BMP")
    } else {
        Err(invalid("Kein Bild im Format JPG, PNG, GIF oder BMP (andere Formate kann EleLa nicht anzeigen)"))
    }
}

/// A new picture.
#[derive(Default)]
pub struct NewPhoto {
    pub bytes: Vec<u8>,
    /// Caption (`Bezeichnung`).
    pub name: Option<String>,
    /// Original file name (`BildDatei`).
    pub file: Option<String>,
    /// Make it the main picture; `None` = only if the row has none yet.
    pub main: Option<bool>,
}

/// The `Tabelle` value a picture group is restricted to: only for ElagER's own
/// kinds (`elager_…`). EleLa's own pictures are not filtered: older EleLa data
/// is not known to write `Tabelle` the same way everywhere (e.g. `tree_Typ`,
/// empty values), a filter there could hide existing pictures.
fn scope(tabelle: &str) -> Option<String> {
    let t = tabelle.to_ascii_lowercase();
    t.starts_with("elager_").then_some(t)
}

/// SQL condition (with leading AND) for [`scope`]: a constant, never user input.
fn scope_sql(scope: Option<&str>) -> String {
    match scope {
        Some(t) => format!(" AND LOWER(Tabelle) = '{}'", t.replace('\'', "")),
        None => String::new(),
    }
}

/// Main picture of a row, if any.
fn main_of(row: &crate::db::Row) -> Option<i64> {
    row.int("foto_id").filter(|f| *f > 0)
}

/// Makes `new` the head of the picture group of `old` (EleLa: further
/// pictures point to the main picture): `old` and its other pictures then
/// point to `new`, `new` itself to nothing.
pub(crate) async fn rehang(tx: &mut crate::db::Tx, old: Option<i64>, new: i64) -> Result<()> {
    rehang_in(tx, old, new, None).await
}

/// [`rehang`] limited to the pictures of one ElagER kind ([`scope`]).
async fn rehang_in(tx: &mut crate::db::Tx, old: Option<i64>, new: i64, only: Option<&str>) -> Result<()> {
    if let Some(old) = old.filter(|o| *o != new) {
        let ids: Vec<i64> = tx
            .query(
                &format!("SELECT ID FROM foto WHERE (ID_ID = ? OR ID = ?) AND ID <> ?{}", scope_sql(only)),
                &[Value::Int(old), Value::Int(old), Value::Int(new)],
            )
            .await?
            .iter()
            .filter_map(|r| r.int("id"))
            .collect();
        for i in ids {
            crud::update(tx, "foto", i, &crate::data! {"id_id" => new}).await?;
        }
    }
    let null = tx.schema.coerce("foto", "id_id", Value::Null);
    crud::update(tx, "foto", new, &crate::data! {"id_id" => null}).await?;
    Ok(())
}

/// Stores a picture for row `id` of `kind`. Returns the picture id.
pub async fn add(db: &Db, actor: &Actor, kind_name: &str, id: i64, p: NewPhoto) -> Result<i64> {
    let (table, tabelle, label) = kind(kind_name)?;
    if p.bytes.is_empty() {
        return Err(invalid("Das Bild ist leer"));
    }
    if p.bytes.len() > MAX_BYTES {
        return Err(invalid(format!("Bild ist zu groß ({} KiB, max. {} MiB)", p.bytes.len() / 1024, MAX_BYTES >> 20)));
    }
    let typ = sniff(&p.bytes)?;
    // no pictures for a project in the trash (nor its older version rows)
    if table == "projekt" {
        super::projects::ensure_live(db, id).await?;
    }
    let mut tx = db.begin(&actor.user).await?;
    check_table(&tx.schema, table, label)?;
    let row = crud::lock_row(&mut tx, table, id)
        .await?
        .ok_or_else(|| not_found(format!("{label} #{id} nicht gefunden")))?;
    let current = main_of(&row);
    let main = current.is_none() || p.main.unwrap_or(false);
    let mut d = crate::data! {
        "tabelle" => tabelle,
        "bildtyp" => typ,
        "bild" => Value::Blob(p.bytes),
    };
    if let (Some(c), false) = (current, main) {
        d.insert("id_id".into(), Value::Int(c));
    }
    for (col, v) in [("bezeichnung", p.name), ("bilddatei", p.file)] {
        if let Some(s) = v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            d.insert(col.into(), Value::Text(s));
        }
    }
    if let Some(col) = d.iter().find_map(|(k, v)| super::misc::too_long(&tx.schema, "foto", k, v)) {
        return Err(invalid(format!("Feld {}: höchstens {} Zeichen", col.0, col.1)));
    }
    let fid = crud::insert(&mut tx, "foto", &d).await?;
    if main {
        rehang_in(&mut tx, current, fid, scope(tabelle).as_deref()).await?;
        crud::update(&mut tx, table, id, &crate::data! {"foto_id" => fid}).await?;
    }
    tx.commit().await?;
    Ok(fid)
}

/// Sets (or with `None` removes) the main picture of row `id` of `kind`.
/// A further picture of the row becomes its main picture (the group is
/// re-hung). A picture of another row is copied into this row's group:
/// pictures are never shared, so one row's change never moves another
/// row's pictures (EleLa's data shares none either).
pub async fn assign(db: &Db, actor: &Actor, kind_name: &str, id: i64, photo: Option<i64>) -> Result<()> {
    let (table, tabelle, label) = kind(kind_name)?;
    let mut tx = db.begin(&actor.user).await?;
    assign_in_tx(&mut tx, table, tabelle, label, id, photo).await?;
    tx.commit().await?;
    Ok(())
}

async fn assign_in_tx(tx: &mut crate::db::Tx, table: &str, tabelle: &str, label: &str, id: i64, photo: Option<i64>) -> Result<()> {
    check_table(&tx.schema, table, label)?;
    let row = crud::lock_row(tx, table, id)
        .await?
        .ok_or_else(|| not_found(format!("{label} #{id} nicht gefunden")))?;
    let current = main_of(&row);
    let v = match photo {
        Some(f) if Some(f) == current => return Ok(()),
        Some(f) => {
            let r = tx
                .query_one("SELECT ID, ID_ID, Tabelle FROM foto WHERE ID = ?", &[Value::Int(f)])
                .await?
                .ok_or_else(|| not_found(format!("Bild #{f} nicht gefunden")))?;
            // ElagER's own kinds: a further picture of this row also carries its Tabelle
            let same_kind = scope(tabelle).is_none_or(|t| r.text("tabelle").is_some_and(|x| x.eq_ignore_ascii_case(&t)));
            let own = (current.is_some() && r.int("id_id") == current && same_kind) || orphan(tx, &r, tabelle).await?;
            let new = if own {
                f
            } else {
                // picture of another row: a copy of its own for this row
                let src = crud::get_tx(tx, "foto", f).await?.ok_or_else(|| not_found(format!("Bild #{f} nicht gefunden")))?;
                let mut d = crate::data! {"tabelle" => tabelle};
                for c in ["bildtyp", "bild", "bezeichnung", "bilddatei"] {
                    if let Some(v) = src.get(c).filter(|v| !matches!(v, Value::Null | Value::NullOf(_))) {
                        d.insert(c.into(), v.clone());
                    }
                }
                crud::insert(tx, "foto", &d).await?
            };
            rehang_in(tx, current, new, scope(tabelle).as_deref()).await?;
            Value::Int(new)
        }
        None => {
            if let Some(c) = current {
                let n = tx.scalar(&format!("SELECT COUNT(*) AS n FROM foto WHERE ID_ID = ?{}", scope_sql(scope(tabelle).as_deref())), &[Value::Int(c)]).await?.as_i64().unwrap_or(0);
                if n > 0 {
                    return Err(invalid(format!(
                        "{label} hat noch {n} weitere(s) Bild(er) – erst ein anderes Hauptbild wählen oder das Bild löschen"
                    )));
                }
            }
            tx.schema.coerce(table, "foto_id", Value::Null)
        }
    };
    crud::update(tx, table, id, &crate::data! {"foto_id" => v}).await?;
    Ok(())
}

/// What makes two pictures "the same" for [`take_package_photo`]: the image
/// data, or for EleLa pictures without data (`Bild` NULL, only a path in
/// `BildDatei`) the type and path.
#[derive(PartialEq, Debug)]
enum PicKey<'a> {
    Data(&'a [u8]),
    Path(String, String),
}

impl<'a> PicKey<'a> {
    fn of(r: &'a crate::db::Row) -> Option<Self> {
        match r.get("bild") {
            Some(Value::Blob(b)) if !b.is_empty() => Some(PicKey::Data(b)),
            _ => {
                let path = r.text("bilddatei").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())?;
                Some(PicKey::Path(r.text("bildtyp").unwrap_or_default().trim().to_ascii_uppercase(), path))
            }
        }
    }
}

/// "The package picture sets the variant picture, if there is one": called
/// inside the caller's transaction when variant `variant` got package
/// `package` (created with it or changed to it). The package's main picture
/// becomes the variant's main picture, as a copy of its own (pictures are never
/// shared, see [`assign`]). The variant's previous main picture is not deleted:
/// it stays in the variant's group as a further picture. A picture of the
/// group that is the same ([`PicKey`]: image data, or type and path for a
/// picture without data) is made the main picture instead of a second copy
/// (package changed back and forth). A package without picture (or one with
/// neither data nor path) leaves the variant's pictures as they are.
pub(crate) async fn take_package_photo(tx: &mut crate::db::Tx, variant: i64, package: i64) -> Result<()> {
    if !tx.schema.has_col("bauteilvariante", "foto_id") || !tx.schema.has_col("gehause", "foto_id") {
        return Ok(());
    }
    let Some(pf) = crud::get_tx(tx, "gehause", package).await?.as_ref().and_then(main_of) else { return Ok(()) };
    let Some(src) = tx.query_one("SELECT Bild, BildTyp, BildDatei FROM foto WHERE ID = ?", &[Value::Int(pf)]).await? else { return Ok(()) };
    let want = PicKey::of(&src);
    if want.is_none() {
        // neither image data nor a file path: nothing worth copying
        return Ok(());
    }
    let Some(row) = crud::get_tx(tx, "bauteilvariante", variant).await? else {
        return Err(not_found(format!("Variante #{variant} nicht gefunden")));
    };
    let current = main_of(&row);
    if current == Some(pf) {
        return Ok(());
    }
    let mut pick = pf;
    if let Some(c) = current {
        let same = tx
            .query("SELECT ID, Bild, BildTyp, BildDatei FROM foto WHERE ID = ? OR ID_ID = ? ORDER BY ID", &[Value::Int(c), Value::Int(c)])
            .await?
            .into_iter()
            .find(|r| PicKey::of(r) == want)
            .and_then(|r| r.int("id"));
        if let Some(s) = same {
            pick = s;
        }
    }
    assign_in_tx(tx, "bauteilvariante", "bvari", "Variante", variant, Some(pick)).await
}

/// Checks a planned [`assign`] before anything else of the row is written, so a
/// combined change (fields and picture) does not stop halfway: the picture
/// exists, and removing the main picture is refused while further ones hang on it.
/// `id` None: a row about to be created.
pub async fn precheck(db: &Db, kind_name: &str, id: Option<i64>, photo: Option<i64>) -> Result<()> {
    let (table, tabelle, label) = kind(kind_name)?;
    check_table(&*db.schema().await, table, label)?;
    match (photo, id) {
        (Some(f), _) => {
            if crud::get(db, "foto", f).await?.is_none() {
                return Err(not_found(format!("Bild #{f} nicht gefunden")));
            }
        }
        (None, Some(id)) => {
            let row = crud::get(db, table, id).await?.ok_or_else(|| not_found(format!("{label} #{id} nicht gefunden")))?;
            if let Some(c) = main_of(&row) {
                let n = db.scalar(&format!("SELECT COUNT(*) AS n FROM foto WHERE ID_ID = ?{}", scope_sql(scope(tabelle).as_deref())), &[Value::Int(c)]).await?.as_i64().unwrap_or(0);
                if n > 0 {
                    return Err(invalid(format!(
                        "{label} hat noch {n} weitere(s) Bild(er) – erst ein anderes Hauptbild wählen oder das Bild löschen"
                    )));
                }
            }
        }
        (None, None) => {}
    }
    Ok(())
}

/// A main picture of this kind that no row uses any more (e.g. after its row
/// removed it): taken over instead of copied, so such pictures do not pile up.
async fn orphan(tx: &mut crate::db::Tx, r: &crate::db::Row, tabelle: &str) -> Result<bool> {
    if r.int("id_id").is_some() || !r.text("tabelle").is_some_and(|t| t.eq_ignore_ascii_case(tabelle)) {
        return Ok(false);
    }
    let Some(f) = r.int("id") else { return Ok(false) };
    let tables: Vec<String> = tx.schema.tables.iter().filter(|(_, ti)| ti.has("foto_id")).map(|(n, _)| n.clone()).collect();
    for t in &tables {
        if tx.query_one(&format!("SELECT ID FROM {t} WHERE Foto_ID = ?"), &[Value::Int(f)]).await?.is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Deletes a picture. If it heads a group, its oldest further picture
/// becomes the main picture; otherwise rows using it lose their picture.
pub async fn delete(db: &Db, actor: &Actor, photo: i64) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    if tx.query_one("SELECT ID FROM foto WHERE ID = ?", &[Value::Int(photo)]).await?.is_none() {
        return Err(not_found(format!("Bild #{photo} nicht gefunden")));
    }
    let row = crud::lock_row(&mut tx, "foto", photo).await?;
    let only = row.and_then(|r| r.text("tabelle")).and_then(|t| scope(&t));
    let next = tx
        .query_one(&format!("SELECT MIN(ID) AS id FROM foto WHERE ID_ID = ?{}", scope_sql(only.as_deref())), &[Value::Int(photo)])
        .await?
        .and_then(|r| r.int("id"));
    if let Some(n) = next {
        rehang_in(&mut tx, Some(photo), n, only.as_deref()).await?;
    }
    repoint(&mut tx, photo, next).await?;
    crud::delete(&mut tx, "foto", photo).await?;
    tx.commit().await?;
    Ok(())
}

/// Changes the caption (`Bezeichnung`) of a picture; empty or `None` clears it.
/// Image data and group stay as they are. Written like every other change
/// (AendDatum/IDGUIDT, audit trigger).
pub async fn set_caption(db: &Db, actor: &Actor, photo: i64, caption: Option<String>) -> Result<()> {
    let caption = caption.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut tx = db.begin(&actor.user).await?;
    if tx.query_one("SELECT ID FROM foto WHERE ID = ?", &[Value::Int(photo)]).await?.is_none() {
        return Err(not_found(format!("Bild #{photo} nicht gefunden")));
    }
    let v = match caption {
        Some(s) => Value::Text(s),
        None => tx.schema.coerce("foto", "bezeichnung", Value::Null),
    };
    if let Some((col, max)) = super::misc::too_long(&tx.schema, "foto", "bezeichnung", &v) {
        return Err(invalid(format!("Feld {col}: höchstens {max} Zeichen")));
    }
    crud::update(&mut tx, "foto", photo, &crate::data! {"bezeichnung" => v}).await?;
    tx.commit().await?;
    Ok(())
}

/// Rows of every table with a `Foto_ID` column (EleLa has more than the photo
/// kinds) that use `photo` get `next` instead (or none).
async fn repoint(tx: &mut crate::db::Tx, photo: i64, next: Option<i64>) -> Result<()> {
    for (t, i) in users(tx, photo).await? {
        let v = match next {
            Some(n) => Value::Int(n),
            None => tx.schema.coerce(&t, "foto_id", Value::Null),
        };
        // crud::update stamps AendDatum/IDGUIDT like every other change
        crud::update(tx, &t, i, &crate::data! {"foto_id" => v}).await?;
    }
    Ok(())
}

/// Rows (table, id) of every table with a `Foto_ID` column that use `photo`.
async fn users(tx: &mut crate::db::Tx, photo: i64) -> Result<Vec<(String, i64)>> {
    let tables: Vec<String> = tx.schema.tables.iter().filter(|(_, ti)| ti.has("foto_id")).map(|(n, _)| n.clone()).collect();
    let mut out = Vec::new();
    for t in tables {
        for r in tx.query(&format!("SELECT ID FROM {t} WHERE Foto_ID = ?"), &[Value::Int(photo)]).await? {
            if let Some(i) = r.int("id") {
                out.push((t.clone(), i));
            }
        }
    }
    Ok(out)
}

/// Removes the pictures of a row of an ElagER kind ([`scope`], e.g. a box
/// template) that is about to be deleted, inside the caller's transaction.
/// Only a group the row really owns goes: its main picture heads a group
/// (`ID_ID` NULL), carries the kind's `Tabelle`, and no other row uses it.
/// Within it, a picture another row uses stays. References to a removed
/// picture are cleared as in [`delete`].
///
/// Pictures that only carry the kind's `Tabelle` but hang on no main picture
/// of this row are not touched: EleLa's `ID_ID` points to the main picture,
/// not to the row, so nothing ties such a picture to this very row.
pub(crate) async fn remove_owned(tx: &mut crate::db::Tx, table: &str, id: i64) -> Result<()> {
    let Some(&(_, _, tabelle, _)) = KINDS.iter().find(|k| k.1 == table) else { return Ok(()) };
    let Some(only) = scope(tabelle) else { return Ok(()) };
    if !tx.schema.has_col(table, "foto_id") {
        return Ok(());
    }
    let Some(main) = crud::get_tx(tx, table, id).await?.as_ref().and_then(main_of) else { return Ok(()) };
    let Some(head) = tx.query_one("SELECT ID, ID_ID, Tabelle FROM foto WHERE ID = ?", &[Value::Int(main)]).await? else { return Ok(()) };
    let owned = head.int("id_id").is_none() && head.text("tabelle").is_some_and(|t| t.eq_ignore_ascii_case(&only));
    let others = |u: &Vec<(String, i64)>| u.iter().any(|(t, i)| !(t.eq_ignore_ascii_case(table) && *i == id));
    if !owned || others(&users(tx, main).await?) {
        return Ok(());
    }
    let group: Vec<i64> = tx
        .query(&format!("SELECT ID FROM foto WHERE (ID = ? OR ID_ID = ?){} ORDER BY ID", scope_sql(Some(&only))), &[Value::Int(main), Value::Int(main)])
        .await?
        .iter()
        .filter_map(|r| r.int("id"))
        .collect();
    for f in group {
        if f != main && others(&users(tx, f).await?) {
            continue;
        }
        repoint(tx, f, None).await?;
        crud::delete(tx, "foto", f).await?;
    }
    Ok(())
}

/// Pictures of a row (main picture first), without the image data.
pub async fn list(db: &Db, kind_name: &str, id: i64) -> Result<Vec<crate::db::Row>> {
    let (table, tabelle, label) = kind(kind_name)?;
    check_table(&*db.schema().await, table, label)?;
    let row = crud::get(db, table, id)
        .await?
        .ok_or_else(|| not_found(format!("{label} #{id} nicht gefunden")))?;
    let Some(main) = main_of(&row) else { return Ok(vec![]) };
    // ElagER's own kinds: only pictures of that kind (the main picture always)
    let only = scope_sql(scope(tabelle).as_deref());
    let mut rows = db
        .query(
            &format!("SELECT ID, Bezeichnung, BildTyp, BildDatei FROM foto WHERE ID = ? OR (ID_ID = ?{only}) ORDER BY ID"),
            &[Value::Int(main), Value::Int(main)],
        )
        .await?;
    rows.sort_by_key(|r| r.int("id") != Some(main));
    for r in &mut rows {
        let is_main = r.int("id") == Some(main);
        r.insert("main".into(), Value::Bool(is_main));
    }
    Ok(rows)
}

/// Image from the clipboard of the server's desktop session as PNG (or the
/// format the clipboard offers). Errors in German if there is none.
pub async fn from_clipboard() -> Result<Vec<u8>> {
    use tokio::process::Command;
    let mut tries: Vec<(&str, Vec<&str>)> = Vec::new();
    if cfg!(windows) {
        tries.push((
            "powershell",
            vec![
                "-NoProfile",
                "-STA",
                "-Command",
                "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
                 $i=[Windows.Forms.Clipboard]::GetImage(); if($i -eq $null){exit 3}; \
                 $m=New-Object IO.MemoryStream; $i.Save($m,[Drawing.Imaging.ImageFormat]::Png); \
                 $o=[Console]::OpenStandardOutput(); $o.Write($m.ToArray(),0,$m.Length); $o.Flush()",
            ],
        ));
    } else {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            tries.push(("wl-paste", vec!["--no-newline", "--type", "image/png"]));
        }
        if std::env::var_os("DISPLAY").is_some() {
            tries.push(("xclip", vec!["-selection", "clipboard", "-target", "image/png", "-out"]));
        }
        if cfg!(target_os = "macos") {
            tries.push(("pngpaste", vec!["-"]));
        }
    }
    if tries.is_empty() {
        return Err(invalid(
            "Keine Zwischenablage erreichbar: der Server läuft ohne grafische Sitzung. Bild stattdessen im Browser mit Strg+V einfügen oder als Datei angeben",
        ));
    }
    let mut last = String::new();
    for (cmd, args) in tries {
        let mut c = Command::new(cmd);
        c.args(&args).stdin(std::process::Stdio::null()).kill_on_drop(true);
        // no console window flashing up from the detached server
        #[cfg(windows)]
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let out = c.output();
        match tokio::time::timeout(std::time::Duration::from_secs(5), out).await {
            Ok(Ok(o)) if o.status.success() && !o.stdout.is_empty() => {
                if o.stdout.len() > MAX_BYTES {
                    return Err(invalid(format!("Bild in der Zwischenablage ist zu groß (max. {} MiB)", MAX_BYTES >> 20)));
                }
                return Ok(o.stdout);
            }
            Ok(Ok(_)) => last = "Die Zwischenablage enthält kein Bild".into(),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => last = format!("{cmd} ist nicht installiert"),
            Ok(Err(e)) => last = format!("{cmd}: {e}"),
            Err(_) => last = format!("{cmd} antwortet nicht"),
        }
    }
    Err(invalid(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\x0f\x00\x00\x01\x01\x00\x05\x18\xd8N\0\0\0\0IEND\xaeB`\x82";

    #[tokio::test]
    async fn add_assign_delete() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let tt = super::super::misc::generic_save(&db, &actor, "tree_typ", None, crate::data! {"bezeichnung" => "Fotos"}).await.unwrap();
        let part = super::super::parts::create_part(&db, &actor, crate::data! {"bezeichnung" => "Foto-Test", "tree_typ_id" => tt})
            .await
            .unwrap();
        // first picture becomes the main picture
        let f1 = add(&db, &actor, "part", part, NewPhoto { bytes: PNG.to_vec(), name: Some("vorne".into()), ..Default::default() }).await.unwrap();
        let row = crud::get(&db, "bauteil", part).await.unwrap().unwrap();
        assert_eq!(row.int("foto_id"), Some(f1));
        // a second one does not replace it unless asked
        let f2 = add(&db, &actor, "part", part, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        assert_eq!(crud::get(&db, "bauteil", part).await.unwrap().unwrap().int("foto_id"), Some(f1));
        let l = list(&db, "part", part).await.unwrap();
        assert_eq!(l.iter().map(|r| r.int("id").unwrap()).collect::<Vec<_>>(), vec![f1, f2]);
        assert_eq!(super::super::misc::photo(&db, f2).await.unwrap().unwrap().1, "image/png");
        // EleLa: the main picture has no ID_ID, further ones point to it
        let id_id = |f: i64| {
            let db = db.clone();
            async move { crud::get(&db, "foto", f).await.unwrap().unwrap().int("id_id") }
        };
        assert_eq!(id_id(f1).await, None);
        assert_eq!(id_id(f2).await, Some(f1));
        // making the further picture the main picture re-hangs the group
        assign(&db, &actor, "part", part, Some(f2)).await.unwrap();
        assert_eq!((id_id(f2).await, id_id(f1).await), (None, Some(f2)));
        assert_eq!(list(&db, "part", part).await.unwrap().len(), 2);
        assert!(assign(&db, &actor, "part", part, None).await.is_err(), "further pictures left");
        assert!(assign(&db, &actor, "part", part, Some(999_999)).await.is_err());
        // a new main picture takes over the group
        let f3 = add(&db, &actor, "part", part, NewPhoto { bytes: PNG.to_vec(), main: Some(true), ..Default::default() }).await.unwrap();
        assert_eq!((id_id(f3).await, id_id(f2).await, id_id(f1).await), (None, Some(f3), Some(f3)));
        // deleting the main picture promotes the oldest further one
        delete(&db, &actor, f3).await.unwrap();
        assert_eq!(crud::get(&db, "bauteil", part).await.unwrap().unwrap().int("foto_id"), Some(f1));
        assert_eq!((id_id(f1).await, id_id(f2).await), (None, Some(f1)));
        delete(&db, &actor, f2).await.unwrap();
        assign(&db, &actor, "part", part, None).await.unwrap();
        assert_eq!(crud::get(&db, "bauteil", part).await.unwrap().unwrap().int("foto_id"), None);
        assert!(list(&db, "part", part).await.unwrap().is_empty());
        // another row choosing one of this row's pictures gets a copy: this
        // row's group stays as it is
        let g1 = add(&db, &actor, "part", part, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        let g2 = add(&db, &actor, "part", part, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        let other = super::super::parts::create_part(&db, &actor, crate::data! {"bezeichnung" => "Anderes", "tree_typ_id" => tt}).await.unwrap();
        assign(&db, &actor, "part", other, Some(g1)).await.unwrap();
        let copy = crud::get(&db, "bauteil", other).await.unwrap().unwrap().int("foto_id").unwrap();
        assert_ne!(copy, g1);
        let o2 = add(&db, &actor, "part", other, NewPhoto { bytes: PNG.to_vec(), main: Some(true), ..Default::default() }).await.unwrap();
        assert_eq!(list(&db, "part", part).await.unwrap().len(), 2, "untouched by the other row");
        assert_eq!(list(&db, "part", other).await.unwrap().iter().map(|r| r.int("id").unwrap()).collect::<Vec<_>>(), vec![o2, copy]);
        // a Foto_ID in a table that is no photo kind is cleared too
        db.execute_raw(&format!("INSERT INTO wissen (ID, Bezeichnung, Foto_ID) VALUES (9, 'Notiz', {g2})")).await.unwrap();
        delete(&db, &actor, g2).await.unwrap();
        assert_eq!(crud::get(&db, "wissen", 9).await.unwrap().unwrap().int("foto_id"), None);
        // projects follow the same rule
        db.execute_raw("INSERT INTO projekt (ID, Bezeichnung) VALUES (77, 'Foto-Projekt')").await.unwrap();
        {
            let p1 = add(&db, &actor, "project", 77, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
            let p2 = add(&db, &actor, "project", 77, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
            let p3 = add(&db, &actor, "project", 77, NewPhoto { bytes: PNG.to_vec(), main: Some(true), ..Default::default() }).await.unwrap();
            let ids: Vec<i64> = list(&db, "project", 77).await.unwrap().iter().map(|r| r.int("id").unwrap()).collect();
            assert_eq!(ids, vec![p3, p1, p2]);
            let fotos = crate::domain::projects::detail(&db, 77).await.unwrap().fotos;
            assert_eq!(fotos.len(), 3);
        }
        // not a picture, unknown kind, unknown row
        assert!(add(&db, &actor, "part", part, NewPhoto { bytes: b"<svg/>".to_vec(), ..Default::default() }).await.is_err());
        assert!(add(&db, &actor, "kunde", part, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.is_err());
        assert!(add(&db, &actor, "package", 999_999, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.is_err());
    }

    #[tokio::test]
    async fn box_template_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let kinds = super::super::fachraster::KINDS;
        let tpl = super::super::misc::generic_save(&db, &actor, kinds, None, crate::data! {"bezeichnung" => "Sortimentskoffer"}).await.unwrap();
        let f1 = add(&db, &actor, "box_kind", tpl, NewPhoto { bytes: PNG.to_vec(), name: Some("offen".into()), ..Default::default() }).await.unwrap();
        let f2 = add(&db, &actor, "box_kind", tpl, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        // EleLa's convention: main picture in Foto_ID, the further one points to it
        let row = crud::get(&db, kinds, tpl).await.unwrap().unwrap();
        assert_eq!(row.int("foto_id"), Some(f1));
        let f = crud::get(&db, "foto", f2).await.unwrap().unwrap();
        assert_eq!((f.int("id_id"), f.text("tabelle").as_deref()), (Some(f1), Some("elager_kistenart")));
        // the template list shows the main picture
        let listed = super::super::misc::box_kinds(&db).await.unwrap();
        assert_eq!(listed.iter().find(|k| k.int("id") == Some(tpl)).unwrap().int("foto_id"), Some(f1));
        assign(&db, &actor, "box_kind", tpl, Some(f2)).await.unwrap();
        assert_eq!(list(&db, "box_kind", tpl).await.unwrap().iter().map(|r| r.int("id").unwrap()).collect::<Vec<_>>(), vec![f2, f1]);
        // a picture of a box template copied to a part leaves the template's alone
        let tt = super::super::misc::generic_save(&db, &actor, "tree_typ", None, crate::data! {"bezeichnung" => "Fotos"}).await.unwrap();
        let part = super::super::parts::create_part(&db, &actor, crate::data! {"bezeichnung" => "Koffer-Teil", "tree_typ_id" => tt}).await.unwrap();
        assign(&db, &actor, "part", part, Some(f2)).await.unwrap();
        let copy = crud::get(&db, "bauteil", part).await.unwrap().unwrap().int("foto_id").unwrap();
        assert_ne!(copy, f2);
        // deleting the main picture promotes the further one
        delete(&db, &actor, f2).await.unwrap();
        assert_eq!(crud::get(&db, kinds, tpl).await.unwrap().unwrap().int("foto_id"), Some(f1));
        // deleting the template takes its pictures along, the part's copy stays
        let f3 = add(&db, &actor, "box_kind", tpl, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        super::super::misc::generic_delete(&db, &actor, kinds, tpl).await.unwrap();
        for f in [f1, f3] {
            assert!(crud::get(&db, "foto", f).await.unwrap().is_none(), "picture {f} left behind");
        }
        assert!(crud::get(&db, "foto", copy).await.unwrap().is_some());
        assert!(add(&db, &actor, "box_kind", tpl, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.is_err());
    }

    /// A v12 database has no `elager_kistenart.Foto_ID`: pictures of templates are
    /// refused with a clear message until the upgrade to v13 adds the column.
    #[tokio::test]
    async fn box_template_pictures_need_v13() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        db.execute_raw("ALTER TABLE elager_kistenart DROP COLUMN Foto_ID; UPDATE elager_meta SET val = 12 WHERE name = 'ddl_version'").await.unwrap();
        db.reload_schema().await.unwrap();
        let tpl = super::super::misc::generic_save(&db, &actor, super::super::fachraster::KINDS, None, crate::data! {"bezeichnung" => "Alt"}).await.unwrap();
        let e = add(&db, &actor, "box_kind", tpl, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap_err().to_string();
        assert!(e.contains("v13"), "{e}");
        assert!(list(&db, "box_kind", tpl).await.unwrap_err().to_string().contains("v13"));
        assert!(super::super::misc::box_kinds(&db).await.unwrap()[0].get("foto_id").is_none());
        // the upgrade adds the column, existing templates keep their data
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(12));
        assert!(db.schema().await.has_col(super::super::fachraster::KINDS, "Foto_ID"));
        let f = add(&db, &actor, "box_kind", tpl, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        assert_eq!(crud::get(&db, super::super::fachraster::KINDS, tpl).await.unwrap().unwrap().int("foto_id"), Some(f));
        assert_eq!(crud::get(&db, super::super::fachraster::KINDS, tpl).await.unwrap().unwrap().text("bezeichnung").as_deref(), Some("Alt"));
    }

    /// Review of PR #85: a raw Foto_ID naming another template's picture is
    /// refused; should one be there anyway (older data, other programs),
    /// deleting the template leaves the other template's pictures alone.
    #[tokio::test]
    async fn template_delete_spares_foreign_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let kinds = super::super::fachraster::KINDS;
        let save = |name: &'static str| {
            let (db, actor) = (db.clone(), actor.clone());
            async move { super::super::misc::generic_save(&db, &actor, kinds, None, crate::data! {"bezeichnung" => name}).await.unwrap() }
        };
        let (a, b) = (save("A").await, save("B").await);
        let b1 = add(&db, &actor, "box_kind", b, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        let b2 = add(&db, &actor, "box_kind", b, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        // the raw PUT of the review: refused, for every generic table
        let e = super::super::misc::generic_save(&db, &actor, kinds, Some(a), crate::data! {"foto_id" => b1}).await.unwrap_err().to_string();
        assert!(e.contains("foto_id"), "{e}");
        assert!(super::super::misc::generic_save(&db, &actor, "kiste", None, crate::data! {"bezeichnung" => "K", "foto_id" => b1}).await.is_err());
        assert_eq!(crud::get(&db, kinds, a).await.unwrap().unwrap().int("foto_id"), None);
        // written anyway (outside ElagER): B's main picture, then B's further one
        for f in [b1, b2] {
            db.execute_raw(&format!("UPDATE elager_kistenart SET Foto_ID = {f} WHERE ID = {a}")).await.unwrap();
            let c = save(if f == b1 { "C1" } else { "C2" }).await;
            db.execute_raw(&format!("UPDATE elager_kistenart SET Foto_ID = {f} WHERE ID = {c}")).await.unwrap();
            super::super::misc::generic_delete(&db, &actor, kinds, c).await.unwrap();
            for g in [b1, b2] {
                assert!(crud::get(&db, "foto", g).await.unwrap().is_some(), "picture {g} of B removed");
            }
        }
        super::super::misc::generic_delete(&db, &actor, kinds, a).await.unwrap();
        assert_eq!(list(&db, "box_kind", b).await.unwrap().len(), 2, "B keeps both pictures");
        assert_eq!(crud::get(&db, kinds, b).await.unwrap().unwrap().int("foto_id"), Some(b1));
        // a picture of B that some other table also uses stays with the template's
        // delete, the other row keeps it
        db.execute_raw(&format!("INSERT INTO wissen (ID, Bezeichnung, Foto_ID) VALUES (5, 'Notiz', {b2})")).await.unwrap();
        super::super::misc::generic_delete(&db, &actor, kinds, b).await.unwrap();
        assert!(crud::get(&db, "foto", b1).await.unwrap().is_none());
        assert!(crud::get(&db, "foto", b2).await.unwrap().is_some());
        assert_eq!(crud::get(&db, "wissen", 5).await.unwrap().unwrap().int("foto_id"), Some(b2));
    }

    /// Pictures of a template are those of its kind: a picture of another kind
    /// hanging on its main picture is neither listed nor re-hung.
    #[tokio::test]
    async fn template_pictures_scoped_by_tabelle() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let kinds = super::super::fachraster::KINDS;
        let a = super::super::misc::generic_save(&db, &actor, kinds, None, crate::data! {"bezeichnung" => "A"}).await.unwrap();
        let f1 = add(&db, &actor, "box_kind", a, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        db.execute_raw(&format!("INSERT INTO foto (ID, BildTyp, Tabelle, ID_ID) VALUES (900, 'PNG', 'bauteil', {f1})")).await.unwrap();
        assert_eq!(list(&db, "box_kind", a).await.unwrap().len(), 1);
        // no further picture of its own: the main picture can be removed
        assign(&db, &actor, "box_kind", a, None).await.unwrap();
        let f2 = add(&db, &actor, "box_kind", a, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        let f3 = add(&db, &actor, "box_kind", a, NewPhoto { bytes: PNG.to_vec(), main: Some(true), ..Default::default() }).await.unwrap();
        assert_eq!(crud::get(&db, "foto", f2).await.unwrap().unwrap().int("id_id"), Some(f3));
        assert_eq!(crud::get(&db, "foto", 900).await.unwrap().unwrap().int("id_id"), Some(f1), "foreign picture untouched");
    }

    /// The upgrade stops before raising the version when a column the TRY steps
    /// should have added is missing (MySQL: an ADD COLUMN failing for another reason).
    #[tokio::test]
    async fn upgrade_check_keeps_version() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        db.execute_raw("ALTER TABLE elager_kistenart DROP COLUMN Foto_ID; UPDATE elager_meta SET val = 12 WHERE name = 'ddl_version'").await.unwrap();
        db.reload_schema().await.unwrap();
        let st = vec![crate::db::ddl::KINDS_COLUMNS_CHECK.to_string(), "UPDATE elager_meta SET val = 13 WHERE name = 'ddl_version'".to_string()];
        let e = db.locked_ddl(13, &st).await.unwrap_err().to_string();
        assert!(e.contains("Version nicht erhöht"), "{e}");
        db.reload_schema().await.unwrap();
        assert_eq!(db.schema().await.elager_ddl_version, Some(12));
    }

    /// "The package picture sets the variant picture, if there is one": on
    /// create and on a package change the variant gets a copy of the package's
    /// main picture; the previous one stays as a further picture; a package
    /// without picture changes nothing; back to an earlier package reuses its copy.
    #[tokio::test]
    async fn package_picture_sets_variant_picture() {
        use super::super::misc::generic_save;
        use super::super::parts::{create_part, create_variant, update_variant, update_variant_with};
        const GIF: &[u8] = b"GIF89a\x01\0\x01\0\0\0\0;";
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let tt = generic_save(&db, &actor, "tree_typ", None, crate::data! {"bezeichnung" => "Quarze"}).await.unwrap();
        let part = create_part(&db, &actor, crate::data! {"bezeichnung" => "Quarz 8.0000", "tree_typ_id" => tt}).await.unwrap();
        let pkg = |n: &'static str| generic_save(&db, &actor, "gehause", None, crate::data! {"bezeichnung" => n});
        let (a, b, c) = (pkg("HC49").await.unwrap(), pkg("SMD 3225").await.unwrap(), pkg("Ohne Bild").await.unwrap());
        let fa = add(&db, &actor, "package", a, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        let fb = add(&db, &actor, "package", b, NewPhoto { bytes: GIF.to_vec(), ..Default::default() }).await.unwrap();
        let main = |v: i64| {
            let db = db.clone();
            async move { crud::get(&db, "bauteilvariante", v).await.unwrap().unwrap().int("foto_id") }
        };
        let bytes = |f: i64| {
            let db = db.clone();
            async move { super::super::misc::photo(&db, f).await.unwrap().unwrap().0 }
        };

        // created with a package: a copy of its picture, the package keeps its own
        let v = create_variant(&db, &actor, crate::data! {"bauteil_id" => part, "gehause_id" => a}).await.unwrap();
        let m1 = main(v).await.unwrap();
        assert_ne!(m1, fa, "copied, not shared");
        assert_eq!(bytes(m1).await, PNG);
        assert_eq!(crud::get(&db, "gehause", a).await.unwrap().unwrap().int("foto_id"), Some(fa));
        // a package without picture: the variant's picture stays
        update_variant(&db, &actor, v, crate::data! {"gehause_id" => c}).await.unwrap();
        assert_eq!(main(v).await, Some(m1));
        // another package with picture: its copy is the main picture, the old one a further picture
        update_variant(&db, &actor, v, crate::data! {"gehause_id" => b}).await.unwrap();
        let m2 = main(v).await.unwrap();
        assert!(m2 != m1 && m2 != fb);
        assert_eq!(bytes(m2).await, GIF);
        let l = list(&db, "variant", v).await.unwrap();
        assert_eq!(l.iter().map(|r| r.int("id").unwrap()).collect::<Vec<_>>(), vec![m2, m1]);
        // the same package again (other fields saved): nothing changes
        update_variant(&db, &actor, v, crate::data! {"gehause_id" => b, "info" => "x"}).await.unwrap();
        assert_eq!(main(v).await, Some(m2));
        // back to the first package: its earlier copy becomes the main picture, no new copy
        let n = db.scalar("SELECT COUNT(*) AS n FROM foto", &[]).await.unwrap().as_i64();
        update_variant(&db, &actor, v, crate::data! {"gehause_id" => a}).await.unwrap();
        assert_eq!(main(v).await, Some(m1));
        assert_eq!(db.scalar("SELECT COUNT(*) AS n FROM foto", &[]).await.unwrap().as_i64(), n);
        assert_eq!(list(&db, "variant", v).await.unwrap().len(), 2);
        // a caller setting a picture of its own (MCP photo_id) skips the package's
        update_variant_with(&db, &actor, v, crate::data! {"gehause_id" => b}, false).await.unwrap();
        assert_eq!(main(v).await, Some(m1));
        // a variant created without a package has no picture
        let w = create_variant(&db, &actor, crate::data! {"bauteil_id" => part, "gehause_id" => c}).await.unwrap();
        assert_eq!(main(w).await, None);

        // EleLa package picture without data (Bild NULL, only a path): back and forth
        // between packages reuses the copies, by type and path
        let p = pkg("TO-92").await.unwrap();
        let fp = {
            let mut tx = db.begin("tester").await.unwrap();
            let f = crud::insert(&mut tx, "foto", &crate::data! {"tabelle" => "gehause", "bildtyp" => "JPG", "bilddatei" => "C:\\EleLa\\Bilder\\to92.jpg"}).await.unwrap();
            crud::update(&mut tx, "gehause", p, &crate::data! {"foto_id" => f}).await.unwrap();
            tx.commit().await.unwrap();
            f
        };
        update_variant(&db, &actor, w, crate::data! {"gehause_id" => p}).await.unwrap();
        let mp = main(w).await.unwrap();
        assert_ne!(mp, fp, "copied, not shared");
        let r = crud::get(&db, "foto", mp).await.unwrap().unwrap();
        assert_eq!(r.text("bilddatei").as_deref(), Some("C:\\EleLa\\Bilder\\to92.jpg"));
        update_variant(&db, &actor, w, crate::data! {"gehause_id" => a}).await.unwrap();
        let ma = main(w).await.unwrap();
        let n = db.scalar("SELECT COUNT(*) AS n FROM foto", &[]).await.unwrap().as_i64();
        for g in [p, a, p, a, p] {
            update_variant(&db, &actor, w, crate::data! {"gehause_id" => g}).await.unwrap();
        }
        assert_eq!(main(w).await, Some(mp));
        assert_eq!(db.scalar("SELECT COUNT(*) AS n FROM foto", &[]).await.unwrap().as_i64(), n, "no new copies");
        assert_eq!(list(&db, "variant", w).await.unwrap().iter().map(|r| r.int("id").unwrap()).collect::<Vec<_>>(), vec![mp, ma]);
    }

    /// A box with a template and no picture of its own shows the template's
    /// main picture (not copied); its own picture wins; no template, no picture.
    #[tokio::test]
    async fn box_shows_template_picture() {
        use super::super::fachraster::{save as layout, LayoutInput, KINDS};
        use super::super::misc::{boxes, generic_save};
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let tpl = generic_save(&db, &actor, KINDS, None, crate::data! {"bezeichnung" => "Koffer"}).await.unwrap();
        let tf = add(&db, &actor, "box_kind", tpl, NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        let mut ids = Vec::new();
        for name in ["Ohne eigenes", "Mit eigenem", "Ohne Vorlage"] {
            ids.push(generic_save(&db, &actor, "kiste", None, crate::data! {"bezeichnung" => name}).await.unwrap());
        }
        for k in &ids[..2] {
            layout(&db, &actor, *k, &LayoutInput { kistenart_id: Some(Some(tpl)), ..Default::default() }).await.unwrap();
        }
        let own = add(&db, &actor, "box", ids[1], NewPhoto { bytes: PNG.to_vec(), ..Default::default() }).await.unwrap();
        let fotos_before = db.scalar("SELECT COUNT(*) AS n FROM foto", &[]).await.unwrap().as_i64();
        let list = boxes(&db).await.unwrap();
        let get = |id: i64| list.iter().find(|r| r.int("id") == Some(id)).unwrap();
        let b = get(ids[0]);
        assert_eq!((b.int("foto_id"), b.int("foto_id_effektiv"), b.text("foto_herkunft").as_deref()), (None, Some(tf), Some("vorlage")));
        let b = get(ids[1]);
        assert_eq!((b.int("foto_id_effektiv"), b.text("foto_herkunft").as_deref()), (Some(own), Some("kiste")));
        let b = get(ids[2]);
        assert_eq!((b.int("foto_id_effektiv"), b.text("foto_herkunft")), (None, None));
        // shown only: nothing copied, the box keeps no Foto_ID
        assert_eq!(db.scalar("SELECT COUNT(*) AS n FROM foto", &[]).await.unwrap().as_i64(), fotos_before);
        assert_eq!(crud::get(&db, "kiste", ids[0]).await.unwrap().unwrap().int("foto_id"), None);
    }
}
