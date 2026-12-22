// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Overview, lookup lists (boxes, packages, addresses, knowledge base),
//! photos and the audit trail.

use super::{invalid, not_found, Actor};
use crate::db::crud::{self, Data};
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use serde::Serialize;

/// Tables that may be edited through the generic endpoints, with the column
/// that must not be empty.
pub const GENERIC_TABLES: &[(&str, &str)] = &[
    ("kiste", "bezeichnung"),
    ("gehause", "bezeichnung"),
    ("adr", "bezeichnung"),
    ("wissen", "bezeichnung"),
    ("tree_typ", "bezeichnung"),
    ("bauteilverwandt", "bezeichnung"),
    ("projektdoku", "bezeichnung"),
    ("elager_medium", "bezeichnung"),
    ("elager_drucker", "bezeichnung"),
    ("elager_kistenart", "bezeichnung"),
];

/// Columns of `adr` never handed out to the AI interface or the generic GET and
/// never written through ElagER (plain-text logins and bank details in EleLa).
pub const SECRET_COLUMNS: &[&str] = &["passwort", "wlanpasswort", "login", "bank", "blz", "konto", "swift", "iban"];

pub fn strip_secrets(mut r: Row) -> Row {
    for c in SECRET_COLUMNS {
        r.shift_remove(*c);
    }
    r
}

#[derive(Debug, Serialize)]
pub struct Overview {
    pub bauteile: i64,
    pub varianten: i64,
    pub lagerplaetze: i64,
    pub stueck_gesamt: f64,
    /// value of all places: variant price, else the cheapest supplier offer
    /// per piece (see [`super::stockvalue`])
    pub lagerwert: f64,
    /// share of the pieces in stock that have a price (0..1)
    pub lagerwert_abdeckung: f64,
    pub stueck_bepreist: f64,
    pub unter_mindestmenge: i64,
    pub bestellungen_offen: i64,
    pub projekte: i64,
    pub kisten: i64,
    pub letzte_bewegungen: Vec<Row>,
}

pub async fn overview(db: &Db) -> Result<Overview> {
    let n = |sql: &'static str| async move { db.scalar(sql, &[]).await.map(|v| v.as_f64().unwrap_or(0.0)) };
    // projects in the trash do not count
    let projekte_sql = format!("SELECT COUNT(*) FROM projekt WHERE ID_ID_Version IS NULL{}", super::projects::not_trashed(&*db.schema().await, "projekt"));
    let projekte = db.scalar(&projekte_sql, &[]).await?.as_f64().unwrap_or(0.0);
    let wert = super::stockvalue::Totals::of(&super::stockvalue::place_values(db, super::stockvalue::Scope::All, super::stockvalue::Detail::Value).await?);
    Ok(Overview {
        bauteile: n("SELECT COUNT(*) FROM bauteil").await? as i64,
        varianten: n("SELECT COUNT(*) FROM bauteilvariante").await? as i64,
        lagerplaetze: n("SELECT COUNT(*) FROM bauteilkiste").await? as i64,
        stueck_gesamt: n("SELECT COALESCE(SUM(Menge), 0) FROM bauteilkiste").await?,
        lagerwert: wert.wert,
        lagerwert_abdeckung: wert.abdeckung,
        stueck_bepreist: wert.stueck_bepreist,
        unter_mindestmenge: n("SELECT COUNT(*) FROM bauteilkiste WHERE MengeMin > 0 AND MengeMin >= COALESCE(Menge, 0)").await? as i64,
        bestellungen_offen: n("SELECT COUNT(*) FROM bestellen WHERE Status IN (0,1,2,5) AND (Archiv = 0 OR Archiv IS NULL)").await? as i64,
        projekte: projekte as i64,
        kisten: n("SELECT COUNT(*) FROM kiste").await? as i64,
        letzte_bewegungen: super::stock::recent_movements(db, 10, false).await?,
    })
}

/// Box templates with their grid, lid size and procurement (v10: supplier name
/// as `lieferant`; v12: maker's name as `hersteller` and the supplier offers as
/// `angebote`), and how many boxes use each. Empty without extension v7.
pub async fn box_kinds(db: &Db) -> Result<Vec<Row>> {
    let schema = db.schema().await.clone();
    if !schema.has_table(super::fachraster::KINDS) || !schema.has_col(super::fachraster::TABLE, "Kistenart_ID") {
        return Ok(Vec::new());
    }
    let (mut col, mut join) = (String::new(), String::new());
    if schema.has_col(super::fachraster::KINDS, "Lieferant_ID") {
        col.push_str(", l.Bezeichnung AS lieferant");
        join.push_str(" LEFT JOIN adr l ON l.ID = a.Lieferant_ID");
    }
    if schema.has_col(super::fachraster::KINDS, "Hersteller_ID") {
        col.push_str(", h.Bezeichnung AS hersteller");
        join.push_str(" LEFT JOIN adr h ON h.ID = a.Hersteller_ID");
    }
    let mut kinds = db.query(
        // only rows of boxes that still exist (and are the same box, IDGUID)
        &format!(
            "SELECT a.*{col}, (SELECT COUNT(*) FROM elager_fachraster r JOIN kiste x ON x.ID = r.Kiste_ID AND (r.Kiste_GUID IS NULL OR r.Kiste_GUID = x.IDGUID) \
             WHERE r.Kistenart_ID = a.ID) AS kisten FROM elager_kistenart a{join} ORDER BY a.Bezeichnung"
        ),
        &[],
    )
    .await?;
    // the supplier offers of each template (v12)
    let mut offers: std::collections::HashMap<i64, Vec<serde_json::Value>> = Default::default();
    for o in super::boxoffers::list_all(db).await? {
        if let Some(k) = o.int("kistenart_id") {
            offers.entry(k).or_default().push(serde_json::to_value(&o)?);
        }
    }
    if schema.has_table(super::boxoffers::TABLE) {
        for k in kinds.iter_mut() {
            let list = k.int("id").and_then(|id| offers.remove(&id)).unwrap_or_default();
            k.insert("angebote".into(), Value::Json(serde_json::Value::Array(list)));
        }
    }
    Ok(kinds)
}

pub async fn boxes(db: &Db) -> Result<Vec<Row>> {
    // blocked and joined compartments (extension v6), of this very box only
    // (IDGUID); its kind with the lid size (v7)
    let schema = db.schema().await.clone();
    let (mut cols, mut join) = (String::new(), String::new());
    if schema.has_table(super::fachraster::TABLE) {
        cols.push_str(", r.Gesperrt AS gesperrt, r.Verbunden AS verbunden, r.Geteilt AS geteilt");
        join.push_str(" LEFT JOIN elager_fachraster r ON r.Kiste_ID = x.ID AND (r.Kiste_GUID IS NULL OR r.Kiste_GUID = x.IDGUID)");
        // the compartments' own designations (v16)
        if schema.has_col(super::fachraster::TABLE, super::fachraster::NAMES_COL) {
            cols.push_str(", r.Namen AS fachnamen");
        }
        if schema.has_col(super::fachraster::TABLE, "Kistenart_ID") && schema.has_table(super::fachraster::KINDS) {
            cols.push_str(", r.Kistenart_ID AS kistenart_id, a.Bezeichnung AS kistenart, a.Deckel_Breite AS deckel_breite, a.Deckel_Hoehe AS deckel_hoehe");
            join.push_str(" LEFT JOIN elager_kistenart a ON a.ID = r.Kistenart_ID");
            // where to get another box like it: the template's cheapest supplier
            // offer per piece, offers naming a supplier first (v12), before that
            // its single fields (v10)
            if schema.has_table(super::boxoffers::TABLE) {
                cols.push_str(", o.Bestellnr AS bezug_bestellnr, a.Produkttyp AS bezug_produkttyp, o.Url AS bezug_url, o.Preis AS bezug_preis, l.Bezeichnung AS bezug_lieferant, a.Hersteller_Url AS bezug_hersteller_url");
                join.push_str(
                    " LEFT JOIN elager_kistenart_angebot o ON o.ID = (SELECT o2.ID FROM elager_kistenart_angebot o2 WHERE o2.Kistenart_ID = a.ID \
                     ORDER BY CASE WHEN o2.Lieferant_ID IS NULL THEN 1 ELSE 0 END, CASE WHEN o2.Preis IS NULL THEN 1 ELSE 0 END, \
                     o2.Preis / COALESCE(NULLIF(o2.VPE, 0), 1), o2.ID LIMIT 1) LEFT JOIN adr l ON l.ID = o.Lieferant_ID",
                );
            } else if schema.has_col(super::fachraster::KINDS, "Lieferant_ID") {
                cols.push_str(", a.Bestellnr AS bezug_bestellnr, a.Produkttyp AS bezug_produkttyp, a.Url AS bezug_url, a.Preis AS bezug_preis, l.Bezeichnung AS bezug_lieferant");
                join.push_str(" LEFT JOIN adr l ON l.ID = a.Lieferant_ID");
            }
            // the maker of the box (template, v12)
            if schema.has_col(super::fachraster::KINDS, "Hersteller_ID") {
                cols.push_str(", h.Bezeichnung AS bezug_hersteller");
                join.push_str(" LEFT JOIN adr h ON h.ID = a.Hersteller_ID");
            }
            // the template's main picture (v13), shown for a box without its own
            if schema.has_col(super::fachraster::KINDS, "Foto_ID") {
                cols.push_str(", a.Foto_ID AS vorlage_foto_id");
            }
        }
    }
    let mut rows = db.query(
        &format!(
            "SELECT x.ID, x.ID_ID, x.Bezeichnung, x.Nummer, x.Lagerort, x.Groesse, x.Barcode, x.Status, x.Foto_ID, x.PosX, x.PosY, x.Info{cols}, \
             (SELECT COUNT(*) FROM bauteilkiste k WHERE k.Kiste_ID = x.ID) AS eintraege, \
             (SELECT COALESCE(SUM(k.Menge), 0) FROM bauteilkiste k WHERE k.Kiste_ID = x.ID) AS menge \
             FROM kiste x{join} ORDER BY x.Bezeichnung"
        ),
        &[],
    )
    .await?;
    // value of each box and how many of its places with stock have a price
    let values = super::stockvalue::place_values(db, super::stockvalue::Scope::All, super::stockvalue::Detail::Value).await?;
    let totals: std::collections::HashMap<Option<i64>, super::stockvalue::Totals> =
        super::stockvalue::box_totals(&values).into_iter().map(|b| (b.kiste_id, b.summe)).collect();
    for r in rows.iter_mut() {
        let t = totals.get(&r.int("id")).cloned().unwrap_or_default();
        r.insert("wert".into(), Value::Float(t.wert));
        r.insert("plaetze_bestand".into(), Value::Int(t.plaetze));
        r.insert("plaetze_bepreist".into(), Value::Int(t.plaetze_bepreist));
        // designations as an object {"43": "ESP8266"} (none: an empty one)
        if r.contains_key("fachnamen") {
            let names = super::fachraster::parse_names(r.text("fachnamen").as_deref());
            let m: serde_json::Map<String, serde_json::Value> = names.into_iter().map(|(k, v)| (k.to_string(), serde_json::Value::String(v))).collect();
            r.insert("fachnamen".into(), Value::Json(serde_json::Value::Object(m)));
        }
        effective_photo(r);
    }
    // flagged as reserve store (ElagER's own data, see domain::reserve)
    super::reserve::annotate_boxes(db, &mut rows).await?;
    Ok(rows)
}

