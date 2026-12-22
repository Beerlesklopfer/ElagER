// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Bauteile, Varianten (Gehäuse/Verpackung), Typ-Baum, Lieferanten-Zuordnung.

use super::{codes, invalid, like, not_found, Actor, Page};
use crate::db::crud::{self, Data};
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Verfügbarer Bestand einer Variante `v` wie EleLa ihn rechnet: ohne
/// gesperrte Lagereinträge und ohne Projekt-/Bestückerkisten.
pub fn avail_sql(variant_expr: &str) -> String {
    format!(
        "(SELECT COALESCE(SUM(k.Menge), 0) FROM bauteilkiste k LEFT JOIN kiste o ON o.ID = k.Kiste_ID \
         WHERE k.BauteilVariante_ID = {variant_expr} \
         AND (k.Status IS NULL OR k.Status NOT IN {}) \
         AND (o.Status IS NULL OR o.Status NOT IN {}))",
        codes::KISTE_EINTRAG_NICHT_VERFUEGBAR,
        codes::KISTE_NICHT_VERFUEGBAR
    )
}

// ---------------------------------------------------------------------------
// Typ-Baum
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Clone)]
pub struct TypeNode {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub bezeichnung: String,
    pub foto_id: Option<i64>,
    /// Bauteile direkt in diesem Typ.
    pub anzahl: i64,
    /// Bauteile inkl. Untertypen.
    pub anzahl_gesamt: i64,
    pub children: Vec<TypeNode>,
}

pub async fn type_rows(db: &Db) -> Result<Vec<Row>> {
    db.query(
        "SELECT t.ID, t.ID_ID, t.Bezeichnung, t.Foto_ID, \
         (SELECT COUNT(*) FROM bauteil b WHERE b.tree_typ_ID = t.ID) AS anzahl \
         FROM tree_typ t ORDER BY t.Bezeichnung",
        &[],
    )
    .await
}