/// The picture a box shows: its own main picture, else its template's (shown
/// only: nothing is copied, `Foto_ID` of the box stays empty, so EleLa sees no
/// change and a new template picture shows at once on all its boxes).
/// `foto_id_effektiv` and `foto_herkunft` (`kiste` | `vorlage`), both null
/// without a picture.
fn effective_photo(r: &mut Row) {
    let pos = |k: &str| r.int(k).filter(|f| *f > 0);
    let (id, from) = match (pos("foto_id"), pos("vorlage_foto_id")) {
        (Some(f), _) => (Value::Int(f), Value::Text("kiste".into())),
        (None, Some(f)) => (Value::Int(f), Value::Text("vorlage".into())),
        (None, None) => (Value::Null, Value::Null),
    };
    r.insert("foto_id_effektiv".into(), id);
    r.insert("foto_herkunft".into(), from);
}

/// Contents of one box (or of entries without a box when `id` is None), each
/// entry with its price per piece, price source, supplier and value
/// (`preis_stueck`, `preis_quelle`, `lieferant`, `wert`, see [`super::stockvalue`]).
pub async fn box_contents(db: &Db, id: Option<i64>) -> Result<Vec<Row>> {
    let (cond, params) = match id {
        Some(i) => ("k.Kiste_ID = ?", vec![Value::Int(i)]),
        None => ("k.Kiste_ID IS NULL", vec![]),
    };
    let mut rows = db.query(
        &format!(
            "SELECT k.*, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, g.Bezeichnung AS gehause, v.ArtikelNr AS artikelnr, \
             b.Foto_ID AS bauteil_foto_id, v.Foto_ID AS variante_foto_id, g.Foto_ID AS gehause_foto_id \
             FROM bauteilkiste k \
             LEFT JOIN bauteil b ON b.ID = k.Bauteil_ID \
             LEFT JOIN bauteilvariante v ON v.ID = k.BauteilVariante_ID \
             LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
             WHERE {cond} ORDER BY k.Lagernr, k.LagerPosY, k.LagerPosX, b.Bezeichnung"
        ),
        &params,
    )
    .await?;
    let mut values: std::collections::HashMap<i64, super::stockvalue::PlaceValue> =
        super::stockvalue::place_values(db, super::stockvalue::Scope::Box(id.unwrap_or(0)), super::stockvalue::Detail::Counts)
            .await?
            .into_iter()
            .map(|p| (p.bauteilkiste_id, p))
            .collect();
    super::reserve::annotate_places(db, &mut rows).await?;
    // per variant: reserved for confirmed order confirmations and free
    super::ab_reservation::annotate(db, &mut rows, "bauteilvariante_id").await?;
    for r in rows.iter_mut() {
        let Some(p) = r.int("id").and_then(|i| values.remove(&i)) else { continue };
        r.insert("preis_stueck".into(), Value::from(p.preis_stueck));
        r.insert("preis_quelle".into(), Value::from(p.preis_quelle));
        r.insert("lieferant".into(), Value::from(p.lieferant));
        r.insert("wert".into(), Value::Float(p.wert));
        r.insert("inventur".into(), Value::from(p.inventur));
    }
    Ok(rows)
}

/// Family path of a package type: EleLa writes families into `gehause.Typ`
/// separated by "/" (e.g. "IC/DIP"). Segments trimmed, empty ones dropped.
pub fn family_path(typ: &str) -> Vec<String> {
    typ.split('/').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// Is `typ` the family `family` or one of its sub-families? (case-insensitive)
pub fn in_family(typ: &str, family: &[String]) -> bool {
    let p = family_path(typ);
    p.len() >= family.len() && p.iter().zip(family).all(|(a, b)| a.to_lowercase() == b.to_lowercase())
}

pub async fn packages(db: &Db, q: Option<&str>, family: Option<&str>) -> Result<Vec<Row>> {
    let mut sql = "SELECT g.ID, g.Bezeichnung, g.Typ, g.Normbez, g.Herstellerbez, g.Pins, g.Raster, g.SMD, g.Foto_ID, g.Status, \
                   (SELECT COUNT(*) FROM bauteilvariante v WHERE v.Gehause_ID = g.ID) AS varianten FROM gehause g"
        .to_string();
    let mut p = vec![];
    if let Some(q) = q.filter(|q| !q.trim().is_empty()) {
        sql.push_str(" WHERE LOWER(g.Bezeichnung) LIKE ? OR LOWER(g.Typ) LIKE ? OR LOWER(g.Normbez) LIKE ?");
        p = vec![super::like(q), super::like(q), super::like(q)];
    }
    sql.push_str(" ORDER BY g.Bezeichnung");
    let mut rows = db.query(&sql, &p).await?;
    filter_group(&mut rows, "typ", family);
    Ok(rows)
}

/// Build only from the constants below: table and column go into SQL text.
/// A column holding "/"-separated group paths: package families in `gehause.Typ`,
/// knowledge categories in `wissen.Thema` (EleLa columns, so EleLa keeps working).
#[derive(Debug, Clone, Copy)]
pub struct Grouping {
    pub table: &'static str,
    pub col: &'static str,
    /// the rows, plural, for messages ("Gehäuse")
    pub rows: &'static str,
    /// one group, for messages ("Familie")
    pub group: &'static str,
}

pub const PACKAGE_FAMILIES: Grouping = Grouping { table: "gehause", col: "typ", rows: "Gehäuse", group: "Familie" };
pub const KNOWLEDGE_TOPICS: Grouping = Grouping { table: "wissen", col: "thema", rows: "Wissenseinträge", group: "Kategorie" };

/// Keeps the rows of group `group` (sub-groups included); "" = rows without a group.
/// Matched in Rust: segments are trimmed and compared with Unicode case folding
/// (SQLite's LOWER only folds ASCII).
fn filter_group(rows: &mut Vec<Row>, col: &str, group: Option<&str>) {
    let Some(f) = group else { return };
    let f = family_path(f);
    if f.is_empty() {
        rows.retain(|r| family_path(&r.text(col).unwrap_or_default()).is_empty());
    } else {
        rows.retain(|r| in_family(&r.text(col).unwrap_or_default(), &f));
    }
}

/// A package family or knowledge category (node of the tree built from a [`Grouping`] column).
#[derive(Debug, Serialize)]
pub struct Family {
    /// Full path, e.g. "IC/DIP" (also the id in the GUI's tree).
    pub id: String,
    pub bezeichnung: String,
    /// Packages directly in this family.
    pub anzahl: i64,
    /// Including sub-families.
    pub anzahl_gesamt: i64,
    pub children: Vec<Family>,
}

/// Family tree of the packages. Spelling of the first occurrence wins
/// ("ic/dip" and "IC/DIP" are one family).
pub async fn package_families(db: &Db) -> Result<Vec<Family>> {
    group_tree(db, PACKAGE_FAMILIES).await
}

/// The tree of the groups in column `g` (see [`package_families`]).
pub async fn group_tree(db: &Db, g: Grouping) -> Result<Vec<Family>> {
    let (t, c) = (g.table, g.col);
    let rows = db.query(&format!("SELECT {c}, COUNT(*) AS n FROM {t} GROUP BY {c} ORDER BY {c}"), &[]).await?;
    let mut root: Vec<Family> = Vec::new();
    for r in rows {
        let path = family_path(&r.text(c).unwrap_or_default());
        let n = r.int("n").unwrap_or(0);
        let mut level = &mut root;
        let mut id = String::new();
        for (i, seg) in path.iter().enumerate() {
            let pos = match level.iter().position(|f| f.bezeichnung.to_lowercase() == seg.to_lowercase()) {
                Some(p) => p,
                None => {
                    let fid = if id.is_empty() { seg.clone() } else { format!("{id}/{seg}") };
                    level.push(Family { id: fid, bezeichnung: seg.clone(), anzahl: 0, anzahl_gesamt: 0, children: vec![] });
                    level.len() - 1
                }
            };
            let node = &mut level[pos];
            node.anzahl_gesamt += n;
            if i + 1 == path.len() {
                node.anzahl += n;
            }
            id = node.id.clone();
            level = &mut node.children;
        }
    }
    fn sort(v: &mut [Family]) {
        v.sort_by_key(|f| f.bezeichnung.to_lowercase());
        for f in v {
            sort(&mut f.children);
        }
    }
    sort(&mut root);
    Ok(root)
}

/// Puts packages `ids` into family `family` (path like "Bedrahtet/DIP"; ""
/// = without family). Creates the family if new. Returns the number changed.
pub async fn set_package_family(db: &Db, actor: &Actor, ids: &[i64], family: &str) -> Result<i64> {
    set_group(db, actor, PACKAGE_FAMILIES, ids, family).await
}

/// Puts rows `ids` into group `group` of column `g` (see [`set_package_family`]).
pub async fn set_group(db: &Db, actor: &Actor, g: Grouping, ids: &[i64], group: &str) -> Result<i64> {
    let (t, c) = (g.table, g.col);
    if ids.is_empty() {
        return Err(invalid(format!("Keine {} ausgewählt", g.rows)));
    }
    let path = family_path(group).join("/");
    let mut tx = db.begin(&actor.user).await?;
    let v = if path.is_empty() { tx.schema.coerce(t, c, Value::Null) } else { Value::Text(path.clone()) };
    if let Some((_, max)) = too_long(&tx.schema, t, c, &v) {
        return Err(invalid(format!("{} '{path}' ist länger als {max} Zeichen", g.group)));
    }
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let rows = crud::lock_ids(&mut tx, t, &ids).await?;
    // all or nothing: a missing row stops the whole assignment
    if rows.len() < ids.len() {
        return Err(not_found(format!("{} der {} {} gibt es nicht", ids.len() - rows.len(), ids.len(), g.rows)));
    }
    let mut n = 0;
    for r in rows {
        let id = r.int("id").unwrap_or(0);
        // unchanged rows keep their change date
        let cur = r.text(c).unwrap_or_default();
        if cur == path || (path.is_empty() && cur.trim().is_empty()) {
            continue;
        }
        crud::update(&mut tx, t, id, &crate::data! {c => v.clone()}).await?;
        n += 1;
    }
    tx.commit().await?;
    Ok(n)
}

/// Renames or moves a family: every package whose type is `from` or below it
/// gets `to` instead of that prefix ("DIP" → "IC/DIP" moves DIP under IC;
/// "" as `to` takes the family away). Returns the number of changed packages.
pub async fn rename_package_family(db: &Db, actor: &Actor, from: &str, to: &str) -> Result<i64> {
    rename_group(db, actor, PACKAGE_FAMILIES, from, to).await
}

/// Renames or moves a group of column `g` (see [`rename_package_family`]).
pub async fn rename_group(db: &Db, actor: &Actor, g: Grouping, from: &str, to: &str) -> Result<i64> {
    let (t, c) = (g.table, g.col);
    let from_p = family_path(from);
    let to_p = family_path(to);
    if from_p.is_empty() {
        return Err(invalid(format!("{} fehlt", g.group)));
    }
    if to_p.len() > from_p.len() && in_family(&to_p.join("/"), &from_p) {
        return Err(invalid(format!("Eine {} kann nicht unter sich selbst liegen", g.group)));
    }
    let mut tx = db.begin(&actor.user).await?;
    // locked: a row edited at the same time is not overwritten (PostgreSQL/MySQL)
    let rows = crud::lock_where(&mut tx, t, "1 = 1", &[]).await?;
    let (mut found, mut n) = (false, 0);
    for r in rows {
        let typ = r.text(c).unwrap_or_default();
        if !in_family(&typ, &from_p) {
            continue;
        }
        found = true;
        let rest = &family_path(&typ)[from_p.len()..];
        let new: Vec<String> = to_p.iter().chain(rest).cloned().collect();
        let joined = new.join("/");
        // unchanged rows keep their change date (no spurious sync traffic)
        if joined == typ || (joined.is_empty() && typ.trim().is_empty()) {
            continue;
        }
        let v = if new.is_empty() { tx.schema.coerce(t, c, Value::Null) } else { Value::Text(joined.clone()) };
        if let Some((_, max)) = too_long(&tx.schema, t, c, &v) {
            let what = if c == "typ" { "Typ" } else { g.group };
            return Err(invalid(format!("{what} '{joined}' wäre länger als {max} Zeichen")));
        }
        let id = r.int("id").unwrap_or(0);
        crud::update(&mut tx, t, id, &crate::data! {c => v}).await?;
        n += 1;
    }
    if !found {
        return Err(not_found(format!("{} '{}' gibt es nicht", g.group, from_p.join("/"))));
    }
    tx.commit().await?;
    Ok(n)
}

pub async fn addresses(db: &Db, q: Option<&str>, role: Option<&str>) -> Result<Vec<Row>> {
    let mut wh = Vec::new();
    let mut p = vec![];
    if let Some(q) = q.filter(|q| !q.trim().is_empty()) {
        wh.push("(LOWER(a.Bezeichnung) LIKE ? OR LOWER(a.Firma) LIKE ? OR LOWER(a.Ort) LIKE ?)".to_string());
        p = vec![super::like(q), super::like(q), super::like(q)];
    }
    match role {
        Some("lieferant") => wh.push("a.Lieferant <> 0".into()),
        Some("hersteller") => wh.push("a.Hersteller <> 0".into()),
        Some("kunde") => wh.push("a.Kunde <> 0".into()),
        _ => {}
    }
    let w = if wh.is_empty() { String::new() } else { format!("WHERE {}", wh.join(" AND ")) };
    db.query(
        &format!(
            "SELECT a.ID, a.ID_ID, a.Bezeichnung, a.Firma, a.Strasse, a.PLZ, a.Ort, a.Land, a.Name, a.Telefon, a.EMail, \
             a.Internet, a.KundNr, a.Lieferant, a.Hersteller, a.Kunde, a.Gesperrt, a.Rabatt, a.Bewertung, a.Foto_ID, a.Status \
             FROM adr a {w} ORDER BY a.Bezeichnung"
        ),
        &p,
    )
    .await
}

/// Knowledge entries; `topic`: category path (sub-categories included), "" = without category.
pub async fn knowledge(db: &Db, q: Option<&str>, topic: Option<&str>) -> Result<Vec<Row>> {
    let mut sql = "SELECT ID, Bezeichnung, Thema, Beschreibung, Status, Handbuch, AendDatum FROM wissen".to_string();
    let mut p = vec![];
    if let Some(q) = q.filter(|q| !q.trim().is_empty()) {
        sql.push_str(" WHERE LOWER(Bezeichnung) LIKE ? OR LOWER(Thema) LIKE ? OR LOWER(Beschreibung) LIKE ?");
        p = vec![super::like(q), super::like(q), super::like(q)];
    }
    sql.push_str(" ORDER BY Thema, Bezeichnung");
    let mut rows = db.query(&sql, &p).await?;
    filter_group(&mut rows, "thema", topic);
    Ok(rows)
}

fn check_generic(table: &str) -> Result<&'static str> {
    GENERIC_TABLES
        .iter()
        .find(|(t, _)| *t == table)
        .map(|(_, c)| *c)
        .ok_or_else(|| invalid(format!("Tabelle {table} ist hier nicht bearbeitbar")))
}