pub async fn type_tree(db: &Db) -> Result<Vec<TypeNode>> {
    let rows = type_rows(db).await?;
    let ids: HashSet<i64> = rows.iter().filter_map(|r| r.int("id")).collect();
    let mut by_parent: HashMap<Option<i64>, Vec<&Row>> = HashMap::new();
    for r in &rows {
        // Verwaiste Einträge (Elternteil gelöscht) werden zur Wurzel.
        let p = r.int("id_id").filter(|p| ids.contains(p) && Some(*p) != r.int("id"));
        by_parent.entry(p).or_default().push(r);
    }
    fn build(
        parent: Option<i64>,
        by_parent: &HashMap<Option<i64>, Vec<&Row>>,
        depth: usize,
    ) -> Vec<TypeNode> {
        if depth > 32 {
            return vec![];
        }
        by_parent
            .get(&parent)
            .map(|v| {
                v.iter()
                    .map(|r| {
                        let id = r.int("id").unwrap_or(0);
                        let children = build(Some(id), by_parent, depth + 1);
                        let anzahl = r.int("anzahl").unwrap_or(0);
                        TypeNode {
                            id,
                            parent_id: parent,
                            bezeichnung: r.text("bezeichnung").unwrap_or_default(),
                            foto_id: r.int("foto_id"),
                            anzahl,
                            anzahl_gesamt: anzahl + children.iter().map(|c| c.anzahl_gesamt).sum::<i64>(),
                            children,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    Ok(build(None, &by_parent, 0))
}

/// Alle Typ-IDs unterhalb (inkl.) eines Typs.
pub async fn type_with_descendants(db: &Db, id: i64) -> Result<Vec<i64>> {
    let rows = type_rows(db).await?;
    let mut out = vec![id];
    let mut i = 0;
    while i < out.len() && out.len() < 10_000 {
        let cur = out[i];
        for r in &rows {
            if r.int("id_id") == Some(cur) {
                if let Some(c) = r.int("id") {
                    if !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
        }
        i += 1;
    }
    Ok(out)
}

/// Pfad eines Typs, z. B. "Transistor > N-Mosfet".
pub async fn type_path(db: &Db, id: i64) -> Result<String> {
    let rows = type_rows(db).await?;
    let mut parts = Vec::new();
    let mut cur = Some(id);
    let mut guard = 0;
    while let Some(c) = cur {
        guard += 1;
        if guard > 32 {
            break;
        }
        match rows.iter().find(|r| r.int("id") == Some(c)) {
            Some(r) => {
                parts.push(r.text("bezeichnung").unwrap_or_default());
                cur = r.int("id_id");
            }
            None => break,
        }
    }
    parts.reverse();
    Ok(parts.join(" > "))
}

// ---------------------------------------------------------------------------
// Bauteil-Liste
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub struct PartFilter {
    /// Typ inkl. Untertypen.
    pub typ: Option<i64>,
    /// Freitext; mehrere Wörter = alle müssen passen. Durchsucht Bauteil,
    /// Varianten (Bezeichnung, Artikel-Nr., Barcode, EAN, SMD-Code) und Bestell-Nr.
    pub q: Option<String>,
    /// Nur Bauteile mit Lagerbestand > 0.
    pub nur_bestand: Option<bool>,
    /// Nur Bauteile mit unterschrittener Mindestmenge.
    pub unter_min: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub async fn list_parts(db: &Db, f: &PartFilter) -> Result<Page> {
    let mut wh: Vec<String> = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    if let Some(t) = f.typ {
        let ids = type_with_descendants(db, t).await?;
        wh.push(format!(
            "b.tree_typ_ID IN ({})",
            ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")
        ));
    }
    if let Some(q) = f.q.as_deref().filter(|q| !q.trim().is_empty()) {
        for w in q.split_whitespace().take(8) {
            wh.push(
                "(LOWER(b.Bezeichnung) LIKE ? OR LOWER(b.Beschreibung) LIKE ? OR LOWER(b.Info) LIKE ? OR EXISTS (\
                   SELECT 1 FROM bauteilvariante v WHERE v.Bauteil_ID = b.ID AND (\
                   LOWER(v.Bezeichnung) LIKE ? OR LOWER(v.ArtikelNr) LIKE ? OR LOWER(v.ArtikelNr2) LIKE ? \
                   OR LOWER(v.Barcode) LIKE ? OR LOWER(v.EAN) LIKE ? OR LOWER(v.SMD_Text) LIKE ? OR LOWER(v.BezKurz) LIKE ? OR LOWER(v.Info) LIKE ?)) \
                 OR EXISTS (SELECT 1 FROM bauteiladr a WHERE a.Bauteil_ID = b.ID AND LOWER(a.BestellNr) LIKE ?))"
                    .into(),
            );
            for _ in 0..12 {
                params.push(like(w));
            }
        }
    }
    let menge = "(SELECT COALESCE(SUM(k.Menge), 0) FROM bauteilkiste k WHERE k.Bauteil_ID = b.ID)";
    if f.nur_bestand.unwrap_or(false) {
        wh.push(format!("{menge} > 0"));
    }
    if f.unter_min.unwrap_or(false) {
        wh.push(
            "EXISTS (SELECT 1 FROM bauteilkiste k WHERE k.Bauteil_ID = b.ID AND k.MengeMin > 0 AND k.MengeMin >= COALESCE(k.Menge, 0))"
                .into(),
        );
    }
    let where_sql = if wh.is_empty() { String::new() } else { format!("WHERE {}", wh.join(" AND ")) };
    let total = db
        .scalar(&format!("SELECT COUNT(*) AS n FROM bauteil b {where_sql}"), &params)
        .await?
        .as_i64()
        .unwrap_or(0);
    let limit = f.limit.unwrap_or(200).clamp(1, 5000);
    let offset = f.offset.unwrap_or(0).max(0);
    let sql = format!(
        "SELECT b.ID, b.Bezeichnung, b.Beschreibung, b.tree_typ_ID, t.Bezeichnung AS typ, b.Foto_ID, b.Info, b.Kennz, b.AendDatum, \
         (SELECT COUNT(*) FROM bauteilvariante v WHERE v.Bauteil_ID = b.ID) AS varianten, \
         {menge} AS menge, \
         (SELECT COUNT(*) FROM bauteilkiste k WHERE k.Bauteil_ID = b.ID AND k.MengeMin > 0 AND k.MengeMin >= COALESCE(k.Menge, 0)) AS unter_min \
         FROM bauteil b LEFT JOIN tree_typ t ON t.ID = b.tree_typ_ID {where_sql} \
         ORDER BY b.Bezeichnung LIMIT {limit} OFFSET {offset}"
    );
    let mut rows = db.query(&sql, &params).await?;
    // material reserved by confirmed order confirmations (ElagER's own data)
    super::ab_reservation::annotate_parts(db, &mut rows).await?;
    Ok(Page { total, rows })
}

// ---------------------------------------------------------------------------
// Bauteil-Detail
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct PartDetail {
    pub bauteil: Row,
    pub typ_pfad: String,
    pub varianten: Vec<Row>,
    pub lager: Vec<Row>,
    pub lieferanten: Vec<Row>,
    pub bewegungen: Vec<Row>,
    pub fotos: Vec<Row>,
    pub projekte: Vec<Row>,
    pub bestellungen: Vec<Row>,
    /// datasheets of the part and its variants (ElagER extension v11), metadata only
    pub datenblaetter: Vec<Row>,
    pub menge_gesamt: f64,
}

pub async fn variant_rows(db: &Db, where_sql: &str, params: &[Value]) -> Result<Vec<Row>> {
    db.query(
        &format!(
            "SELECT v.*, g.Bezeichnung AS gehause, g.Foto_ID AS gehause_foto_id, h.Bezeichnung AS hersteller, b.Bezeichnung AS bauteil, \
             (SELECT COALESCE(SUM(k.Menge), 0) FROM bauteilkiste k WHERE k.BauteilVariante_ID = v.ID) AS menge, \
             {} AS menge_verfuegbar, \
             (SELECT COALESCE(SUM(k.MengeMin), 0) FROM bauteilkiste k WHERE k.BauteilVariante_ID = v.ID) AS menge_min \
             FROM bauteilvariante v \
             LEFT JOIN bauteil b ON b.ID = v.Bauteil_ID \
             LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
             LEFT JOIN adr h ON h.ID = v.Adr_ID \
             WHERE {where_sql} ORDER BY v.Bezeichnung, g.Bezeichnung",
            avail_sql("v.ID")
        ),
        params,
    )
    .await
}

pub async fn part_detail(db: &Db, id: i64) -> Result<PartDetail> {
    let p = [Value::Int(id)];
    let bauteil = db
        .query_one(
            "SELECT b.*, t.Bezeichnung AS typ FROM bauteil b LEFT JOIN tree_typ t ON t.ID = b.tree_typ_ID WHERE b.ID = ?",
            &p,
        )
        .await?
        .ok_or_else(|| not_found(format!("Bauteil #{id} nicht gefunden")))?;
    let typ_pfad = match bauteil.int("tree_typ_id") {
        Some(t) => type_path(db, t).await?,
        None => String::new(),
    };
    let mut varianten = variant_rows(db, "v.Bauteil_ID = ?", &p).await?;
    // reserved for confirmed order confirmations and free (ElagER's own data)
    super::ab_reservation::annotate(db, &mut varianten, "id").await?;
    let mut lager = db
        .query(
            "SELECT k.*, x.Bezeichnung AS kiste, x.Lagerort AS lagerort, v.Bezeichnung AS variante, g.Bezeichnung AS gehause, \
             v.Foto_ID AS variante_foto_id, g.Foto_ID AS gehause_foto_id \
             FROM bauteilkiste k \
             LEFT JOIN kiste x ON x.ID = k.Kiste_ID \
             LEFT JOIN bauteilvariante v ON v.ID = k.BauteilVariante_ID \
             LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
             WHERE k.Bauteil_ID = ? ORDER BY v.Bezeichnung, x.Bezeichnung, k.Lagernr",
            &p,
        )
        .await?;
    // maximum quantity and reserve places (ElagER's own data, see domain::reserve)
    super::reserve::annotate_places(db, &mut lager).await?;
    let lieferanten = db
        .query(
            "SELECT a.*, l.Bezeichnung AS lieferant, l.Internet AS lieferant_internet, v.Bezeichnung AS variante \
             FROM bauteiladr a \
             LEFT JOIN adr l ON l.ID = a.Adr_ID \
             LEFT JOIN bauteilvariante v ON v.ID = a.BauteilVariante_ID \
             WHERE a.Bauteil_ID = ? ORDER BY v.Bezeichnung, l.Bezeichnung, a.EPMenge",
            &p,
        )
        .await?;
    let bewegungen = db
        .query(
            "SELECT w.*, v.Bezeichnung AS variante, x.Bezeichnung AS kiste FROM bauteilbewegung w \
             LEFT JOIN bauteilvariante v ON v.ID = w.BauteilVariante_ID \
             LEFT JOIN bauteilkiste k ON k.ID = w.BauteilKiste_ID \
             LEFT JOIN kiste x ON x.ID = k.Kiste_ID \
             WHERE w.Bauteil_ID = ? ORDER BY w.Datum DESC, w.ID DESC LIMIT 200",
            &p,
        )
        .await?;
    // EleLa: further pictures point to the main picture (ID_ID = its ID).
    let mains: Vec<String> = std::iter::once(bauteil.int("foto_id"))
        .chain(varianten.iter().map(|v| v.int("foto_id")))
        .flatten()
        .filter(|i| *i > 0)
        .map(|i| i.to_string())
        .collect();
    let mut fotos = if mains.is_empty() {
        vec![]
    } else {
        db.query(
            &format!(
                "SELECT ID, ID_ID, Bezeichnung, Tabelle, BildTyp, BildDatei FROM foto WHERE ID_ID IN ({}) ORDER BY ID",
                mains.join(",")
            ),
            &[],
        )
        .await?
    };
    // Main pictures of part and variants and the package pictures first.
    let mut extra: Vec<i64> = Vec::new();
    if let Some(f) = bauteil.int("foto_id") {
        extra.push(f);
    }
    for v in &varianten {
        for k in ["foto_id", "gehause_foto_id"] {
            if let Some(f) = v.int(k) {
                extra.push(f);
            }
        }
    }
    let have: HashSet<i64> = fotos.iter().filter_map(|f| f.int("id")).collect();
    let missing: Vec<String> = extra
        .iter()
        .filter(|i| !have.contains(i))
        .map(|i| i.to_string())
        .collect();
    if !missing.is_empty() {
        let mut more = db
            .query(
                &format!(
                    "SELECT ID, ID_ID, Bezeichnung, Tabelle, BildTyp, BildDatei FROM foto WHERE ID IN ({})",
                    missing.join(",")
                ),
                &[],
            )
            .await?;
        more.append(&mut fotos);
        fotos = more;
    }
    let projekte = db
        .query(
            &format!("SELECT p.ID, p.Bezeichnung, COUNT(*) AS positionen, SUM(pp.Menge) AS menge \
             FROM projektpos pp JOIN projekt p ON p.ID = pp.Projekt_ID \
             WHERE pp.Bauteil_ID = ? AND pp.ID_ID_Version IS NULL AND COALESCE(pp.Geloescht, 0) = 0 {} \
             GROUP BY p.ID, p.Bezeichnung ORDER BY p.Bezeichnung", super::projects::not_trashed(&*db.schema().await, "p")),
            &p,
        )
        .await?;
    let bestellungen = db
        .query(
            &format!(
                "SELECT o.ID, o.Bezeichnung, o.Menge, o.Status, o.SDatum, o.Auftrag, o.BauteilVariante_ID, l.Bezeichnung AS lieferant \
                 FROM bestellen o LEFT JOIN adr l ON l.ID = o.Lief1_Adr_ID \
                 WHERE o.Bauteil_ID = ? AND (o.Archiv = 0 OR o.Archiv IS NULL) AND o.Status IN {} ORDER BY o.SDatum DESC",
                codes::BEST_OFFEN_SET
            ),
            &p,
        )
        .await?;
    let menge_gesamt = lager.iter().filter_map(|l| l.float("menge")).sum();
    let datenblaetter = super::datasheets::list_of(db, id).await?;
    // counts only with the datasheet table (without the extension they are absent, not 0)
    if super::datasheets::available(&*db.schema().await) {
        super::datasheets::count_per_variant(&mut varianten, &datenblaetter);
    }
    Ok(PartDetail {
        bauteil,
        typ_pfad,
        varianten,
        lager,
        lieferanten,
        bewegungen,
        fotos,
        projekte,
        bestellungen,
        datenblaetter,
        menge_gesamt,
    })
}

// ---------------------------------------------------------------------------
// Anlegen / Ändern
// ---------------------------------------------------------------------------

pub(crate) async fn ensure_unique(tx: &mut crate::db::Tx, table: &str, bez: &str, except: Option<i64>) -> Result<()> {
    let r = tx
        .scalar(
            &format!("SELECT ID FROM {table} WHERE LOWER(Bezeichnung) = LOWER(?) AND ID <> ?"),
            &[Value::Text(bez.to_string()), Value::Int(except.unwrap_or(-1))],
        )
        .await?;
    if let Some(id) = r.as_i64() {
        return Err(super::conflict(format!("'{bez}' existiert bereits ({table} #{id})")));
    }
    Ok(())
}

fn require_text(d: &Data, key: &str, what: &str) -> Result<String> {
    d.get(key)
        .and_then(Value::to_text)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(format!("{what} fehlt")))
}

/// Legt ein Bauteil an. Pflicht: `bezeichnung`, `tree_typ_id`.
pub async fn create_part(db: &Db, actor: &Actor, data: Data) -> Result<i64> {
    let bez = require_text(&data, "bezeichnung", "Bezeichnung")?;
    let Some(typ) = data.get("tree_typ_id").and_then(Value::as_i64) else {
        return Err(invalid("Typ (tree_typ_id) fehlt – jedes Bauteil braucht einen Typ aus dem Typ-Baum"));
    };
    let mut tx = db.begin(&actor.user).await?;
    check_type(&mut tx, typ).await?;
    ensure_unique(&mut tx, "bauteil", &bez, None).await?;
    let id = crud::insert(&mut tx, "bauteil", &data).await?;
    tx.commit().await?;
    Ok(id)
}

/// Whole number of a value (integer, or text/float without fraction).
pub fn whole(v: &Value) -> Option<i64> {
    match v {
        Value::Float(f) if f.fract() != 0.0 => None,
        Value::Text(t) if t.trim().parse::<i64>().is_err() => None,
        Value::Bool(_) => None,
        v => v.as_i64(),
    }
}

/// The category exists (`bauteil.tree_typ_ID` is NOT NULL and must name a `tree_typ` row).
pub(crate) async fn check_type(tx: &mut crate::db::Tx, typ: i64) -> Result<()> {
    // share-locked: the category cannot be deleted before this part is saved
    if crud::lock_ref(tx, "tree_typ", typ).await?.is_none() {
        return Err(invalid(format!("Typ #{typ} gibt es nicht – einen Typ aus dem Typ-Baum wählen")));
    }
    Ok(())
}

pub async fn update_part(db: &Db, actor: &Actor, id: i64, mut data: Data) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    if let Some(v) = data.get("tree_typ_id") {
        let typ = whole(v).ok_or_else(|| invalid("Typ darf nicht leer sein – jedes Bauteil braucht einen Typ (ganze Zahl)"))?;
        check_type(&mut tx, typ).await?;
        // stored as checked (not 2.7 when 2 was checked)
        data.insert("tree_typ_id".into(), Value::Int(typ));
    }
    if let Some(b) = data.get("bezeichnung").and_then(Value::to_text) {
        if b.trim().is_empty() {
            return Err(invalid("Bezeichnung darf nicht leer sein"));
        }
        ensure_unique(&mut tx, "bauteil", &b, Some(id)).await?;
    }
    crud::update(&mut tx, "bauteil", id, &data).await?;
    tx.commit().await?;
    Ok(())
}

/// Löscht ein Bauteil samt Varianten, Lagereinträgen, Lieferanten-Zuordnungen
/// und Bewegungen (wie EleLa). Verweigert, wenn Projekte es verwenden oder
/// noch Bestand vorhanden ist.
pub async fn delete_part(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    super::stock::retrying(|| delete_part_once(db, actor, id)).await
}

async fn delete_part_once(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    // Stock lock: no booking may slip in between the stock check and the delete.
    let mut tx = db.begin_stock(&actor.user).await?;
    // Lock the part first (lock order, see Db::begin_stock): `create_variant`
    // locks it too, so no variant of another process can appear (uncommitted,
    // invisible to the deletes below) and be left behind without its part.
    // Exclusively on PostgreSQL/MySQL: a new order line share-locks the part
    // (orders::create) and must wait here, not hold a lock the DELETE below
    // would wait for.
    let p = [Value::Int(id)];
    let found = if tx.backend == crate::db::Backend::Sqlite {
        crud::lock_row(&mut tx, "bauteil", id).await?.is_some()
    } else {
        !tx.query("SELECT ID FROM bauteil WHERE ID = ? FOR UPDATE", &p).await?.is_empty()
    };
    if !found {
        return Err(not_found(format!("Bauteil #{id} nicht gefunden")));
    }
    // Lock the variants exclusively before counting uses (lock order: part,
    // variants, storage entries; see Db::begin_stock): writers that link
    // positions to a variant hold a key-share lock (crud::lock_ref), which a
    // plain FOR NO KEY UPDATE on PostgreSQL would not wait for.
    let excl = match tx.backend {
        crate::db::Backend::Sqlite => "",
        _ => " FOR UPDATE",
    };
    tx.query(&format!("SELECT ID FROM bauteilvariante WHERE Bauteil_ID = ? ORDER BY ID{excl}"), &p).await?;
    let used = tx
        .scalar("SELECT COUNT(*) AS n FROM projektpos WHERE Bauteil_ID = ?", &p)
        .await?
        .as_i64()
        .unwrap_or(0);
    if used > 0 {
        return Err(super::conflict(format!(
            "Bauteil wird in {used} Projektposition(en) verwendet und kann nicht gelöscht werden"
        )));
    }
    // Rows of this part: those of its variants (whatever Bauteil_ID they carry)
    // and those naming only the part or a variant that is gone (old EleLa
    // data) – not rows of a variant moved elsewhere.
    const OWN: &str = "(BauteilVariante_ID IN (SELECT ID FROM bauteilvariante WHERE Bauteil_ID = ?) \
                       OR (Bauteil_ID = ? AND (BauteilVariante_ID IS NULL OR BauteilVariante_ID NOT IN (SELECT ID FROM bauteilvariante))))";
    let p2 = [Value::Int(id), Value::Int(id)];
    // order lines still to be stored for one of its variants (or the part)
    if tx.schema.has_col("bestellen", "BauteilVariante_ID") {
        let open = tx
            .scalar(
                &format!(
                    "SELECT COUNT(*) AS n FROM bestellen WHERE {OWN} AND Status IN {} AND (Archiv = 0 OR Archiv IS NULL)",
                    codes::BEST_EINZULAGERN_SET
                ),
                &p2,
            )
            .await?
            .as_i64()
            .unwrap_or(0);
        if open > 0 {
            return Err(super::conflict(format!("Bauteil hat {open} offene Bestellposition(en) – erst stornieren oder archivieren")));
        }
    }
    // Variants are locked above, now the storage entries: no booking from
    // another process can add stock between check and delete. The stock is
    // summed from the locked rows themselves.
    let menge: f64 = crud::lock_where(&mut tx, "bauteilkiste", OWN, &p2)
        .await?
        .iter()
        .filter_map(|e| e.float("menge"))
        .sum();
    if menge > 0.0 {
        return Err(super::conflict(format!(
            "Bauteil hat noch {menge} Stück Bestand – erst ausbuchen"
        )));
    }
    // ElagER's CAD file links of the variants (elager_cad, keyed by IDGUID)
    super::cadfiles::delete_for_variants(&mut tx, "Bauteil_ID = ?", &p).await?;
    // the variants' labels (Kanban cards, ElagER's own table) go with them
    if tx.schema.has_table("elager_etikett") {
        tx.execute(
            "DELETE FROM elager_etikett WHERE Tabelle = 'bauteilvariante' AND Ref_ID IN (SELECT ID FROM bauteilvariante WHERE Bauteil_ID = ?)",
            &p,
        )
        .await?;
    }
    for t in ["bauteilbewegung", "bauteiladr", "bauteilkiste"] {
        tx.execute(&format!("DELETE FROM {t} WHERE {OWN}"), &p2).await?;
    }
    tx.execute("DELETE FROM bauteilvariante WHERE Bauteil_ID = ?", &p).await?;
    if crud::delete(&mut tx, "bauteil", id).await? == 0 {
        return Err(not_found(format!("Bauteil #{id} nicht gefunden")));
    }
    tx.commit().await?;
    Ok(())
}

/// Legt eine Variante an. Pflicht: `bauteil_id`. Optional `menge` + `kiste_id`
/// erzeugt direkt einen Lagereintrag mit Lagerbewegung (wie EleLa).
/// The package's picture becomes the variant's ([`package_photo`]).
pub async fn create_variant(db: &Db, actor: &Actor, data: Data) -> Result<i64> {
    create_variant_with(db, actor, data, true).await
}

/// [`create_variant`]; `pkg_photo` false: the caller sets a picture of its own
/// right after (MCP `photo_id`), the package's is not copied first.
pub async fn create_variant_with(db: &Db, actor: &Actor, data: Data, pkg_photo: bool) -> Result<i64> {
    super::stock::retrying(|| create_variant_once(db, actor, data.clone(), pkg_photo)).await
}

async fn create_variant_once(db: &Db, actor: &Actor, mut data: Data, pkg_photo: bool) -> Result<i64> {
    let bauteil_id = data
        .get("bauteil_id")
        .and_then(Value::as_i64)
        .ok_or_else(|| invalid("bauteil_id fehlt"))?;
    let menge = data.shift_remove("menge").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let kiste_id = data.shift_remove("kiste_id").and_then(|v| v.as_i64());
    let menge_min = data.shift_remove("menge_min").and_then(|v| v.as_f64());
    data.entry("smd".into()).or_insert(Value::Int(0));
    data.entry("status".into()).or_insert(Value::Int(0));
    let mut tx = db.begin_stock(&actor.user).await?;
    // Locked, not just read: `delete_part` locks the part before collecting its
    // variants, so it either sees this variant or this waits and finds the
    // part gone.
    if crud::lock_row(&mut tx, "bauteil", bauteil_id).await?.is_none() {
        return Err(not_found(format!("Bauteil #{bauteil_id} nicht gefunden")));
    }
    // Box of the new storage entry: must exist and stay (before the ID locks).
    if let Some(kid) = kiste_id {
        crud::lock_box(&mut tx, kid).await?;
    }
    let id = crud::insert(&mut tx, "bauteilvariante", &data).await?;
    if pkg_photo {
        package_photo(&mut tx, id, None, &data).await?;
    }
    if menge > 0.0 || kiste_id.is_some() || menge_min.is_some() {
        let mut k = crate::data! {
            "bauteil_id" => bauteil_id,
            "bauteilvariante_id" => id,
            "menge" => 0.0,
            "status" => 0,
        };
        if let Some(kid) = kiste_id {
            k.insert("kiste_id".into(), Value::Int(kid));
        }
        if let Some(m) = menge_min {
            k.insert("mengemin".into(), Value::Float(m));
        }
        let kid = crud::insert(&mut tx, "bauteilkiste", &k).await?;
        if menge > 0.0 {
            super::stock::book_in_tx(
                &mut tx,
                actor,
                &super::stock::Booking {
                    bauteilkiste_id: Some(kid),
                    delta: menge,
                    reason: Some("Neuanlage".into()),
                    ..Default::default()
                },
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(id)
}

/// A package new to the variant hands over its picture ([`package_photo`]).
pub async fn update_variant(db: &Db, actor: &Actor, id: i64, data: Data) -> Result<()> {
    update_variant_with(db, actor, id, data, true).await
}

/// [`update_variant`]; `pkg_photo` false: the caller sets a picture of its own
/// right after (MCP `photo_id`), the package's is not copied first.
pub async fn update_variant_with(db: &Db, actor: &Actor, id: i64, data: Data, pkg_photo: bool) -> Result<()> {
    // Storage places, journal, orders and projects keep their own Bauteil_ID:
    // changing it here alone would leave them at the old part.
    if data.contains_key("bauteil_id") {
        return Err(invalid(
            "Das Bauteil einer Variante lässt sich hier nicht ändern – „Variante verschieben“ nimmt Lagerplätze, Journal, Bestellungen und Projekte mit",
        ));
    }
    let mut tx = db.begin(&actor.user).await?;
    // a package given: its picture becomes the variant's (when it changes, see below)
    let old_pkg = match pkg_photo && data.contains_key("gehause_id") {
        true => Some(crud::lock_row(&mut tx, "bauteilvariante", id).await?.and_then(|r| r.int("gehause_id"))),
        false => None,
    };
    crud::update(&mut tx, "bauteilvariante", id, &data).await?;
    if let Some(old) = old_pkg {
        package_photo(&mut tx, id, old, &data).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// "The package picture sets the variant picture, if there is one": after the
/// variant `id` was written with `data`, a package new to it (`old` = the package
/// before) hands its picture over ([`super::photos::take_package_photo`]).
/// A picture given in the same change (`foto_id`) wins.
pub(crate) async fn package_photo(tx: &mut crate::db::Tx, id: i64, old: Option<i64>, data: &Data) -> Result<()> {
    if data.contains_key("foto_id") {
        return Ok(());
    }
    let new = crud::get_tx(tx, "bauteilvariante", id).await?.and_then(|r| r.int("gehause_id")).filter(|g| *g > 0);
    match new {
        Some(g) if Some(g) != old => super::photos::take_package_photo(tx, id, g).await,
        _ => Ok(()),
    }
}

/// EleLa tables whose rows of a variant also carry its part (`Bauteil_ID`).
const VARIANT_ROWS: &[&str] = &[
    "bauteilkiste",
    "bauteiladr",
    "bauteilbewegung",
    "bestellen",
    "projekt",
    "projektpos",
    "projektversion",
    "projektdoku",
    "kostenpos",
    "projekteinzel",
    "storeteile",
];

/// What [`move_variant`] moved.
#[derive(Debug, Serialize)]
pub struct Moved {
    pub variante_id: i64,
    pub from_bauteil_id: i64,
    pub to_bauteil_id: i64,
    /// Rows per table that now name the new part (tables without rows left out).
    pub rows: std::collections::BTreeMap<String, u64>,
}

/// Moves variant `id` to part `to` together with everything that names the
/// variant: storage places, journal, supplier offers, order lines and project
/// rows. The old part stays, even when it has no variant left.
pub async fn move_variant(db: &Db, actor: &Actor, id: i64, to: i64) -> Result<Moved> {
    super::stock::retrying(|| move_variant_once(db, actor, id, to)).await
}

async fn move_variant_once(db: &Db, actor: &Actor, id: i64, to: i64) -> Result<Moved> {
    let mut tx = db.begin_stock(&actor.user).await?;
    let from = crud::get_tx(&mut tx, "bauteilvariante", id)
        .await?
        .ok_or_else(|| not_found(format!("Variante #{id} nicht gefunden")))?
        .int("bauteil_id")
        .ok_or_else(|| invalid(format!("Variante #{id} hat kein Bauteil")))?;
    if from == to {
        return Err(invalid(format!("Variante #{id} gehört schon zu Bauteil #{to}")));
    }
    lock_orders(&mut tx, "BauteilVariante_ID = ?", &[Value::Int(id)]).await?;
    lock_parts(&mut tx, from, to).await?;
    let m = move_in_tx(&mut tx, id, from, to).await?;
    tx.commit().await?;
    Ok(m)
}

async fn variant_ids(tx: &mut crate::db::Tx, part: i64) -> Result<Vec<i64>> {
    let rows = tx.query("SELECT ID FROM bauteilvariante WHERE Bauteil_ID = ? ORDER BY ID", &[Value::Int(part)]).await?;
    Ok(rows.iter().filter_map(|r| r.int("id")).collect())
}

/// Order lines first (lock order of [`Db::begin_stock`]: bestellen → part →
/// variant → storage entry).
async fn lock_orders(tx: &mut crate::db::Tx, cond: &str, params: &[Value]) -> Result<()> {
    if tx.schema.has_col("bestellen", "BauteilVariante_ID") {
        crud::lock_where(tx, "bestellen", cond, params).await?;
    }
    Ok(())
}

/// Lock order: both parts by ID (like delete_part/create_variant lock a part
/// before its variants), then variants (like a booking), then their rows.
async fn lock_parts(tx: &mut crate::db::Tx, a: i64, b: i64) -> Result<()> {
    for p in [a.min(b), a.max(b)] {
        if crud::lock_row(tx, "bauteil", p).await?.is_none() {
            return Err(not_found(format!("Bauteil #{p} nicht gefunden")));
        }
    }
    Ok(())
}

/// Moves one variant; both parts are locked by the caller.
async fn move_in_tx(tx: &mut crate::db::Tx, id: i64, from: i64, to: i64) -> Result<Moved> {
    // Exclusive, like delete_variant: writers that reference the variant hold a
    // key-share lock (crud::lock_ref, new project positions and order lines),
    // which a plain FOR NO KEY UPDATE on PostgreSQL would not wait for.
    let excl = match tx.backend {
        crate::db::Backend::Sqlite => "",
        _ => " FOR UPDATE",
    };
    let v = tx
        .query(&format!("SELECT * FROM bauteilvariante WHERE ID = ?{excl}"), &[Value::Int(id)])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| not_found(format!("Variante #{id} nicht gefunden")))?;
    if v.int("bauteil_id") != Some(from) {
        // moved meanwhile: try again later
        return Err(super::conflict(crate::db::BUSY_MSG));
    }
    let mut rows = std::collections::BTreeMap::new();
    let set = crate::data! {"bauteil_id" => to};
    for t in VARIANT_ROWS {
        if !tx.schema.has_col(t, "BauteilVariante_ID") || !tx.schema.has_col(t, "Bauteil_ID") {
            continue;
        }
        let found = crud::lock_where(tx, t, "BauteilVariante_ID = ?", &[Value::Int(id)]).await?;
        let mut n = 0;
        for r in found {
            if let Some(rid) = r.int("id") {
                n += crud::update(tx, t, rid, &set).await?;
            }
        }
        if n > 0 {
            rows.insert((*t).to_string(), n);
        }
    }
    crud::update(tx, "bauteilvariante", id, &set).await?;
    Ok(Moved { variante_id: id, from_bauteil_id: from, to_bauteil_id: to, rows })
}

/// Moves all variants of part `from` to part `to` in one transaction (merging
/// a duplicate). The emptied part is not deleted.
pub async fn merge_part(db: &Db, actor: &Actor, from: i64, to: i64) -> Result<Vec<Moved>> {
    if from == to {
        return Err(invalid("Bauteil kann nicht mit sich selbst zusammengeführt werden"));
    }
    super::stock::retrying(|| async {
        let mut tx = db.begin_stock(&actor.user).await?;
        let peek = variant_ids(&mut tx, from).await?;
        lock_orders(
            &mut tx,
            "Bauteil_ID = ? OR BauteilVariante_ID IN (SELECT ID FROM bauteilvariante WHERE Bauteil_ID = ?)",
            &[Value::Int(from), Value::Int(from)],
        )
        .await?;
        lock_parts(&mut tx, from, to).await?;
        // the source is locked now: no variant can be added or moved away meanwhile
        let ids = variant_ids(&mut tx, from).await?;
        if ids != peek {
            return Err(super::conflict(crate::db::BUSY_MSG));
        }
        let mut out = Vec::new();
        for v in ids {
            out.push(move_in_tx(&mut tx, v, from, to).await?);
        }
        // rows that name only the part (no variant), and the part's photos
        let set = crate::data! {"bauteil_id" => to};
        for t in VARIANT_ROWS {
            if !tx.schema.has_col(t, "Bauteil_ID") {
                continue;
            }
            // also rows of a variant that is gone (old EleLa data), as delete_part counts them
            let cond = if tx.schema.has_col(t, "BauteilVariante_ID") {
                "Bauteil_ID = ? AND (BauteilVariante_ID IS NULL OR BauteilVariante_ID NOT IN (SELECT ID FROM bauteilvariante))"
            } else {
                "Bauteil_ID = ?"
            };
            for r in crud::lock_where(&mut tx, t, cond, &[Value::Int(from)]).await? {
                if let Some(rid) = r.int("id") {
                    crud::update(&mut tx, t, rid, &set).await?;
                }
            }
        }
        // the part's pictures (EleLa: the main picture is bauteil.Foto_ID,
        // further ones point to it): the target keeps its main picture and
        // takes the source's group under it, else the source's becomes its own
        let src = crud::get_tx(&mut tx, "bauteil", from).await?.and_then(|r| r.int("foto_id")).filter(|f| *f > 0);
        if let Some(f) = src {
            let dst = crud::get_tx(&mut tx, "bauteil", to).await?.and_then(|r| r.int("foto_id")).filter(|f| *f > 0);
            match dst {
                Some(main) => super::photos::rehang(&mut tx, Some(f), main).await?,
                None => {
                    crud::update(&mut tx, "bauteil", to, &crate::data! {"foto_id" => f}).await?;
                }
            }
            let null = tx.schema.coerce("bauteil", "foto_id", Value::Null);
            crud::update(&mut tx, "bauteil", from, &crate::data! {"foto_id" => null}).await?;
        }
        // the part's own datasheets (those of the variants moved with them)
        super::datasheets::move_part_entries(&mut tx, from, to).await?;
        tx.commit().await?;
        Ok(out)
    })
    .await
}

pub async fn delete_variant(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    super::stock::retrying(|| delete_variant_once(db, actor, id)).await
}

async fn delete_variant_once(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    // Stock lock: no booking may slip in between the stock check and the delete.
    let mut tx = db.begin_stock(&actor.user).await?;
    let p = [Value::Int(id)];
    // Lock the variant exclusively before counting its uses: writers that link
    // positions to it hold a key-share lock (crud::lock_ref), which a plain
    // FOR NO KEY UPDATE on PostgreSQL would not wait for.
    let excl = match tx.backend {
        crate::db::Backend::Sqlite => "",
        _ => " FOR UPDATE",
    };
    tx.query(&format!("SELECT ID FROM bauteilvariante WHERE ID = ?{excl}"), &p).await?;
    let used = tx
        .scalar("SELECT COUNT(*) AS n FROM projektpos WHERE BauteilVariante_ID = ?", &p)
        .await?
        .as_i64()
        .unwrap_or(0);
    if used > 0 {
        return Err(super::conflict(format!("Variante wird in {used} Projektposition(en) verwendet")));
    }
    if tx.schema.has_col("bestellen", "BauteilVariante_ID") {
        let open = tx
            .scalar(
                &format!(
                    "SELECT COUNT(*) AS n FROM bestellen WHERE BauteilVariante_ID = ? AND Status IN {} AND (Archiv = 0 OR Archiv IS NULL)",
                    codes::BEST_EINZULAGERN_SET
                ),
                &p,
            )
            .await?
            .as_i64()
            .unwrap_or(0);
        if open > 0 {
            return Err(super::conflict(format!("Variante hat {open} offene Bestellposition(en) – erst stornieren oder archivieren")));
        }
    }
    // Variant is locked above, now its storage entries (lock order, see
    // Db::begin_stock); the stock is summed from the locked rows themselves.
    let menge: f64 = crud::lock_where(&mut tx, "bauteilkiste", "BauteilVariante_ID = ?", &p)
        .await?
        .iter()
        .filter_map(|e| e.float("menge"))
        .sum();
    if menge > 0.0 {
        return Err(super::conflict(format!("Variante hat noch {menge} Stück Bestand – erst ausbuchen")));
    }
    super::cadfiles::delete_for_variants(&mut tx, "ID = ?", &p).await?;
    if tx.schema.has_table("elager_etikett") {
        tx.execute("DELETE FROM elager_etikett WHERE Tabelle = 'bauteilvariante' AND Ref_ID = ?", &p).await?;
    }
    for t in ["bauteilbewegung", "bauteiladr", "bauteilkiste"] {
        tx.execute(&format!("DELETE FROM {t} WHERE BauteilVariante_ID = ?"), &p).await?;
    }
    crud::delete(&mut tx, "bauteilvariante", id).await?;
    tx.commit().await?;
    Ok(())
}

/// Lieferanten-Zuordnung (bauteiladr) anlegen/ändern. EleLa-Regel: VPE, "Ab Menge",
/// "Menge je E-Preis" und Stückelung ≤ 0 werden auf 1 korrigiert;
/// E-Preis (VPE) = E-Preis je Menge (`EPreisM`) / Menge je E-Preis (`MengeEP`).
///
/// Column meaning (verified against EleLa's supplier tab and demo data):
/// `EPMenge` = "Ab Menge" (price tier), `MengeEP` = "Menge je E-Preis".
pub fn normalize_supplier(data: &mut Data, existing: Option<&Row>) {
    for k in ["vpemenge", "epmenge", "mengeep", "divmenge"] {
        if let Some(v) = data.get(k) {
            if v.as_f64().map(|f| f <= 0.0).unwrap_or(false) {
                data.insert(k.into(), Value::Float(1.0));
            }
        }
    }
    // EPreis (per pack) follows "E-Preis je Menge" / "Menge je E-Preis" whenever one of
    // them is part of the change and no explicit EPreis was given. Values missing from a
    // partial update come from the stored row.
    let explicit_price = data.get("epreis").map(|v| !matches!(v, Value::Null)).unwrap_or(false);
    let touches = data.contains_key("epreism") || data.contains_key("mengeep");
    if touches && !explicit_price {
        let pick = |k: &str| data.get(k).or_else(|| existing.and_then(|r| r.get(k))).and_then(Value::as_f64);
        if let (Some(pm), Some(mp)) = (pick("epreism"), pick("mengeep")) {
            if mp > 0.0 {
                data.insert("epreis".into(), Value::Float(pm / mp));
            }
        }
    }
}

/// Deletes a supplier offer. Refused while an order line that is not archived
/// still refers to it (as supplier 1 or 2): change that line's offer first.
pub async fn delete_supplier(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    // exclusive lock first: writers that put the offer on an order line hold a
    // key-share lock (crud::lock_ref), which FOR NO KEY UPDATE would not wait for
    let excl = match tx.backend {
        crate::db::Backend::Sqlite => "",
        _ => " FOR UPDATE",
    };
    if tx.query(&format!("SELECT ID FROM bauteiladr WHERE ID = ?{excl}"), &[Value::Int(id)]).await?.is_empty() {
        return Err(not_found(format!("Angebot #{id} nicht gefunden")));
    }
    let used = tx
        .query(
            "SELECT ID FROM bestellen WHERE (Lief1_BauteilAdr_ID = ? OR Lief2_BauteilAdr_ID = ?) AND COALESCE(Archiv, 0) = 0 ORDER BY ID",
            &[Value::Int(id), Value::Int(id)],
        )
        .await?;
    if !used.is_empty() {
        let ids: Vec<String> = used.iter().filter_map(|r| r.int("id")).map(|i| format!("#{i}")).collect();
        return Err(super::conflict(format!("Angebot #{id} wird in Bestellposition {} verwendet – erst dort ein anderes Angebot wählen", ids.join(", "))));
    }
    crud::delete(&mut tx, "bauteiladr", id).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn upsert_supplier(db: &Db, actor: &Actor, id: Option<i64>, mut data: Data) -> Result<i64> {
    let mut tx = db.begin(&actor.user).await?;
    let existing = match id {
        Some(id) => crud::get_tx(&mut tx, "bauteiladr", id).await?,
        None => None,
    };
    normalize_supplier(&mut data, existing.as_ref());
    let id = match id {
        Some(id) => {
            crud::update(&mut tx, "bauteiladr", id, &data).await?;
            id
        }
        None => {
            for k in ["bauteil_id", "adr_id"] {
                if data.get(k).and_then(Value::as_i64).is_none() {
                    return Err(invalid(format!("{k} fehlt")));
                }
            }
            for (k, d) in [("vpemenge", 1.0), ("epmenge", 1.0), ("mengeep", 1.0), ("divmenge", 1.0)] {
                data.entry(k.into()).or_insert(Value::Float(d));
            }
            crud::insert(&mut tx, "bauteiladr", &data).await?
        }
    };
    tx.commit().await?;
    Ok(id)
}

/// Does the price tier of a supplier offer apply to `quantity`? ("Ab Menge" = `EPMenge`)
pub fn tier_applies(offer: &Row, quantity: f64) -> bool {
    offer.float("epmenge").filter(|m| *m > 0.0).unwrap_or(1.0) <= quantity.max(1.0)
}

/// Discount of an offer in percent: the offer's own when it is > 0, else the
/// supplier's (`adr_rabatt` / `lieferant_rabatt`); 0 or NULL means "not set".
pub fn offer_discount(offer: &Row) -> Option<f64> {
    ["rabatt", "adr_rabatt", "lieferant_rabatt"]
        .iter()
        .filter_map(|k| offer.float(k))
        .find(|r| r.is_finite() && *r > 0.0)
}

/// Effective price per piece of an offer: EPreis is per pack (VPE), minus discount.
pub fn piece_price(offer: &Row) -> f64 {
    let Some(p) = offer.float("epreis") else { return f64::MAX };
    p * (1.0 - offer_discount(offer).unwrap_or(0.0) / 100.0) / pack_size(offer)
}

/// Does the offer have a usable price per piece (finite and > 0)?
pub fn valid_offer(offer: &Row) -> bool {
    let p = piece_price(offer);
    p.is_finite() && p > 0.0 && p < f64::MAX
}

/// Pack size (VPE) of an offer, at least 1.
pub fn pack_size(offer: &Row) -> f64 {
    offer.float("vpemenge").filter(|v| *v > 0.0).unwrap_or(1.0)
}

/// Picks the cheapest offer per piece for `pieces` pieces. Price tiers ("Ab Menge")
/// count order units (packs), like EPreis and `bestellen.Menge`. Offers without
/// a usable price are skipped. Returns the index of the offer and the number of
/// packs to order.
pub fn choose_offer_in(offers: &[Row], pieces: f64) -> Option<(usize, f64)> {
    offers
        .iter()
        .enumerate()
        .filter(|(_, o)| valid_offer(o))
        .map(|(i, o)| (i, o, (pieces.max(1.0) / pack_size(o)).ceil()))
        .filter(|(_, o, packs)| tier_applies(o, *packs))
        .min_by(|a, b| piece_price(a.1).total_cmp(&piece_price(b.1)))
        .map(|(i, _, packs)| (i, packs))
}

/// [`choose_offer_in`] taking the offers: returns the offer itself.
pub fn choose_offer(mut offers: Vec<Row>, pieces: f64) -> Option<(Row, f64)> {
    let (i, packs) = choose_offer_in(&offers, pieces)?;
    Some((offers.swap_remove(i), packs))
}

/// SQL condition excluding offers (`a`) and suppliers (`l`) marked deleted in
/// EleLa (`Geloescht = 1`), for the columns the database has; starts with " AND".
pub fn not_deleted(schema: &crate::db::schema::Schema, offer: &str, supplier: &str) -> String {
    let mut c = String::new();
    if schema.has_col("bauteiladr", "Geloescht") {
        c.push_str(&format!(" AND COALESCE({offer}.Geloescht, 0) = 0"));
    }
    if schema.has_col("adr", "Geloescht") {
        c.push_str(&format!(" AND COALESCE({supplier}.Geloescht, 0) = 0"));
    }
    c
}

/// Bestes Lieferantenangebot einer Variante für eine Stückzahl (Preisstaffel, VPE).
pub async fn best_offer(db: &Db, variant_id: i64, pieces: f64) -> Result<Option<(Row, f64)>> {
    let deleted = not_deleted(&*db.schema().await, "a", "l");
    let rows = db
        .query(
            &format!(
                "SELECT a.*, l.Bezeichnung AS lieferant, l.Rabatt AS lieferant_rabatt FROM bauteiladr a \
                 LEFT JOIN adr l ON l.ID = a.Adr_ID \
                 WHERE a.BauteilVariante_ID = ? AND a.EPreis IS NOT NULL AND (l.Gesperrt = 0 OR l.Gesperrt IS NULL){deleted}"
            ),
            &[Value::Int(variant_id)],
        )
        .await?;
    Ok(choose_offer(rows, pieces))
}

#[cfg(test)]
mod tier_tests {
    use super::*;

    fn offer(epmenge: f64, mengeep: f64) -> Row {
        let mut r = Row::new();
        r.insert("epmenge".into(), Value::Float(epmenge));
        r.insert("mengeep".into(), Value::Float(mengeep));
        r
    }

    #[test]
    fn tier_uses_epmenge_not_mengeep() {
        // Demo data: tiers 1/100/1000 in EPMenge, MengeEP always 1.
        assert!(tier_applies(&offer(1.0, 1.0), 1.0));
        assert!(!tier_applies(&offer(100.0, 1.0), 1.0));
        assert!(!tier_applies(&offer(1000.0, 1.0), 999.0));
        assert!(tier_applies(&offer(1000.0, 1.0), 1000.0));
    }

    #[test]
    fn unit_price_from_price_per_quantity() {
        let mut d = Data::new();
        d.insert("epreism".into(), Value::Float(2.0));
        d.insert("mengeep".into(), Value::Float(100.0));
        d.insert("epmenge".into(), Value::Float(0.0));
        normalize_supplier(&mut d, None);
        assert_eq!(d.get("epreis").and_then(Value::as_f64), Some(0.02));
        assert_eq!(d.get("epmenge").and_then(Value::as_f64), Some(1.0));
    }

    #[test]
    fn null_price_from_form_is_computed() {
        // The GUI form sends empty fields as null.
        let mut d = Data::new();
        d.insert("epreis".into(), Value::Null);
        d.insert("epreism".into(), Value::Float(5.0));
        d.insert("mengeep".into(), Value::Float(10.0));
        normalize_supplier(&mut d, None);
        assert_eq!(d.get("epreis").and_then(Value::as_f64), Some(0.5));
    }

    #[test]
    fn partial_update_uses_stored_values() {
        let mut stored = Row::new();
        stored.insert("epreism".into(), Value::Float(3.0));
        stored.insert("mengeep".into(), Value::Float(100.0));
        stored.insert("epreis".into(), Value::Float(0.03));
        let mut d = Data::new();
        d.insert("epreism".into(), Value::Float(4.0));
        normalize_supplier(&mut d, Some(&stored));
        assert_eq!(d.get("epreis").and_then(Value::as_f64), Some(0.04));
        // An explicit price wins.
        let mut d = Data::new();
        d.insert("epreism".into(), Value::Float(4.0));
        d.insert("epreis".into(), Value::Float(0.05));
        normalize_supplier(&mut d, Some(&stored));
        assert_eq!(d.get("epreis").and_then(Value::as_f64), Some(0.05));
    }

    fn priced(adr: i64, epreis: f64, vpe: f64, ab: f64) -> Row {
        let mut r = offer(ab, 1.0);
        r.insert("adr_id".into(), Value::Int(adr));
        r.insert("epreis".into(), Value::Float(epreis));
        r.insert("vpemenge".into(), Value::Float(vpe));
        r
    }

    #[test]
    fn discount_zero_falls_back_to_supplier_and_invalid_offers_are_skipped() {
        let mut o = priced(1, 10.0, 1.0, 1.0);
        o.insert("adr_rabatt".into(), Value::Float(10.0));
        assert_eq!(piece_price(&o), 9.0, "no offer discount: the supplier's");
        o.insert("rabatt".into(), Value::Float(0.0));
        assert_eq!(piece_price(&o), 9.0, "offer discount 0 = not set");
        o.insert("rabatt".into(), Value::Float(20.0));
        assert_eq!(piece_price(&o), 8.0, "offer discount > 0 wins");
        // free or 100 % discount: no usable price, never chosen
        let mut free = priced(2, 0.0, 1.0, 1.0);
        assert!(!valid_offer(&free));
        free.insert("epreis".into(), Value::Float(5.0));
        free.insert("rabatt".into(), Value::Float(100.0));
        assert!(!valid_offer(&free));
        let (c, _) = choose_offer(vec![free, o.clone()], 1.0).unwrap();
        assert_eq!(c.int("adr_id"), Some(1));
    }

    #[test]
    fn choose_offer_counts_tiers_in_packs_and_compares_per_piece() {
        // Supplier 1: pack of 200 for 1.99 (0.00995/pc). Supplier 2: single pieces 0.02, from 100: 0.012.
        let offers = vec![priced(1, 1.99, 200.0, 1.0), priced(2, 0.02, 1.0, 1.0), priced(2, 0.012, 1.0, 100.0)];
        let (o, packs) = choose_offer(offers.clone(), 150.0).unwrap();
        assert_eq!((o.int("adr_id"), packs), (Some(1), 1.0));
        // Pack price is not compared with piece price: 50 pieces still cheapest per piece at supplier 1.
        let (o, _) = choose_offer(offers.clone(), 50.0).unwrap();
        assert_eq!(o.int("adr_id"), Some(1));
        // Without the pack offer: tier "ab 100" applies only from 100 pieces.
        let only2: Vec<Row> = offers.into_iter().filter(|o| o.int("adr_id") == Some(2)).collect();
        assert_eq!(piece_price(&choose_offer(only2.clone(), 99.0).unwrap().0), 0.02);
        assert_eq!(piece_price(&choose_offer(only2, 100.0).unwrap().0), 0.012);
    }
}