pub async fn generic_get(db: &Db, table: &str, id: i64) -> Result<Row> {
    check_generic(table)?;
    let r = crud::get(db, table, id)
        .await?
        .ok_or_else(|| not_found(format!("{table} #{id} nicht gefunden")))?;
    Ok(if table == "adr" { strip_secrets(r) } else { r })
}

pub async fn generic_save(db: &Db, actor: &Actor, table: &str, id: Option<i64>, mut data: Data) -> Result<i64> {
    let required = prepare_generic(table, id, &mut data)?;
    let mut tx = db.begin(&actor.user).await?;
    let saved = async {
        let id = generic_save_tx(&mut tx, table, id, &mut data).await?;
        tx.commit().await?;
        Ok(id)
    }
    .await;
    // Safety net under check_unique_name: a concurrent save of the same name, or
    // a collation that compares differently (MySQL: "Muller" = "Müller").
    saved.map_err(|e| match is_unique_violation(&e) {
        true => {
            let name = data.get(required).and_then(Value::to_text);
            let what = if table == "adr" { "Adresse " } else { "" };
            match name {
                Some(n) => super::conflict(format!("{what}'{n}' existiert bereits (von der Datenbank abgelehnt)")),
                None => super::conflict("Doppelter Eintrag – von der Datenbank abgelehnt"),
            }
        }
        false => e,
    })
}

/// A box through the generic endpoints (`/t/kiste`). Its template
/// (`kistenart_id`) is no column of `kiste` but kept with the box's layout
/// (`elager_fachraster`): it is applied like `PUT /boxes/{id}/raster` (and the
/// MCP tool `set_box_grid` with `box_kind_id`), a template with a grid brings
/// its grid along. Missing: the template stays; null: cleared. Before, the
/// field was silently dropped.
pub async fn save_box(db: &Db, actor: &Actor, id: Option<i64>, mut data: Data) -> Result<i64> {
    use super::fachraster::{self, LayoutInput};
    let kind = match data.shift_remove("kistenart_id") {
        None => return generic_save(db, actor, "kiste", id, data).await,
        Some(Value::Null | Value::NullOf(_)) => None,
        Some(v) => Some(
            super::parts::whole(&v)
                .filter(|k| *k > 0)
                .ok_or_else(|| invalid("kistenart_id: die Nummer einer Kistenvorlage oder null"))?,
        ),
    };
    let kinds_here = {
        let s = db.schema().await;
        s.has_col(fachraster::TABLE, "Kistenart_ID") && s.has_table(fachraster::KINDS)
    };
    if !kinds_here {
        // nothing to clear without the extension; a template asked for is refused, not dropped
        if kind.is_some() {
            return Err(invalid("Kistenvorlagen gibt es erst mit der ElagER-Erweiterung v7 (Server neu starten)"));
        }
        return generic_save(db, actor, "kiste", id, data).await;
    }
    match id {
        Some(id) => {
            // the box's fields and its template in one transaction
            let kiste = (!data.is_empty()).then(|| serde_json::Value::Object(data.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()));
            fachraster::save(db, actor, id, &LayoutInput { kistenart_id: Some(kind), kiste, ..Default::default() }).await?;
            Ok(id)
        }
        None => {
            let Some(k) = kind else { return generic_save(db, actor, "kiste", None, data).await };
            if crud::get(db, fachraster::KINDS, k).await?.is_none() {
                return Err(not_found(format!("Kistenvorlage #{k} nicht gefunden")));
            }
            let id = generic_save(db, actor, "kiste", None, data).await?;
            if let Err(e) = fachraster::save(db, actor, id, &LayoutInput { kistenart_id: Some(Some(k)), ..Default::default() }).await {
                // no new box without the template it was asked for
                if let Err(d) = generic_delete(db, actor, "kiste", id).await {
                    return Err(e.context(format!("Kiste #{id} wurde ohne Vorlage angelegt ({d:#})")));
                }
                return Err(e);
            }
            Ok(id)
        }
    }
}

/// Checks before a generic save that need no database: the table may be
/// edited here, secret address columns are dropped, the name is trimmed and
/// not empty (present for a new row). Returns the name column.
pub fn prepare_generic(table: &str, id: Option<i64>, data: &mut Data) -> Result<&'static str> {
    let required = check_generic(table)?;
    if table == "adr" {
        // Logins and bank details stay EleLa's business: never set or cleared from here.
        data.retain(|k, _| !SECRET_COLUMNS.contains(&k.as_str()));
    }
    // Names are stored trimmed ("Reichelt " and "Reichelt" are the same entry).
    if let Some(v) = data.get_mut(required) {
        if let Some(s) = v.to_text() {
            *v = Value::Text(s.trim().to_string());
        }
        if v.to_text().unwrap_or_default().is_empty() {
            return Err(invalid("Bezeichnung darf nicht leer sein"));
        }
    } else if id.is_none() {
        return Err(invalid("Bezeichnung fehlt"));
    }
    Ok(required)
}

/// The checks and the write of [`generic_save`] inside a transaction the caller
/// commits (`fachraster::save` stores a box with its template in one go), after
/// [`prepare_generic`].
pub async fn generic_save_tx(tx: &mut crate::db::Tx, table: &str, id: Option<i64>, data: &mut Data) -> Result<i64> {
    let required = check_generic(table)?;
    // the main picture only through the picture groups (photos::assign): a raw
    // Foto_ID could name another row's picture, which that row's change or
    // delete would then move or remove (MCP strips it before and assigns it)
    if data.contains_key("foto_id") {
        return Err(invalid("Feld foto_id: das Hauptbild wird über die Bilder gesetzt (/api/photos/…/main bzw. set_photo)"));
    }
    if let Some(col) = data.iter().find_map(|(k, v)| too_long(&tx.schema, table, k, v)) {
        return Err(invalid(format!("Feld {}: höchstens {} Zeichen", col.0, col.1)));
    }
    if table == "adr" {
        // check digits of VAT id, IBAN, BIC (format-only warnings: MCP reports them)
        super::validate::check_address(data)?;
    }
    check_unique_name(tx, table, required, id, data).await?;
    check_parent(tx, table, id, data).await?;
    if table == super::fachraster::KINDS {
        super::fachraster::check_template(tx, id, data).await?;
    }
    if table == "elager_drucker" || table == "elager_medium" {
        super::printers::check_values(table, data)?;
    }
    if table == "elager_drucker" {
        super::printers::check_usage(tx, id, data).await?;
        super::printers::check_feed(data)?;
    }
    Ok(match id {
        Some(id) => {
            crud::update(tx, table, id, data).await?;
            id
        }
        None => crud::insert(tx, table, data).await?,
    })
}

/// Self-referencing trees (`ID_ID`: categories, addresses, boxes): a new
/// parent must exist and must not be the entry itself or one below it.
/// NULL or 0 means top level.
async fn check_parent(tx: &mut crate::db::Tx, table: &str, id: Option<i64>, data: &mut Data) -> Result<()> {
    if !matches!(table, "tree_typ" | "adr" | "kiste") {
        return Ok(());
    }
    let parent = match data.get("id_id") {
        None | Some(Value::Null | Value::NullOf(_)) => return Ok(()),
        Some(v) => super::parts::whole(v).ok_or_else(|| invalid("Übergeordneter Eintrag muss eine Nummer sein"))?,
    };
    // stored as checked
    data.insert("id_id".into(), Value::Int(parent));
    if parent == 0 {
        return Ok(());
    }
    let mut cur = Some(parent);
    // same depth the category tree shows (parts::type_tree)
    for _ in 0..32 {
        let Some(p) = cur else { return Ok(()) };
        if Some(p) == id {
            return Err(invalid("Ein Eintrag kann nicht unter sich selbst oder einem seiner Untereinträge liegen"));
        }
        // The chain is locked so that the parent cannot be deleted meanwhile and two
        // crossing moves (A under B, B under A) cannot both pass. A new row only needs
        // the parent to stay (share lock); a move locks the whole chain for update –
        // on PostgreSQL FOR KEY SHARE would not conflict with the other move's update
        // where ID_ID is no key column (kiste).
        let row = if p == parent && id.is_none() { crud::lock_ref(tx, table, p).await? } else { crud::lock_row(tx, table, p).await? };
        let Some(row) = row else {
            if p == parent {
                return Err(invalid(format!("Übergeordneter Eintrag #{parent} gibt es nicht")));
            }
            // a dangling parent further up ends the chain (shown at the top)
            return Ok(());
        };
        cur = row.get("id_id").and_then(Value::as_i64).filter(|x| *x != 0 && *x != p);
    }
    Err(invalid("Baum zu tief oder mit Kreis – übergeordneten Eintrag prüfen"))
}

/// Column name and limit if text `v` is longer than column `col` of `table`
/// allows (`VARCHAR(n)` in the connected schema, counted in characters).
pub fn too_long(schema: &crate::db::Schema, table: &str, col: &str, v: &Value) -> Option<(String, usize)> {
    let Value::Text(s) = v else { return None };
    let c = schema.table(table)?.col(col)?;
    let max = c.max_len?;
    (s.chars().count() > max).then(|| (c.name.clone(), max))
}

/// Unique index / primary key violation (PostgreSQL 23505, MySQL 1062,
/// SQLite SQLITE_CONSTRAINT_UNIQUE/PRIMARYKEY) anywhere in the error chain.
fn is_unique_violation(e: &anyhow::Error) -> bool {
    e.chain().any(|c| match c.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::Database(d)) => d.kind() == sqlx::error::ErrorKind::UniqueViolation,
        _ => false,
    })
}

/// EleLa's unique indexes on Bezeichnung (kiste, gehause, bauteilverwandt; adr and
/// tree_typ per parent `ID_ID`), checked case-insensitively with Unicode rules
/// (SQLite's LOWER only folds ASCII) so the user gets a clear message instead of
/// an index error. Runs whenever the name or (adr, tree_typ) the parent changes.
async fn check_unique_name(tx: &mut crate::db::Tx, table: &str, required: &str, id: Option<i64>, data: &Data) -> Result<()> {
    let is_adr = table == "adr";
    let per_parent = matches!(table, "adr" | "tree_typ");
    if !matches!(table, "kiste" | "gehause" | "bauteilverwandt" | "adr" | "tree_typ" | "elager_medium" | "wissen") {
        return Ok(());
    }
    if !data.contains_key(required) && !(per_parent && data.contains_key("id_id")) {
        return Ok(());
    }
    let stored = match id {
        Some(i) => crud::get_tx(tx, table, i).await?,
        None => None,
    };
    let Some(name) = data
        .get(required)
        .and_then(Value::to_text)
        .or_else(|| stored.as_ref().and_then(|r| r.text(required)))
    else {
        return Ok(());
    };
    let key = name.trim().to_lowercase();
    // label media and knowledge pages: only a new name is checked, so rows that
    // are duplicates already (no unique index before, EleLa data) stay editable
    if matches!(table, "elager_medium" | "wissen") && stored.as_ref().and_then(|r| r.text(required)).is_some_and(|b| b.trim().to_lowercase() == key) {
        return Ok(());
    }
    let mut sql = format!("SELECT ID, Bezeichnung FROM {table} WHERE ID <> ?");
    let mut p = vec![Value::Int(id.unwrap_or(-1))];
    if per_parent {
        let parent = match data.get("id_id") {
            Some(v) => v.as_i64(),
            None => stored.as_ref().and_then(|r| r.int("id_id")),
        };
        sql.push_str(" AND COALESCE(ID_ID, 0) = ?");
        p.push(Value::Int(parent.unwrap_or(0)));
    }
    let dup = tx
        .query(&sql, &p)
        .await?
        .into_iter()
        .find(|r| r.text("bezeichnung").is_some_and(|b| b.trim().to_lowercase() == key));
    if let Some(d) = dup {
        let what = if is_adr { "Adresse " } else { "" };
        return Err(super::conflict(format!("{what}'{name}' existiert bereits (#{})", d.int("id").unwrap_or(0))));
    }
    Ok(())
}

/// A reference that blocks deleting a row: table, column, extra condition,
/// German label for one and for several rows.
type Ref = (&'static str, &'static str, &'static str, &'static str, &'static str);

/// Everything in EleLa that points at a row of `table` (by `ID`).
fn references(table: &str) -> &'static [Ref] {
    match table {
        "kiste" => &[
            ("bauteilkiste", "Kiste_ID", "", "Lagerplatz", "Lagerplätze"),
            ("kiste", "ID_ID", "", "Unterkiste", "Unterkisten"),
            ("projekt", "Kiste_ID", "", "Projekt", "Projekte"),
            ("projekt", "BKiste_ID", "", "Projekt (Bestückungskiste)", "Projekte (Bestückungskiste)"),
            ("projekteinzel", "Kiste_ID", "", "Einzelgerät", "Einzelgeräte"),
        ],
        "gehause" => &[("bauteilvariante", "Gehause_ID", "", "Variante", "Varianten")],
        // only layouts of boxes that still exist (EleLa deletes boxes without
        // knowing ElagER's rows), as box_kinds counts them
        "elager_kistenart" => &[(
            "elager_fachraster",
            "Kistenart_ID",
            "EXISTS (SELECT 1 FROM kiste x WHERE x.ID = elager_fachraster.Kiste_ID AND (elager_fachraster.Kiste_GUID IS NULL OR elager_fachraster.Kiste_GUID = x.IDGUID))",
            "Kiste",
            "Kisten",
        )],
        "elager_medium" => &[
            ("elager_drucker", "Medium_ID", "", "Drucker", "Drucker"),
            ("elager_etikett", "Medium_ID", "", "Etikett", "Etiketten"),
        ],
        "adr" => &[
            ("bauteiladr", "Adr_ID", "", "Lieferantenangebot", "Lieferantenangebote"),
            ("bauteilvariante", "Adr_ID", "", "Variante (als Hersteller)", "Varianten (als Hersteller)"),
            ("bestellen", "Lief1_Adr_ID", "", "Bestellung (Lieferant 1)", "Bestellungen (Lieferant 1)"),
            ("bestellen", "Lief2_Adr_ID", "", "Bestellung (Lieferant 2)", "Bestellungen (Lieferant 2)"),
            ("projekt", "Adr_ID", "", "Projekt (als Kunde)", "Projekte (als Kunde)"),
            ("adr", "ID_ID", "", "Unteradresse (Ansprechpartner)", "Unteradressen (Ansprechpartner)"),
            ("historie", "Adr_ID", "", "Historieneintrag", "Historieneinträge"),
            ("historie", "AdrK_ID", "", "Historieneintrag (Kontakt)", "Historieneinträge (Kontakt)"),
            ("kosten", "Adr_ID", "", "Kostenvoranschlag", "Kostenvoranschläge"),
            ("kosten", "AdrK_ID", "", "Kostenvoranschlag (Kontakt)", "Kostenvoranschläge (Kontakt)"),
            ("opl", "Adr_ID", "", "offener Punkt", "offene Punkte"),
            ("opl", "AdrK_ID", "", "offener Punkt (Kontakt)", "offene Punkte (Kontakt)"),
            ("projekteinzel", "Adr_ID", "", "Einzelgerät", "Einzelgeräte"),
            ("projekteinzel", "AdrK_ID", "", "Einzelgerät (Kontakt)", "Einzelgeräte (Kontakt)"),
            ("foto", "ID_ID", "LOWER(Tabelle) = 'adr'", "Foto", "Fotos"),
            ("elager_kistenart", "Lieferant_ID", "", "Kistenvorlage (als Lieferant)", "Kistenvorlagen (als Lieferant)"),
            ("elager_kistenart", "Hersteller_ID", "", "Kistenvorlage (als Hersteller)", "Kistenvorlagen (als Hersteller)"),
            ("elager_kistenart_angebot", "Lieferant_ID", "", "Kistenvorlagen-Angebot", "Kistenvorlagen-Angebote"),
        ],
        "tree_typ" => &[
            ("bauteil", "tree_typ_ID", "", "Bauteil", "Bauteile"),
            ("tree_typ", "ID_ID", "", "Unterkategorie", "Unterkategorien"),
        ],
        "bauteilverwandt" => &[("bauteilvariante", "BauteilVerwandt_ID", "", "Variante", "Varianten")],
        _ => &[],
    }
}

pub async fn generic_delete(db: &Db, actor: &Actor, table: &str, id: i64) -> Result<()> {
    check_generic(table)?;
    // Refuse deletes that would orphan references (EleLa may have FKs, we always check).
    let mut tx = db.begin(&actor.user).await?;
    // Lock the row first (PostgreSQL/MySQL `FOR UPDATE`; SQLite holds the write
    // lock anyway): writers that reference it and take a share lock on it (new
    // storage entries in a box) wait, so no reference can appear between the
    // check and the delete. Writers without such a lock (e.g. new supplier
    // offers for an address) are not covered yet.
    let lock = match tx.backend {
        crate::db::Backend::Sqlite => "",
        _ => " FOR UPDATE",
    };
    if tx
        .query(&format!("SELECT ID FROM {table} WHERE ID = ?{lock}"), &[Value::Int(id)])
        .await?
        .is_empty()
    {
        return Err(not_found(format!("{table} #{id} nicht gefunden")));
    }
    for (t, c, extra, one, many) in references(table) {
        // Older EleLa schemas lack some tables/columns.
        if !tx.schema.has_col(t, c) || (extra.contains("Tabelle") && !tx.schema.has_col(t, "Tabelle")) {
            continue;
        }
        let cond = if extra.is_empty() { String::new() } else { format!(" AND {extra}") };
        let n = tx
            .scalar(&format!("SELECT COUNT(*) AS n FROM {t} WHERE {c} = ?{cond}"), &[Value::Int(id)])
            .await?
            .as_i64()
            .unwrap_or(0);
        if n > 0 {
            let label = if n == 1 { one } else { many };
            return Err(super::conflict(format!("Wird noch verwendet: {n} {label} ({t})")));
        }
    }
    // The labels of a box (ElagER's own table) go with it.
    if table == "kiste" && tx.schema.has_table("elager_etikett") {
        tx.execute("DELETE FROM elager_etikett WHERE Tabelle = 'kiste' AND Ref_ID = ?", &[Value::Int(id)]).await?;
    }
    if table == "kiste" && tx.schema.has_table(super::fachraster::TABLE) {
        tx.execute("DELETE FROM elager_fachraster WHERE Kiste_ID = ?", &[Value::Int(id)]).await?;
    }
    // labels saved for a printer deleted: back to the printer meant for their
    // kind (an ID handed out again must not take them along)
    if table == "elager_drucker" && tx.schema.has_col("elager_etikett", "Drucker_ID") {
        tx.execute("UPDATE elager_etikett SET Drucker_ID = NULL WHERE Drucker_ID = ?", &[Value::Int(id)]).await?;
    }
    // A box kind: layouts left behind by boxes EleLa deleted no longer point at it.
    if table == super::fachraster::KINDS && tx.schema.has_col(super::fachraster::TABLE, "Kistenart_ID") {
        tx.execute("UPDATE elager_fachraster SET Kistenart_ID = NULL WHERE Kistenart_ID = ?", &[Value::Int(id)]).await?;
    }
    // its supplier offers go with it (the foreign key is not enforced everywhere)
    if table == super::fachraster::KINDS && tx.schema.has_table(super::boxoffers::TABLE) {
        tx.execute("DELETE FROM elager_kistenart_angebot WHERE Kistenart_ID = ?", &[Value::Int(id)]).await?;
    }
    // its pictures (v13) go with it: EleLa knows nothing of them; only the
    // group the template owns, nothing another row uses
    if table == super::fachraster::KINDS {
        super::photos::remove_owned(&mut tx, table, id).await?;
    }
    // Project documents carry EleLa's "Geloescht" flag: mark instead of removing.
    let n = if table == "projektdoku" {
        let mut d = crud::Data::new();
        d.insert("geloescht".into(), Value::Int(1));
        crud::update(&mut tx, table, id, &d).await?
    } else {
        crud::delete(&mut tx, table, id).await?
    };
    if n == 0 {
        return Err(not_found(format!("{table} #{id} nicht gefunden")));
    }
    tx.commit().await?;
    Ok(())
}

/// Photo bytes and MIME type.
pub async fn photo(db: &Db, id: i64) -> Result<Option<(Vec<u8>, String)>> {
    let r = db
        .query_one("SELECT Bild, BildTyp FROM foto WHERE ID = ?", &[Value::Int(id)])
        .await?;
    Ok(r.and_then(|r| {
        let mime = match r.text("bildtyp").unwrap_or_default().to_uppercase().as_str() {
            "PNG" => "image/png",
            "GIF" => "image/gif",
            "BMP" => "image/bmp",
            "SVG" => "image/svg+xml",
            "WEBP" => "image/webp",
            _ => "image/jpeg",
        }
        .to_string();
        match r.get("bild") {
            Some(Value::Blob(b)) if !b.is_empty() => Some((b.clone(), mime)),
            _ => None,
        }
    }))
}

/// Latest changes from the ElagER audit trail (if installed).
pub async fn audit(db: &Db, table: Option<&str>, row_id: Option<i64>, limit: i64) -> Result<Vec<Row>> {
    if !db.schema().await.has_table("elager_audit") {
        return Ok(vec![]);
    }
    let mut wh = Vec::new();
    let mut p = Vec::new();
    if let Some(t) = table {
        wh.push("tabelle = ?");
        p.push(Value::Text(t.to_lowercase()));
    }
    if let Some(r) = row_id {
        wh.push("row_id = ?");
        p.push(Value::Int(r));
    }
    let w = if wh.is_empty() { String::new() } else { format!("WHERE {}", wh.join(" AND ")) };
    db.query(
        &format!("SELECT * FROM elager_audit {w} ORDER BY ts DESC LIMIT {}", limit.clamp(1, 5000)),
        &p,
    )
    .await
}

#[cfg(test)]
mod adr_tests {
    use super::*;
    use crate::data;

    async fn setup() -> (tempfile::TempDir, Db, Actor) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        (dir, db, Actor::new("tester"))
    }

    #[tokio::test]
    async fn create_update_delete_address() {
        let (_dir, db, actor) = setup().await;
        let id = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "Reichelt", "ort" => "Sande", "lieferant" => 1})
            .await
            .unwrap();
        let r = generic_get(&db, "adr", id).await.unwrap();
        assert_eq!(r.text("bezeichnung").as_deref(), Some("Reichelt"));
        assert!(r.text("idguid").is_some_and(|g| g.starts_with('{')), "IDGUID set");
        assert!(addresses(&db, None, Some("lieferant")).await.unwrap().iter().any(|a| a.int("id") == Some(id)));
        assert!(addresses(&db, None, Some("hersteller")).await.unwrap().is_empty());

        generic_save(&db, &actor, "adr", Some(id), data! {"telefon" => "04422 955-333", "hersteller" => 1}).await.unwrap();
        let r = generic_get(&db, "adr", id).await.unwrap();
        assert_eq!(r.text("telefon").as_deref(), Some("04422 955-333"));
        assert_eq!(r.text("ort").as_deref(), Some("Sande"), "untouched field kept");
        assert_eq!(r.int("lieferant"), Some(1));

        // Empty name and duplicates are refused.
        assert!(generic_save(&db, &actor, "adr", Some(id), data! {"bezeichnung" => " "}).await.is_err());
        let e = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "reichelt"}).await.unwrap_err();
        assert!(e.to_string().contains("existiert bereits"), "{e}");

        generic_delete(&db, &actor, "adr", id).await.unwrap();
        assert!(generic_get(&db, "adr", id).await.is_err());
        let audit = audit(&db, Some("adr"), Some(id), 10).await.unwrap();
        assert!(audit.iter().any(|a| a.text("op").as_deref() == Some("D")), "delete journaled by trigger");
    }

    #[tokio::test]
    async fn secrets_are_neither_returned_nor_cleared() {
        let (_dir, db, actor) = setup().await;
        let id = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "Shop"}).await.unwrap();
        db.execute_raw(&format!(
            "UPDATE adr SET Login = 'me', Passwort = 'geheim', WLanPasswort = 'wlan', Bank = 'B', BLZ = '1', \
             Konto = '2', SWIFT = 'S', IBAN = 'DE00' WHERE ID = {id}"
        ))
        .await
        .unwrap();
        let r = generic_get(&db, "adr", id).await.unwrap();
        for c in SECRET_COLUMNS {
            assert!(!r.contains_key(*c), "{c} must not be returned");
        }
        // An edit that sends the secret columns (empty) must not clear them.
        let mut d = data! {"firma" => "Shop GmbH"};
        for c in SECRET_COLUMNS {
            d.insert((*c).to_string(), Value::Null);
        }
        generic_save(&db, &actor, "adr", Some(id), d).await.unwrap();
        let raw = crud::get(&db, "adr", id).await.unwrap().unwrap();
        assert_eq!(raw.text("firma").as_deref(), Some("Shop GmbH"));
        for (c, v) in [("login", "me"), ("passwort", "geheim"), ("wlanpasswort", "wlan"), ("bank", "B"), ("blz", "1"), ("konto", "2"), ("swift", "S"), ("iban", "DE00")] {
            assert_eq!(raw.text(c).as_deref(), Some(v), "{c} kept");
        }
        // Not settable on create either.
        let id2 = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "X", "passwort" => "neu"}).await.unwrap();
        assert!(crud::get(&db, "adr", id2).await.unwrap().unwrap().text("passwort").is_none());
    }

    #[tokio::test]
    async fn delete_refused_when_referenced() {
        let (_dir, db, actor) = setup().await;
        let id = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "Mouser"}).await.unwrap();
        db.execute_raw(&format!("INSERT INTO bauteiladr (ID, Bauteil_ID, Adr_ID) VALUES (1, 1, {id})")).await.unwrap();
        let e = generic_delete(&db, &actor, "adr", id).await.unwrap_err();
        assert!(e.to_string().contains("Wird noch verwendet: 1 Lieferantenangebot ("), "{e}");
        db.execute_raw(&format!("INSERT INTO bauteiladr (ID, Bauteil_ID, Adr_ID) VALUES (2, 1, {id})")).await.unwrap();
        let e = generic_delete(&db, &actor, "adr", id).await.unwrap_err();
        assert!(e.to_string().contains("Wird noch verwendet: 2 Lieferantenangebote ("), "{e}");
        assert!(generic_get(&db, "adr", id).await.is_ok());
    }

    /// Every listed reference of adr and kiste blocks the delete, and only while it exists.
    #[tokio::test]
    async fn every_reference_blocks_delete() {
        let (_dir, db, actor) = setup().await;
        let mut n = 0;
        for table in ["adr", "kiste"] {
            for (t, c, extra, one, _) in references(table) {
                n += 1;
                assert!(db.schema().await.has_col(t, c), "{t}.{c} missing in the reference schema");
                let target = generic_save(&db, &actor, table, None, data! {"bezeichnung" => format!("Ziel {n}")}).await.unwrap();
                let rid = 900 + n;
                let mut cols = vec!["ID".to_string(), c.to_string()];
                let mut vals = vec![rid.to_string(), target.to_string()];
                let filler: &[(&str, &str)] = &[
                    ("Bezeichnung", "'Verweis'"),
                    ("BildTyp", "'JPG'"),
                    ("Bauteil_ID", "1"),
                    ("BauteilVariante_ID", "1"),
                    ("Kistenart_ID", "1"),
                ];
                let schema = db.schema().await.clone();
                for (fc, fv) in filler {
                    if schema.has_col(t, fc) && !fc.eq_ignore_ascii_case(c) {
                        cols.push(fc.to_string());
                        // self references need their own unique name
                        vals.push(if *fc == "Bezeichnung" { format!("'Verweis {n}'") } else { fv.to_string() });
                    }
                }
                if !extra.is_empty() {
                    cols.push("Tabelle".into());
                    vals.push(format!("'{table}'"));
                }
                db.execute_raw(&format!("INSERT INTO {t} ({}) VALUES ({})", cols.join(", "), vals.join(", "))).await.unwrap();
                let e = generic_delete(&db, &actor, table, target).await.unwrap_err();
                assert!(e.to_string().contains(&format!("Wird noch verwendet: 1 {one} ({t})")), "{t}.{c}: {e}");
                db.execute_raw(&format!("DELETE FROM {t} WHERE ID = {rid}")).await.unwrap();
                generic_delete(&db, &actor, table, target).await.unwrap();
            }
        }
        // A photo of another table with the same ID_ID does not count.
        let id = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "Ohne Foto"}).await.unwrap();
        db.execute_raw(&format!("INSERT INTO foto (ID, BildTyp, Tabelle, ID_ID) VALUES (5000, 'JPG', 'bauteil', {id})")).await.unwrap();
        generic_delete(&db, &actor, "adr", id).await.unwrap();
    }

    /// Older schemas without some referencing tables still allow deleting.
    #[tokio::test]
    async fn delete_skips_missing_tables() {
        let (_dir, db, actor) = setup().await;
        db.execute_raw("DROP TABLE historie").await.unwrap();
        db.execute_raw("DROP TABLE opl").await.unwrap();
        db.reload_schema().await.unwrap();
        let id = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "Alt"}).await.unwrap();
        generic_delete(&db, &actor, "adr", id).await.unwrap();
    }

    /// Moving a category below itself or one of its children, or below an
    /// unknown one, is refused; top level (NULL/0) is fine.
    #[tokio::test]
    async fn category_parent_checked() {
        let (_dir, db, actor) = setup().await;
        let a = generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "A"}).await.unwrap();
        let b = generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "B", "id_id" => a}).await.unwrap();
        let c = generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "C", "id_id" => b}).await.unwrap();
        // a parent must be a whole number; it is stored as checked
        for bad in [Value::Text("abc".into()), Value::Float(2.7), Value::Bool(true)] {
            assert!(generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "X", "id_id" => bad.clone()}).await.is_err(), "{bad:?}");
        }
        let d = generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "D", "id_id" => Value::Text(a.to_string())}).await.unwrap();
        assert_eq!(crud::get(&db, "tree_typ", d).await.unwrap().unwrap().int("id_id"), Some(a));
        for p in [a, c] {
            let e = generic_save(&db, &actor, "tree_typ", Some(a), data! {"id_id" => p}).await.unwrap_err();
            assert!(e.to_string().contains("unter sich selbst"), "{e}");
        }
        let e = generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "D", "id_id" => 9999}).await.unwrap_err();
        assert!(e.to_string().contains("gibt es nicht"), "{e}");
        generic_save(&db, &actor, "tree_typ", Some(c), data! {"id_id" => a}).await.unwrap();
        generic_save(&db, &actor, "tree_typ", Some(b), data! {"id_id" => Value::Null}).await.unwrap();
        generic_save(&db, &actor, "tree_typ", Some(c), data! {"id_id" => 0}).await.unwrap();
    }

    #[tokio::test]
    async fn unique_names_trimmed_and_unicode() {
        let (_dir, db, actor) = setup().await;
        let id = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "  Müller Elektronik "}).await.unwrap();
        assert_eq!(crud::get(&db, "adr", id).await.unwrap().unwrap().text("bezeichnung").as_deref(), Some("Müller Elektronik"));
        for dup in ["MÜLLER ELEKTRONIK", "müller elektronik ", "Müller Elektronik"] {
            let e = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => dup}).await.unwrap_err();
            assert!(e.to_string().contains("existiert bereits"), "{dup}: {e}");
        }
        // Same for boxes (no parent).
        generic_save(&db, &actor, "kiste", None, data! {"bezeichnung" => "Schublade Ä"}).await.unwrap();
        assert!(generic_save(&db, &actor, "kiste", None, data! {"bezeichnung" => "schublade ä"}).await.is_err());
        // Saving the own name again is fine.
        generic_save(&db, &actor, "adr", Some(id), data! {"bezeichnung" => "Müller Elektronik"}).await.unwrap();

        // Contact person "Müller Elektronik" under another company is allowed …
        let parent = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "Firma"}).await.unwrap();
        let sub = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "müller elektronik", "id_id" => parent}).await.unwrap();
        // … but moving it to the top level (only ID_ID changes) collides.
        let e = generic_save(&db, &actor, "adr", Some(sub), data! {"id_id" => Value::Null}).await.unwrap_err();
        assert!(e.to_string().contains("existiert bereits"), "{e}");
    }

    /// Categories (tree_typ) are unique per parent, like addresses.
    #[tokio::test]
    async fn unique_categories_per_parent() {
        let (_dir, db, actor) = setup().await;
        let top = generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "Widerstände"}).await.unwrap();
        let e = generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "widerstände "}).await.unwrap_err();
        assert!(e.downcast_ref::<super::super::DomainError>().is_some_and(|d| matches!(d, super::super::DomainError::Conflict(_))), "{e}");
        let sub = generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "SMD", "id_id" => top}).await.unwrap();
        generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "SMD"}).await.unwrap();
        generic_save(&db, &actor, "tree_typ", None, data! {"bezeichnung" => "THT", "id_id" => top}).await.unwrap();
        let e = generic_save(&db, &actor, "tree_typ", Some(sub), data! {"bezeichnung" => "tht"}).await.unwrap_err();
        assert!(e.to_string().contains("existiert bereits"), "{e}");
    }

    /// A unique index the name check does not know about (or a concurrent save)
    /// is reported as German 409, not as raw database error.
    #[tokio::test]
    async fn unique_index_violation_is_a_conflict() {
        let (_dir, db, actor) = setup().await;
        db.execute_raw("CREATE UNIQUE INDEX elager_test_kistenart_ix ON elager_kistenart(Bezeichnung)").await.unwrap();
        generic_save(&db, &actor, "elager_kistenart", None, data! {"bezeichnung" => "Löten"}).await.unwrap();
        let e = generic_save(&db, &actor, "elager_kistenart", None, data! {"bezeichnung" => "Löten"}).await.unwrap_err();
        assert!(e.downcast_ref::<super::super::DomainError>().is_some_and(|d| matches!(d, super::super::DomainError::Conflict(_))), "{e:#}");
        assert_eq!(e.to_string(), "'Löten' existiert bereits (von der Datenbank abgelehnt)");
    }

    /// Texts longer than the VARCHAR column are refused with a German message
    /// (SQLite would store them, EleLa might cut them off).
    #[tokio::test]
    async fn text_length_checked_against_schema() {
        let (_dir, db, actor) = setup().await;
        assert_eq!(db.schema().await.table("adr").unwrap().col("email").unwrap().max_len, Some(50));
        let long = "x".repeat(51);
        let e = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "Lang", "email" => long.clone()}).await.unwrap_err();
        assert_eq!(e.to_string(), "Feld EMail: höchstens 50 Zeichen");
        // 50 characters (umlauts count once) are fine.
        let id = generic_save(&db, &actor, "adr", None, data! {"bezeichnung" => "Lang", "email" => "ä".repeat(50)}).await.unwrap();
        let e = generic_save(&db, &actor, "adr", Some(id), data! {"bezeichnung" => "y".repeat(101)}).await.unwrap_err();
        assert!(e.to_string().contains("höchstens 100 Zeichen"), "{e}");
    }

    /// Optional (`ELAGER_TEST_PG_URL`, EleLa schema): save, length check,
    /// duplicate and locked delete on PostgreSQL; removes what it created.
    #[tokio::test]
    async fn generic_save_and_delete_pg() {
        let Some(url) = std::env::var("ELAGER_TEST_PG_URL").ok().filter(|u| !u.is_empty()) else { return };
        let db = Db::connect(crate::db::ConnectOptions { url, readonly: false, create: false }).await.unwrap();
        let actor = Actor::new("adr-pg-test");
        let name = format!("adr-pg-test-{}", std::process::id());
        let id = generic_save(&db, &actor, "kiste", None, data! {"bezeichnung" => name.clone()}).await.unwrap();
        let dup = generic_save(&db, &actor, "kiste", None, data! {"bezeichnung" => name.to_uppercase()}).await;
        let long = generic_save(&db, &actor, "kiste", Some(id), data! {"bezeichnung" => "z".repeat(101)}).await;
        let del = generic_delete(&db, &actor, "kiste", id).await;
        let left = crud::get(&db, "kiste", id).await.unwrap();
        if left.is_some() {
            db.execute_raw(&format!("DELETE FROM kiste WHERE ID = {id}")).await.unwrap();
        }
        assert!(dup.unwrap_err().to_string().contains("existiert bereits"));
        assert!(long.unwrap_err().to_string().contains("höchstens"));
        del.unwrap();
        assert!(left.is_none());
    }

    #[tokio::test]
    async fn delete_unknown_row_is_not_found() {
        let (_dir, db, actor) = setup().await;
        let e = generic_delete(&db, &actor, "kiste", 4711).await.unwrap_err();
        assert_eq!(e.to_string(), "kiste #4711 nicht gefunden");
    }

    #[tokio::test]
    async fn package_families_tree_filter_rename() {
        let (_dir, db, actor) = setup().await;
        for (name, typ) in [("DIP8", Some("IC/DIP")), ("DIP14", Some("ic / dip")), ("SO8", Some("IC/SO")), ("LQFP", Some("IC")), ("DO-35", Some("Diode")), ("Lose", None)] {
            let mut d = data! {"bezeichnung" => name};
            if let Some(t) = typ {
                d.insert("typ".into(), Value::Text(t.into()));
            }
            generic_save(&db, &actor, "gehause", None, d).await.unwrap();
        }
        let tree = package_families(&db).await.unwrap();
        let names: Vec<&str> = tree.iter().map(|f| f.bezeichnung.as_str()).collect();
        assert_eq!(names, vec!["Diode", "IC"]);
        let ic = &tree[1];
        assert_eq!((ic.anzahl, ic.anzahl_gesamt), (1, 4));
        assert_eq!(ic.children.iter().map(|f| (f.id.as_str(), f.anzahl)).collect::<Vec<_>>(), vec![("IC/DIP", 2), ("IC/SO", 1)]);
        let n = |r: Vec<Row>| r.len();
        assert_eq!(n(packages(&db, None, Some("IC")).await.unwrap()), 4);
        assert_eq!(n(packages(&db, None, Some("ic/dip")).await.unwrap()), 2);
        assert_eq!(n(packages(&db, None, Some("")).await.unwrap()), 1);
        assert_eq!(n(packages(&db, None, Some("IC/DI")).await.unwrap()), 0, "no prefix match inside a segment");
        // move DIP out of IC, then refuse a loop and unknown families
        assert_eq!(rename_package_family(&db, &actor, "IC/DIP", "THT/DIP").await.unwrap(), 2);
        assert_eq!(n(packages(&db, None, Some("THT")).await.unwrap()), 2);
        assert!(rename_package_family(&db, &actor, "THT", "THT/x").await.is_err());
        assert!(rename_package_family(&db, &actor, "Gibtsnicht", "X").await.is_err());
        // several packages into a (new) family at once
        let dip8 = crud::get(&db, "gehause", 1).await.unwrap().unwrap().int("id").unwrap();
        assert_eq!(set_package_family(&db, &actor, &[dip8], " Bedrahtet / DIP ").await.unwrap(), 1);
        assert_eq!(crud::get(&db, "gehause", dip8).await.unwrap().unwrap().text("typ").as_deref(), Some("Bedrahtet/DIP"));
        assert_eq!(set_package_family(&db, &actor, &[dip8], "Bedrahtet/DIP").await.unwrap(), 0, "unchanged");
        assert!(set_package_family(&db, &actor, &[dip8, 99_999], "X").await.is_err());
        assert_eq!(crud::get(&db, "gehause", dip8).await.unwrap().unwrap().text("typ").as_deref(), Some("Bedrahtet/DIP"), "all or nothing");
        assert!(set_package_family(&db, &actor, &[], "X").await.is_err());
        // the same package twice is still one package
        assert_eq!(set_package_family(&db, &actor, &[dip8, dip8], "Doppelt").await.unwrap(), 1);
        set_package_family(&db, &actor, &[dip8], "Bedrahtet/DIP").await.unwrap();
        set_package_family(&db, &actor, &[dip8], "THT/DIP").await.unwrap();
        // nothing to change: no stamps, 0 changed
        let before = crud::get(&db, "gehause", 1).await.unwrap().unwrap().text("aenddatum");
        assert_eq!(rename_package_family(&db, &actor, "THT/DIP", "THT/DIP").await.unwrap(), 0);
        assert_eq!(crud::get(&db, "gehause", 1).await.unwrap().unwrap().text("aenddatum"), before);
        assert_eq!(rename_package_family(&db, &actor, "Diode", "").await.unwrap(), 1);
        assert_eq!(n(packages(&db, None, Some("")).await.unwrap()), 2);
    }

    #[tokio::test]
    async fn knowledge_topics_tree_filter_rename() {
        let (_dir, db, actor) = setup().await;
        for (name, thema) in [("Quarz oder Oszillator", Some("Bauteile/Quarze")), ("Löten", Some("Werkstatt")), ("ESD", Some("bauteile")), ("Notiz", None)] {
            let mut d = data! {"bezeichnung" => name};
            if let Some(t) = thema {
                d.insert("thema".into(), Value::Text(t.into()));
            }
            generic_save(&db, &actor, "wissen", None, d).await.unwrap();
        }
        let tree = group_tree(&db, KNOWLEDGE_TOPICS).await.unwrap();
        assert_eq!(tree.iter().map(|f| (f.id.as_str(), f.anzahl_gesamt)).collect::<Vec<_>>(), vec![("Bauteile", 2), ("Werkstatt", 1)]);
        assert_eq!(tree[0].children[0].id, "Bauteile/Quarze");
        let n = |r: Vec<Row>| r.len();
        assert_eq!(n(knowledge(&db, None, None).await.unwrap()), 4);
        assert_eq!(n(knowledge(&db, None, Some("Bauteile")).await.unwrap()), 2);
        assert_eq!(n(knowledge(&db, None, Some("")).await.unwrap()), 1);
        assert_eq!(n(knowledge(&db, Some("quarz"), Some("Bauteile")).await.unwrap()), 1);
        // the package families are not touched
        assert!(package_families(&db).await.unwrap().is_empty());
        let notiz = knowledge(&db, Some("Notiz"), None).await.unwrap()[0].int("id").unwrap();
        assert_eq!(set_group(&db, &actor, KNOWLEDGE_TOPICS, &[notiz], " Werkstatt / Notizen ").await.unwrap(), 1);
        assert_eq!(n(knowledge(&db, None, Some("Werkstatt")).await.unwrap()), 2);
        assert_eq!(rename_group(&db, &actor, KNOWLEDGE_TOPICS, "Werkstatt", "Labor").await.unwrap(), 2);
        assert_eq!(crud::get(&db, "wissen", notiz).await.unwrap().unwrap().text("thema").as_deref(), Some("Labor/Notizen"));
        let e = rename_group(&db, &actor, KNOWLEDGE_TOPICS, "Gibtsnicht", "X").await.unwrap_err();
        assert_eq!(e.to_string(), "Kategorie 'Gibtsnicht' gibt es nicht");
        let e = set_group(&db, &actor, KNOWLEDGE_TOPICS, &[], "X").await.unwrap_err();
        assert_eq!(e.to_string(), "Keine Wissenseinträge ausgewählt");
    }
}
