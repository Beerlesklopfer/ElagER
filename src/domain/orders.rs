// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Bestellwesen (`bestellen`): Vorschlag → bestellt → geliefert → eingelagert.

use super::codes::{self, BEST_EINGELAGERT, BEST_OFFEN, BEST_TEILLIEFERUNG, VARIANTE_GESPERRT};
use super::stock::{book_in_tx, Booking};
use super::{conflict, invalid, not_found, today, Actor};
use crate::db::crud::{self, Data};
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Deserialize)]
pub struct OrderFilter {
    /// true = Archiv anzeigen, false/None = aktuelle Liste.
    pub archiv: Option<bool>,
    /// Statuscodes, z. B. [0,1].
    pub status: Option<Vec<i64>>,
    pub lieferant_id: Option<i64>,
    pub projekt_id: Option<i64>,
    pub variante_id: Option<i64>,
    pub q: Option<String>,
    pub limit: Option<i64>,
    /// Display states ([`DISPLAY`]), derived ones included (`ab_erhalten`, `abgeschlossen`).
    pub anzeige: Option<Vec<String>>,
}

/// Key of each line's display state (`anzeige_status`) in [`list`].
pub const DISPLAY_KEY: &str = "anzeige_status";
/// Derived display states: the EleLa column keeps its code (1 resp. 3) – EleLa
/// itself must never see a value it does not know.
pub const SHOW_AB: &str = "ab_erhalten";
pub const SHOW_DONE: &str = "abgeschlossen";

/// The display states in the order of the order's life (later and cancelled
/// last) with the EleLa code each one stands on.
pub const DISPLAY: &[(&str, i64)] = &[
    ("offen", BEST_OFFEN),
    ("bestellt", codes::BEST_BESTELLT),
    (SHOW_AB, codes::BEST_BESTELLT),
    ("geliefert", codes::BEST_GELIEFERT),
    ("teillieferung", BEST_TEILLIEFERUNG),
    ("eingelagert", BEST_EINGELAGERT),
    (SHOW_DONE, BEST_EINGELAGERT),
    ("spaeter", 4),
    ("storniert", codes::BEST_STORNIERT),
];

/// The display state of EleLa status `code` before anything is derived.
fn base_display(code: i64) -> &'static str {
    DISPLAY.iter().find(|(k, c)| *c == code && *k != SHOW_AB && *k != SHOW_DONE).map(|(k, _)| *k).unwrap_or("unbekannt")
}

/// (line, other id) pairs of `sql` (with `{ids}` for the placeholders of `ids`).
async fn pairs(db: &Db, sql: &str, ids: &[i64]) -> Result<Vec<(i64, i64)>> {
    let mut out = Vec::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        for r in db.query(&sql.replace("{ids}", &marks), &params).await? {
            if let (Some(a), Some(b)) = (r.int("line"), r.int("other")) {
                out.push((a, b));
            }
        }
    }
    Ok(out)
}

/// Order lines of `ids` (status bestellt) with an order confirmation that was
/// received and not set aside (`neu` or `uebernommen`): assigned to the line,
/// or answering the purchase order the line is on.
async fn lines_with_ab(db: &Db, ids: &[i64]) -> Result<std::collections::HashSet<i64>> {
    use crate::db::ddl_orderconf::{POS as AB_POS, TABLE as AB};
    let schema = db.schema().await.clone();
    let mut out = std::collections::HashSet::new();
    if ids.is_empty() || !super::orderconf::available(&schema) {
        return Ok(out);
    }
    let live = format!("a.Status IN ('{}', '{}')", super::orderconf::NEW, super::orderconf::APPLIED);
    let sql = format!("SELECT p.Bestellen_ID AS line, a.ID AS other FROM {AB_POS} p JOIN {AB} a ON a.ID = p.AB_ID WHERE {live} AND p.Bestellen_ID IN ({{ids}})");
    out.extend(pairs(db, &sql, ids).await?.into_iter().map(|(l, _)| l));
    if schema.has_table(super::purchase_order::POS) {
        let sql = format!(
            "SELECT bp.Bestellen_ID AS line, a.ID AS other FROM {} bp JOIN {AB} a ON a.Bestellung_ID = bp.Bestellung_ID WHERE {live} AND bp.Bestellen_ID IN ({{ids}})",
            super::purchase_order::POS
        );
        out.extend(pairs(db, &sql, ids).await?.into_iter().map(|(l, _)| l));
    }
    Ok(out)
}

/// Order lines of `ids` (status eingelagert) that are settled: invoiced in
/// full and paid. The incoming documents of the line – cleared against its
/// receipts on WE/RE (`elager_buchung.Bewegung_ID`), on the purchase order of
/// the line, or naming the line's order number (`Lieferant_Auftrag`, same
/// supplier, compared like `we_re::norm_order`) – discarded and cancelled ones
/// aside: at least one invoice (not only credit notes), every one of them
/// released and `bezahlt` (balance 0). And the line itself is invoiced: its
/// own receipts have nothing open on WE/RE (`we_re::lines_cleared`), or a
/// released final invoice (`Schlussrechnung`) is among its documents. An
/// invoice of the purchase order alone does not settle every line of it
/// (partial invoices).
async fn lines_settled(db: &Db, ids: &[i64]) -> Result<std::collections::HashSet<i64>> {
    use super::incoming as inc;
    use super::we_re::norm_order;
    let schema = db.schema().await.clone();
    let mut out = std::collections::HashSet::new();
    if ids.is_empty() || !inc::available(&schema) {
        return Ok(out);
    }
    let mut links: Vec<(i64, i64)> = Vec::new();
    if super::journal::has_movement(&schema) && super::journal::has_incoming(&schema) && schema.has_table("bauteilbewegung") {
        let sql = format!(
            "SELECT DISTINCT m.Bestellen_ID AS line, j.Eingangsbeleg_ID AS other FROM {} j JOIN bauteilbewegung m ON m.ID = j.Bewegung_ID \
             WHERE j.Eingangsbeleg_ID IS NOT NULL AND m.Bestellen_ID IN ({{ids}})",
            super::journal::TABLE
        );
        links.extend(pairs(db, &sql, ids).await?);
    }
    if schema.has_table(super::purchase_order::POS) {
        let sql = format!(
            "SELECT bp.Bestellen_ID AS line, e.ID AS other FROM {} bp JOIN {} e ON e.Bestellung_ID = bp.Bestellung_ID WHERE bp.Bestellen_ID IN ({{ids}})",
            super::purchase_order::POS,
            inc::TABLE
        );
        links.extend(pairs(db, &sql, ids).await?);
    }
    if inc::has_order_ref(&schema) {
        // the order number is compared in Rust (letters and digits, upper
        // case): no collation mix between EleLa's and ElagER's columns
        let mut wanted: std::collections::HashMap<i64, Vec<(i64, String)>> = std::collections::HashMap::new();
        for chunk in ids.chunks(500) {
            let marks = vec!["?"; chunk.len()].join(", ");
            let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
            let sql = format!(
                "SELECT ID AS id, Auftrag AS auftrag, CASE WHEN UseLief12 = 2 THEN Lief2_Adr_ID ELSE Lief1_Adr_ID END AS adr FROM bestellen WHERE ID IN ({marks})"
            );
            for r in db.query(&sql, &params).await? {
                let a = norm_order(&r.text("auftrag").unwrap_or_default());
                if let (Some(l), Some(adr), false) = (r.int("id"), r.int("adr"), a.is_empty()) {
                    wanted.entry(adr).or_default().push((l, a));
                }
            }
        }
        let adrs: Vec<i64> = wanted.keys().copied().collect();
        for chunk in adrs.chunks(500) {
            let marks = vec!["?"; chunk.len()].join(", ");
            let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
            let sql = format!("SELECT ID AS id, Adr_ID AS adr, Lieferant_Auftrag AS auftrag FROM {} WHERE Lieferant_Auftrag IS NOT NULL AND Adr_ID IN ({marks})", inc::TABLE);
            for r in db.query(&sql, &params).await? {
                let (Some(doc), Some(adr)) = (r.int("id"), r.int("adr")) else { continue };
                let a = norm_order(&r.text("auftrag").unwrap_or_default());
                for (l, _) in wanted.get(&adr).into_iter().flatten().filter(|(_, x)| !a.is_empty() && *x == a) {
                    links.push((*l, doc));
                }
            }
        }
    }
    let mut doc_ids: Vec<i64> = links.iter().map(|(_, d)| *d).collect();
    doc_ids.sort_unstable();
    doc_ids.dedup();
    let docs = inc::docs_by_id(db, &doc_ids).await?;
    let mut by_line: std::collections::HashMap<i64, Vec<&inc::IncomingDoc>> = std::collections::HashMap::new();
    for (l, d) in &links {
        if let Some(doc) = docs.get(d).filter(|x| x.status != inc::DISCARDED && x.status != inc::CANCELLED) {
            let v = by_line.entry(*l).or_default();
            if !v.iter().any(|x| x.id == doc.id) {
                v.push(doc);
            }
        }
    }
    let lines: Vec<i64> = by_line.keys().copied().collect();
    let cleared = super::we_re::lines_cleared(db, &lines).await?;
    for (l, v) in by_line {
        let all_paid = v.iter().all(|d| d.status == inc::RELEASED && d.zahlstatus.as_deref() == Some(inc::PAY_PAID));
        let invoiced = cleared.contains(&l) || v.iter().any(|d| d.schlussrechnung && !d.gutschrift);
        if all_paid && invoiced && v.iter().any(|d| !d.gutschrift) {
            out.insert(l);
        }
    }
    Ok(out)
}

/// Key of the prepayments paid for a line (Vorkasse, v49; decimal text, only when > 0).
pub const PREPAID_KEY: &str = "vorkasse";

/// The prepayments (not cancelled) of the order lines `rows`: on the line, on
/// its purchase order, or of its active supplier with its order number.
async fn prepaid_lines(db: &Db, rows: &[Row]) -> Result<std::collections::HashMap<i64, rust_decimal::Decimal>> {
    let all = super::prepayment::for_orders(db).await?;
    if all.is_empty() || rows.is_empty() {
        return Ok(Default::default());
    }
    let ids: Vec<i64> = rows.iter().filter_map(|r| r.int("id")).collect();
    let mut be: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    if all.iter().any(|p| p.bestellung_id.is_some()) && db.schema().await.has_table(super::purchase_order::POS) {
        let sql = format!(
            "SELECT bp.Bestellen_ID AS line, bp.Bestellung_ID AS other FROM {} bp WHERE bp.Bestellen_ID IN ({{ids}})",
            super::purchase_order::POS
        );
        be.extend(pairs(db, &sql, &ids).await?);
    }
    let lines: Vec<(i64, Option<i64>, Option<String>, Option<i64>)> = rows
        .iter()
        .filter_map(|r| {
            let id = r.int("id")?;
            let pre = if r.int("uselief12") == Some(2) { "lief2_adr_id" } else { "lief1_adr_id" };
            Some((id, r.int(pre).filter(|a| *a > 0), r.text("auftrag"), be.get(&id).copied()))
        })
        .collect();
    Ok(super::prepayment::of_lines(&all, &lines))
}

/// Sets the display state of every row ([`DISPLAY_KEY`]): the EleLa status,
/// `ab_erhalten` for an ordered line with an order confirmation,
/// `abgeschlossen` for a stored line whose supplier invoices are paid.
/// Never written to the database.
pub async fn annotate(db: &Db, rows: &mut [Row]) -> Result<()> {
    let of = |code: i64| rows.iter().filter(|r| r.int("status").unwrap_or(0) == code).filter_map(|r| r.int("id")).collect::<Vec<i64>>();
    let ab = lines_with_ab(db, &of(codes::BEST_BESTELLT)).await?;
    let done = lines_settled(db, &of(BEST_EINGELAGERT)).await?;
    let prepaid = prepaid_lines(db, rows).await?;
    for r in rows.iter_mut() {
        let id = r.int("id").unwrap_or(0);
        let code = r.int("status").unwrap_or(0);
        let show = match code {
            codes::BEST_BESTELLT if ab.contains(&id) => SHOW_AB,
            BEST_EINGELAGERT if done.contains(&id) => SHOW_DONE,
            c => base_display(c),
        };
        r.insert(DISPLAY_KEY.into(), Value::Text(show.into()));
        if let Some(v) = prepaid.get(&id) {
            r.insert(PREPAID_KEY.into(), Value::Text(v.to_string()));
        }
    }
    Ok(())
}

pub async fn list(db: &Db, f: &OrderFilter) -> Result<Vec<Row>> {
    let mut wh = vec![if f.archiv.unwrap_or(false) {
        "o.Archiv <> 0".to_string()
    } else {
        "(o.Archiv = 0 OR o.Archiv IS NULL)".to_string()
    }];
    let mut p: Vec<Value> = Vec::new();
    if let Some(st) = &f.status {
        if !st.is_empty() {
            wh.push(format!(
                "o.Status IN ({})",
                st.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(",")
            ));
        }
    }
    let shown: Option<Vec<String>> = f.anzeige.as_ref().map(|v| v.iter().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect()).filter(|v: &Vec<String>| !v.is_empty());
    if let Some(v) = &shown {
        let mut codes_of: Vec<i64> = Vec::new();
        for k in v {
            let c = DISPLAY.iter().find(|(d, _)| d == k).map(|(_, c)| *c).ok_or_else(|| {
                invalid(format!("Anzeigestatus „{k}“ unbekannt: {}", DISPLAY.iter().map(|(d, _)| *d).collect::<Vec<_>>().join(", ")))
            })?;
            codes_of.push(c);
        }
        codes_of.sort_unstable();
        codes_of.dedup();
        wh.push(format!("o.Status IN ({})", codes_of.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",")));
    }
    if let Some(l) = f.lieferant_id {
        wh.push("(o.Lief1_Adr_ID = ? OR o.Lief2_Adr_ID = ?)".into());
        p.push(Value::Int(l));
        p.push(Value::Int(l));
    }
    if let Some(pr) = f.projekt_id {
        wh.push("o.Projekt_ID = ?".into());
        p.push(Value::Int(pr));
    }
    if let Some(v) = f.variante_id {
        wh.push("o.BauteilVariante_ID = ?".into());
        p.push(Value::Int(v));
    }
    if let Some(q) = f.q.as_deref().filter(|q| !q.trim().is_empty()) {
        wh.push("(LOWER(o.Bezeichnung) LIKE ? OR LOWER(o.Auftrag) LIKE ? OR LOWER(o.Lief1_BestellNr) LIKE ? OR LOWER(o.Lief2_BestellNr) LIKE ?)".into());
        for _ in 0..4 {
            p.push(super::like(q));
        }
    }
    let limit = f.limit.unwrap_or(1000).clamp(1, 10000);
    let mut rows = db.query(
        &format!(
            "SELECT o.*, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, g.Bezeichnung AS gehause, \
             l1.Bezeichnung AS lieferant1, l2.Bezeichnung AS lieferant2, pr.Bezeichnung AS projekt, \
             x.Bezeichnung AS kiste, v.ArtikelNr AS artikelnr, v.ArtikelNr AS v_artikelnr, \
             a1.BestellNr AS a1_bestellnr, a2.BestellNr AS a2_bestellnr, \
             b.Foto_ID AS bauteil_foto_id, v.Foto_ID AS variante_foto_id, g.Foto_ID AS gehause_foto_id \
             FROM bestellen o \
             LEFT JOIN bauteil b ON b.ID = o.Bauteil_ID \
             LEFT JOIN bauteilvariante v ON v.ID = o.BauteilVariante_ID \
             LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
             LEFT JOIN adr l1 ON l1.ID = o.Lief1_Adr_ID \
             LEFT JOIN adr l2 ON l2.ID = o.Lief2_Adr_ID \
             LEFT JOIN bauteiladr a1 ON a1.ID = o.Lief1_BauteilAdr_ID \
             LEFT JOIN bauteiladr a2 ON a2.ID = o.Lief2_BauteilAdr_ID \
             LEFT JOIN projekt pr ON pr.ID = o.Projekt_ID \
             LEFT JOIN bauteilkiste k ON k.ID = o.BauteilKiste_ID \
             LEFT JOIN kiste x ON x.ID = k.Kiste_ID \
             WHERE {} ORDER BY o.Status, l1.Bezeichnung, o.Bezeichnung LIMIT {}",
            wh.join(" AND "),
            // a derived state is filtered below: cut after that
            if shown.is_some() { 10000 } else { limit }
        ),
        &p,
    )
    .await?;
    annotate(db, &mut rows).await?;
    if let Some(v) = &shown {
        rows.retain(|r| r.text(DISPLAY_KEY).is_some_and(|s| v.contains(&s)));
        rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    Ok(rows)
}

#[derive(Debug, Default, Deserialize)]
pub struct NewOrder {
    pub variante_id: i64,
    /// Menge in VPE (Packungen). Ohne Angabe: MengeBestellen der Variante bzw. 1.
    pub quantity: Option<f64>,
    pub projekt_id: Option<i64>,
    pub bauteilkiste_id: Option<i64>,
    /// Lieferant erzwingen (adr.ID); sonst günstigstes Angebot.
    pub lieferant_id: Option<i64>,
    pub bemerkung: Option<String>,
    /// Auch anlegen, wenn die Variante schon offen bestellt ist.
    #[serde(default)]
    pub allow_duplicate: bool,
}

#[derive(Debug, Serialize)]
pub struct OrderCreated {
    pub id: i64,
    pub lieferant: Option<String>,
    pub epreis: Option<f64>,
    pub menge: f64,
}

/// Legt eine Position in der Bestell-Vorschlagliste an (Status „offen“), mit
/// Lieferant 1 = günstigstes Angebot, Lieferant 2 = zweitgünstigstes.
pub async fn create(db: &Db, actor: &Actor, n: &NewOrder) -> Result<OrderCreated> {
    // None: the variant moved between the first read and the lock – once more
    // with fresh data
    for _ in 0..2 {
        if let Some(r) = super::stock::retrying(|| create_once(db, actor, n)).await? {
            return Ok(r);
        }
    }
    Err(conflict(MOVED_MSG))
}

const MOVED_MSG: &str = "Variante wurde gerade zu einem anderen Bauteil verschoben – bitte erneut versuchen";

async fn create_once(db: &Db, actor: &Actor, n: &NewOrder) -> Result<Option<OrderCreated>> {
    let v = crud::get(db, "bauteilvariante", n.variante_id)
        .await?
        .ok_or_else(|| not_found(format!("Variante #{} nicht gefunden", n.variante_id)))?;
    if v.int("status") == Some(VARIANTE_GESPERRT) {
        return Err(conflict("Variante ist gesperrt (Status X) und darf nicht bestellt werden"));
    }
    let bauteil = crud::get(db, "bauteil", v.int("bauteil_id").unwrap_or(0)).await?;
    let menge = n
        .quantity
        .or_else(|| v.float("mengebestellen").filter(|m| *m > 0.0))
        .unwrap_or(1.0);
    if menge <= 0.0 {
        return Err(invalid("Menge muss größer 0 sein"));
    }
    if !n.allow_duplicate {
        let open = db
            .scalar(
                &format!(
                    "SELECT COUNT(*) AS n FROM bestellen WHERE BauteilVariante_ID = ? AND Status IN {} AND (Archiv = 0 OR Archiv IS NULL)",
                    codes::BEST_OFFEN_SET
                ),
                &[Value::Int(n.variante_id)],
            )
            .await?
            .as_i64()
            .unwrap_or(0);
        if open > 0 {
            return Err(conflict(format!(
                "Variante #{} ist bereits {open}x offen bestellt; mit allow_duplicate=true trotzdem anlegen",
                n.variante_id
            )));
        }
    }
    let mut offers = db
        .query(
            "SELECT a.*, l.Bezeichnung AS lieferant, l.Rabatt AS adr_rabatt FROM bauteiladr a \
             LEFT JOIN adr l ON l.ID = a.Adr_ID WHERE a.BauteilVariante_ID = ? AND (l.Gesperrt = 0 OR l.Gesperrt IS NULL)",
            &[Value::Int(n.variante_id)],
        )
        .await?;
    if let Some(l) = n.lieferant_id {
        offers.retain(|o| o.int("adr_id") == Some(l));
        if offers.is_empty() {
            return Err(not_found(format!("Lieferant #{l} hat kein Angebot für Variante #{}", n.variante_id)));
        }
    }
    // Staffel: nur Angebote, deren "ab Menge" (in Bestelleinheiten/VPE, wie `menge`)
    // erreicht ist; Vergleich über den Stückpreis, je Lieferant das günstigste.
    let eff = super::parts::piece_price;
    offers.retain(|o| o.float("epreis").is_some() && super::parts::tier_applies(o, menge));
    offers.sort_by(|a, b| eff(a).partial_cmp(&eff(b)).unwrap_or(std::cmp::Ordering::Equal));
    let mut best: Vec<Row> = Vec::new();
    for o in offers {
        if !best.iter().any(|b| b.int("adr_id") == o.int("adr_id")) {
            best.push(o);
        }
        if best.len() == 2 {
            break;
        }
    }
    let bez = format!(
        "{}{}",
        bauteil.as_ref().and_then(|b| b.text("bezeichnung")).unwrap_or_default(),
        v.text("bezeichnung").map(|s| format!(" / {s}")).unwrap_or_default()
    );
    let mut d: Data = crate::data! {
        "bauteil_id" => v.int("bauteil_id"),
        "bauteilvariante_id" => n.variante_id,
        "bezeichnung" => bez.chars().take(100).collect::<String>(),
        "menge" => menge,
        "status" => BEST_OFFEN,
        "sdatum" => today().format("%Y-%m-%d").to_string(),
        "archiv" => 0,
        "uselief12" => 1,
        "lager_mengevpesum" => 0.0,
        "info" => v.text("info"),
    };
    if let Some(p) = n.projekt_id {
        // no new order lines for a project in the trash
        super::projects::ensure_live(db, p).await?;
        d.insert("projekt_id".into(), Value::Int(p));
    }
    if let Some(k) = n.bauteilkiste_id {
        d.insert("bauteilkiste_id".into(), Value::Int(k));
    }
    if let Some(b) = &n.bemerkung {
        d.insert("bemerkung".into(), Value::Text(b.clone()));
    }
    for (i, o) in best.iter().enumerate() {
        let p = format!("lief{}_", i + 1);
        let vpe = o.float("vpemenge").filter(|v| *v > 0.0).unwrap_or(1.0);
        let ep = o.float("epreis");
        let rab = super::parts::offer_discount(o);
        d.insert(format!("{p}adr_id"), Value::from(o.int("adr_id")));
        d.insert(format!("{p}bauteiladr_id"), Value::from(o.int("id")));
        d.insert(format!("{p}bestellnr"), Value::from(o.text("bestellnr")));
        d.insert(format!("{p}mengevpe"), Value::Float(vpe));
        d.insert(format!("{p}epreis"), Value::from(ep));
        d.insert(format!("{p}rabatt"), Value::from(rab));
        if let Some(ep) = ep {
            d.insert(
                format!("{p}gpreis"),
                Value::Float(ep * menge * (1.0 - rab.unwrap_or(0.0) / 100.0)),
            );
        }
        if i == 0 {
            d.insert("lief_mengevpe".into(), Value::Float(vpe));
        }
    }
    let mut tx = db.begin(&actor.user).await?;
    // MySQL with manual IDs: the ID lock before the offers (lock order, see Db::begin_stock)
    crud::lock_id_param_for(&mut tx, "bestellen").await?;
    // The part, then the variant again, share-locked (lock order: part before
    // variant, as move_variant takes them). The part is taken from the locked
    // variant; if the variant was moved meanwhile, create tries once more.
    if let Some(b) = v.int("bauteil_id") {
        crud::lock_ref(&mut tx, "bauteil", b).await?;
    }
    let vl = crud::lock_ref(&mut tx, "bauteilvariante", n.variante_id)
        .await?
        .ok_or_else(|| not_found(format!("Variante #{} nicht gefunden", n.variante_id)))?;
    if vl.int("bauteil_id") != v.int("bauteil_id") {
        return Ok(None);
    }
    d.insert("bauteil_id".into(), vl.get("bauteil_id").cloned().unwrap_or(Value::Null));
    // the target place must exist and belong to the variant; delete_entry locks
    // it exclusively and so waits for this order line
    if let Some(k) = n.bauteilkiste_id {
        let e = crud::lock_ref(&mut tx, "bauteilkiste", k).await?.ok_or_else(|| not_found(format!("Lagerplatz #{k} nicht gefunden")))?;
        if e.int("bauteilvariante_id") != Some(n.variante_id) {
            return Err(invalid(format!("Lagerplatz #{k} gehört nicht zu Variante #{}", n.variante_id)));
        }
    }
    // the chosen offers must still exist; the share lock keeps them until commit
    // (delete_supplier locks exclusively and then looks for order lines)
    for b in &best {
        let oid = b.int("id").unwrap_or(0);
        if crud::lock_ref(&mut tx, "bauteiladr", oid).await?.is_none() {
            return Err(conflict(format!("Angebot #{oid} wurde gerade gelöscht – bitte erneut versuchen")));
        }
    }
    let id = crud::insert(&mut tx, "bestellen", &d).await?;
    tx.commit().await?;
    Ok(Some(OrderCreated {
        id,
        lieferant: best.first().and_then(|b| b.text("lieferant")),
        epreis: best.first().and_then(|b| b.float("epreis")),
        menge,
    }))
}

/// Status ändern; setzt SDatum = heute (wie EleLa).
pub async fn set_status(db: &Db, actor: &Actor, id: i64, status: i64) -> Result<()> {
    if !codes::BESTELL_STATUS.iter().any(|c| c.code == status) {
        return Err(invalid(format!("Unbekannter Bestellstatus {status}")));
    }
    let mut tx = db.begin(&actor.user).await?;
    crud::update(
        &mut tx,
        "bestellen",
        id,
        &crate::data! {"status" => status, "sdatum" => today().format("%Y-%m-%d").to_string()},
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Change of an order line: only the given parts change.
#[derive(Debug, Default)]
pub struct LineChange {
    /// Ordered packs (VPE).
    pub menge: Option<f64>,
    pub status: Option<i64>,
    /// Order number at the supplier (Auftrag); Some(None) clears it.
    pub auftrag: Option<Option<String>>,
    /// Some(None) clears the note.
    pub bemerkung: Option<Option<String>>,
    /// Supplier offer (bauteiladr) of the line's variant: becomes supplier 1, its
    /// order number, pack size, price and discount are copied as in `create`.
    pub angebot_id: Option<i64>,
}

/// Changes an order line in one transaction and returns it. Totals (GPreis)
/// follow quantity, price and discount.
pub async fn change_line(db: &Db, actor: &Actor, id: i64, c: &LineChange) -> Result<Row> {
    let mut tx = db.begin(&actor.user).await?;
    let o = crud::lock_row(&mut tx, "bestellen", id)
        .await?
        .ok_or_else(|| not_found(format!("Bestellposition #{id} nicht gefunden")))?;
    if o.int("archiv").unwrap_or(0) != 0 {
        return Err(conflict(format!("Bestellposition #{id} ist archiviert")));
    }
    if c.menge.is_none() && c.status.is_none() && c.auftrag.is_none() && c.bemerkung.is_none() && c.angebot_id.is_none() {
        return Err(invalid("Keine Änderung angegeben"));
    }
    let stored = o.float("lager_mengevpesum").unwrap_or(0.0);
    let mut d = Data::new();
    if let Some(m) = c.menge {
        if !m.is_finite() || m <= 0.0 {
            return Err(invalid("Menge muss größer 0 sein"));
        }
        if m < stored - 1e-9 {
            return Err(conflict(format!("Bestellposition #{id}: {stored} VPE sind schon eingelagert, die Menge kann nicht kleiner werden")));
        }
        d.insert("menge".into(), Value::Float(m));
        // as receive does: with stock already stored the status follows the quantity
        let st = o.int("status");
        if c.status.is_none() && stored > 0.0 && matches!(st, Some(BEST_EINGELAGERT) | Some(BEST_TEILLIEFERUNG)) {
            let new = if stored >= m - 1e-9 { BEST_EINGELAGERT } else { BEST_TEILLIEFERUNG };
            if Some(new) != st {
                d.insert("status".into(), Value::Int(new));
                d.insert("sdatum".into(), Value::Text(today().format("%Y-%m-%d").to_string()));
            }
        }
    }
    if let Some(st) = c.status {
        if !codes::BESTELL_STATUS.iter().any(|x| x.code == st) {
            return Err(invalid(format!("Unbekannter Bestellstatus {st}")));
        }
        d.insert("status".into(), Value::Int(st));
        d.insert("sdatum".into(), Value::Text(today().format("%Y-%m-%d").to_string()));
    }
    for (col, v) in [("auftrag", &c.auftrag), ("bemerkung", &c.bemerkung)] {
        if let Some(v) = v {
            let val = match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(s) => Value::Text(s.to_string()),
                None => tx.schema.coerce("bestellen", col, Value::Null),
            };
            if let Some((_, max)) = super::misc::too_long(&tx.schema, "bestellen", col, &val) {
                return Err(invalid(format!("{col}: höchstens {max} Zeichen")));
            }
            d.insert(col.into(), val);
        }
    }
    // the line as it will be, for the totals
    let mut cur = o.clone();
    if let Some(aid) = c.angebot_id {
        if stored > 0.0 {
            return Err(conflict(format!("Bestellposition #{id} ist schon (teilweise) eingelagert; das Angebot bleibt")));
        }
        // share lock: the offer cannot be deleted before this line is committed
        if crud::lock_ref(&mut tx, "bauteiladr", aid).await?.is_none() {
            return Err(not_found(format!("Angebot #{aid} nicht gefunden")));
        }
        let a = tx
            .query_one(
                "SELECT a.*, l.Rabatt AS adr_rabatt, l.Gesperrt AS adr_gesperrt FROM bauteiladr a LEFT JOIN adr l ON l.ID = a.Adr_ID WHERE a.ID = ?",
                &[Value::Int(aid)],
            )
            .await?
            .ok_or_else(|| not_found(format!("Angebot #{aid} nicht gefunden")))?;
        if a.int("bauteilvariante_id") != o.int("bauteilvariante_id") {
            return Err(invalid(format!("Angebot #{aid} gehört nicht zur Variante dieser Bestellposition")));
        }
        if a.int("adr_gesperrt").unwrap_or(0) != 0 {
            return Err(conflict(format!("Der Lieferant von Angebot #{aid} ist gesperrt")));
        }
        if a.float("epreis").is_none() {
            return Err(invalid(format!("Angebot #{aid} hat keinen Preis – erst den Preis eintragen")));
        }
        let vpe = a.float("vpemenge").filter(|v| *v > 0.0).unwrap_or(1.0);
        let rab = super::parts::offer_discount(&a);
        let set: [(&str, Value); 6] = [
            ("lief1_adr_id", Value::from(a.int("adr_id"))),
            ("lief1_bauteiladr_id", Value::Int(aid)),
            ("lief1_bestellnr", Value::from(a.text("bestellnr"))),
            ("lief1_mengevpe", Value::Float(vpe)),
            ("lief1_epreis", Value::from(a.float("epreis"))),
            ("lief1_rabatt", Value::from(rab)),
        ];
        for (k, v) in set {
            cur.insert(k.into(), v.clone());
            d.insert(k.into(), v);
        }
        d.insert("lief_mengevpe".into(), Value::Float(vpe));
        d.insert("uselief12".into(), Value::Int(1));
        // a different pack size keeps the ordered pieces (rounded up to whole packs)
        // unless a quantity is given as well
        let old_vpe = o.float("lief1_mengevpe").or(o.float("lief_mengevpe")).filter(|v| *v > 0.0).unwrap_or(1.0);
        if c.menge.is_none() && (old_vpe - vpe).abs() > 1e-9 {
            let pieces = o.float("menge").unwrap_or(0.0) * old_vpe;
            let packs = (pieces / vpe - 1e-9).ceil().max(1.0);
            d.insert("menge".into(), Value::Float(packs));
        }
        // supplier 2 of the same supplier would be a stale copy of the old offer
        if o.int("lief2_adr_id").is_some() && o.int("lief2_adr_id") == a.int("adr_id") {
            for k in ["lief2_adr_id", "lief2_bauteiladr_id", "lief2_bestellnr", "lief2_mengevpe", "lief2_epreis", "lief2_rabatt", "lief2_gpreis"] {
                d.insert(k.into(), tx.schema.coerce("bestellen", k, Value::Null));
                cur.shift_remove(k);
            }
        }
    }
    let menge = d.get("menge").and_then(Value::as_f64).or(o.float("menge")).unwrap_or(0.0);
    for p in ["lief1_", "lief2_"] {
        if let Some(ep) = cur.float(&format!("{p}epreis")) {
            let rab = cur.float(&format!("{p}rabatt")).unwrap_or(0.0);
            d.insert(format!("{p}gpreis"), Value::Float(ep * menge * (1.0 - rab / 100.0)));
        }
    }
    crud::update(&mut tx, "bestellen", id, &d).await?;
    let row = crud::get_tx(&mut tx, "bestellen", id).await?.unwrap_or_default();
    tx.commit().await?;
    Ok(row)
}

/// Sets (Some) or removes (None) the Gerber ZIP of order line `id`: a line
/// `Gerber: <Datei>` in its note `Bemerkung` (the rest of the note stays). A
/// line without project gets the project the Gerber files belong to; a line
/// of another project is refused, and so is a line of a purchase order that
/// was sent (or whose e-mail went out): what was ordered stays as it was.
pub async fn set_gerber(db: &Db, actor: &Actor, id: i64, name: Option<&str>, project_id: Option<i64>) -> Result<Row> {
    let mut tx = db.begin(&actor.user).await?;
    let o = crud::lock_row(&mut tx, "bestellen", id)
        .await?
        .ok_or_else(|| not_found(format!("Bestellposition #{id} nicht gefunden")))?;
    if o.int("archiv").unwrap_or(0) != 0 {
        return Err(conflict(format!("Bestellposition #{id} ist archiviert")));
    }
    if let (Some(pid), Some(own)) = (project_id.filter(|_| name.is_some()), o.int("projekt_id").filter(|p| *p > 0)) {
        if pid != own {
            return Err(conflict(format!("Bestellposition #{id} gehört zu Projekt #{own}, nicht zu Projekt #{pid}")));
        }
    }
    if super::purchase_order::available(&tx.schema) {
        use super::purchase_order as po;
        let docs = tx
            .query(
                &format!(
                    "SELECT b.ID AS id, b.Nummer AS nummer, b.Status AS status, \
                     (SELECT COUNT(*) FROM {} v WHERE v.Bestellung_ID = b.ID AND v.Ok <> 0) AS sent \
                     FROM {} p JOIN {} b ON b.ID = p.Bestellung_ID WHERE p.Bestellen_ID = ? AND b.Status <> ?",
                    po::LOG,
                    po::POS,
                    po::TABLE
                ),
                &[Value::Int(id), Value::Text(po::CANCELLED.into())],
            )
            .await?;
        if let Some(d) = docs.iter().find(|d| d.text("status").map(|s| s.trim().to_string()).as_deref() != Some(po::DRAFT) || d.int("sent").unwrap_or(0) > 0) {
            return Err(conflict(format!(
                "Bestellposition #{id} steht in der versendeten Bestellung {} – die Gerber-Datei lässt sich nicht mehr ändern",
                d.text("nummer").map(|s| s.trim().to_string()).unwrap_or_default()
            )));
        }
    }
    let note = super::gerberzip::with_note(o.text("bemerkung").as_deref(), name);
    let val = match note {
        Some(n) => Value::Text(n),
        None => tx.schema.coerce("bestellen", "bemerkung", Value::Null),
    };
    if let Some((_, max)) = super::misc::too_long(&tx.schema, "bestellen", "bemerkung", &val) {
        return Err(invalid(format!("Bemerkung: höchstens {max} Zeichen")));
    }
    let mut d = Data::new();
    d.insert("bemerkung".into(), val);
    if let (Some(pid), None) = (project_id.filter(|_| name.is_some()), o.int("projekt_id").filter(|p| *p > 0)) {
        d.insert("projekt_id".into(), Value::Int(pid));
    }
    crud::update(&mut tx, "bestellen", id, &d).await?;
    let row = crud::get_tx(&mut tx, "bestellen", id).await?.unwrap_or_default();
    tx.commit().await?;
    Ok(row)
}

pub async fn update(db: &Db, actor: &Actor, id: i64, mut data: Data) -> Result<()> {
    if data.contains_key("status") {
        data.insert("sdatum".into(), Value::Text(today().format("%Y-%m-%d").to_string()));
    }
    let mut tx = db.begin(&actor.user).await?;
    crud::update(&mut tx, "bestellen", id, &data).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn archive(db: &Db, actor: &Actor, id: i64, archiv: bool) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    crud::update(&mut tx, "bestellen", id, &crate::data! {"archiv" => archiv as i64}).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn delete(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    let o = crud::get_tx(&mut tx, "bestellen", id)
        .await?
        .ok_or_else(|| not_found(format!("Bestellposition #{id} nicht gefunden")))?;
    if o.float("lager_mengevpesum").unwrap_or(0.0) > 0.0 {
        return Err(conflict("Bestellposition wurde bereits eingelagert – bitte archivieren statt löschen"));
    }
    crud::delete(&mut tx, "bestellen", id).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
pub struct Receive {
    /// Gelieferte Menge in VPE; ohne Angabe: offene Restmenge.
    pub menge: Option<f64>,
    /// Ziel-Lagereintrag; sonst BauteilKiste_ID der Bestellung bzw. einziger Platz.
    pub bauteilkiste_id: Option<i64>,
    pub kiste_id: Option<i64>,
    /// Compartment in box `kiste_id` (goods receipt): the variant's place there,
    /// created (empty, checked against the box's grid) when it has none yet.
    #[serde(default)]
    pub lagernr: Option<String>,
    /// Fill the place up to its maximum quantity, the rest into the reserve store
    /// (see `domain::reserve`); without a maximum everything goes onto the place.
    #[serde(default)]
    pub split_reserve: bool,
    /// How the split goes (user's choice, reserve place or box); with `split_reserve`.
    #[serde(default)]
    pub split: super::reserve::SplitOptions,
}

#[derive(Debug, Serialize)]
pub struct Received {
    pub stueck: f64,
    pub status: i64,
    /// The booking onto the place (with a split: the home place's, else the reserve's).
    pub booking: super::stock::BookingResult,
    pub epreis_neu: Option<f64>,
    /// The split between home place and reserve store (`split_reserve`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split: Option<super::reserve::SplitResult>,
    /// Goods received not invoiced (`domain::we_re`): the WE/RE bookings of the receipt.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub buchungen: Vec<String>,
    /// Why no WE/RE booking was written (no price, no purchase order, account mapping).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnungen: Vec<String>,
    /// Goods after the invoice: the incoming documents the receipt was cleared against, with the amount.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ausgleich: Vec<super::we_re::Settled>,
}

/// „In Lager buchen“: Stück = Menge × VPE, Status eingelagert/Teillieferung,
/// Einkaufspreis der Variante als gewichteter Mittelwert.
/// Packs to receive (given, else the open rest), pieces per pack and the
/// column prefix of the chosen supplier of order line `o`.
fn receipt_quantity(o: &Row, menge: Option<f64>) -> Result<(f64, f64, &'static str)> {
    let bestellt = o.float("menge").unwrap_or(0.0);
    let schon = o.float("lager_mengevpesum").unwrap_or(0.0);
    let menge = menge.unwrap_or((bestellt - schon).max(0.0));
    if menge <= 0.0 {
        return Err(conflict("Für diese Bestellposition ist nichts mehr offen"));
    }
    let pre = if o.int("uselief12") == Some(2) { "lief2_" } else { "lief1_" };
    let vpe = o
        .float(&format!("{pre}mengevpe"))
        .or(o.float("lief_mengevpe"))
        .filter(|v| *v > 0.0)
        .unwrap_or(1.0);
    Ok((menge, vpe, pre))
}

/// What [`receive`] of order line `id` would do (preview of MCP
/// `receive_order`, gap L14): writes nothing.
#[derive(Debug, Serialize)]
pub struct ReceivePreview {
    pub bestellposition: i64,
    pub variante_id: Option<i64>,
    /// packs (VPE) and pieces that would be received
    pub menge: f64,
    pub stueck: f64,
    pub bestellt: f64,
    pub schon_eingelagert: f64,
    /// the WE/RE booking it would make
    pub we_re: super::we_re::ReceiptPreview,
}

pub async fn receive_preview(db: &Db, actor: &Actor, id: i64, r: &Receive) -> Result<ReceivePreview> {
    let o = crud::get(db, "bestellen", id).await?.ok_or_else(|| not_found(format!("Bestellposition #{id} nicht gefunden")))?;
    if o.int("bauteilvariante_id").is_none() {
        return Err(invalid("Bestellposition hat keine Variante – Einlagern nicht möglich"));
    }
    let (menge, vpe, _) = receipt_quantity(&o, r.menge)?;
    Ok(ReceivePreview {
        bestellposition: id,
        variante_id: o.int("bauteilvariante_id"),
        menge,
        stueck: menge * vpe,
        bestellt: o.float("menge").unwrap_or(0.0),
        schon_eingelagert: o.float("lager_mengevpesum").unwrap_or(0.0),
        we_re: super::we_re::receipt_preview(db, actor, id, menge * vpe).await?,
    })
}

pub async fn receive(db: &Db, actor: &Actor, id: i64, r: &Receive) -> Result<Received> {
    receive_as(db, actor, id, r, true).await
}

/// [`receive`]; with `may_book` false a receipt that would book WE/RE is
/// refused (`Forbidden`, nothing written): MCP for a user without the
/// accounting right (gap L14).
pub async fn receive_as(db: &Db, actor: &Actor, id: i64, r: &Receive, may_book: bool) -> Result<Received> {
    super::stock::retrying(|| receive_once(db, actor, id, r, may_book)).await
}

async fn receive_once(db: &Db, actor: &Actor, id: i64, r: &Receive, may_book: bool) -> Result<Received> {
    let mut tx = db.begin_stock(&actor.user).await?;
    // Its sent purchase order first (WE/RE; as purchase_order::mark_sent),
    // then the locked read: a second receive of the same line waits and then
    // sees the updated Lager_MengeVPESum (lock order: purchase order →
    // bestellen → variant → entries → supplier).
    super::we_re::lock_order_of_line(&mut tx, id).await?;
    let o = crud::lock_row(&mut tx, "bestellen", id)
        .await?
        .ok_or_else(|| not_found(format!("Bestellposition #{id} nicht gefunden")))?;
    let vid = o
        .int("bauteilvariante_id")
        .ok_or_else(|| invalid("Bestellposition hat keine Variante – Einlagern nicht möglich"))?;
    let bestellt = o.float("menge").unwrap_or(0.0);
    let schon = o.float("lager_mengevpesum").unwrap_or(0.0);
    let (menge, vpe, pre) = receipt_quantity(&o, r.menge)?;
    let stueck = menge * vpe;
    // Stückpreis: E-Preis je VPE / VPE, abzüglich Rabatt.
    let ep_vpe = o.float(&format!("{pre}epreis"));
    let rab = o.float(&format!("{pre}rabatt")).unwrap_or(0.0);
    let ep_stueck = ep_vpe.map(|p| p * (1.0 - rab / 100.0) / vpe);

    // Weighted purchase price: variant and all its entries locked, so the
    // stock it is weighted with cannot change until commit.
    let v = crud::lock_row(&mut tx, "bauteilvariante", vid)
        .await?
        .ok_or_else(|| not_found(format!("Variante #{vid} nicht gefunden")))?;
    let entries = crud::lock_where(&mut tx, "bauteilkiste", "BauteilVariante_ID = ?", &[Value::Int(vid)]).await?;
    let lager_vorher: f64 = entries.iter().filter_map(|e| e.float("menge")).sum();
    // A box with a compartment names one place of the variant: found or created
    // here, in the booking's transaction (variant locked above, then the box).
    let fach = super::stock::norm_fach(r.lagernr.clone());
    let (ziel, in_fach) = match (r.bauteilkiste_id, r.kiste_id, fach) {
        (None, Some(kid), Some(f)) => (Some(super::stock::place_in_box_tx(&mut tx, vid, v.int("bauteil_id"), kid, Some(f)).await?), true),
        (_, _, Some(_)) => return Err(invalid("Fach (lagernr) nur zusammen mit einer Kiste (kiste_id) und ohne Lagereintrag angeben")),
        _ => (r.bauteilkiste_id.or(o.int("bauteilkiste_id")), false),
    };
    // The target entry must belong to the ordered variant (checked before it
    // is locked, so no lock of a foreign variant is taken out of order).
    if let (Some(k), false) = (ziel, in_fach) {
        if !entries.iter().any(|e| e.int("id") == Some(k)) {
            return Err(match crud::get_tx(&mut tx, "bauteilkiste", k).await? {
                Some(_) => invalid(format!("Lagereintrag #{k} gehört nicht zu Variante #{vid} der Bestellung")),
                None => not_found(format!("Lagereintrag #{k} nicht gefunden")),
            });
        }
    }

    let b = Booking {
        bauteilkiste_id: ziel,
        variante_id: Some(vid),
        kiste_id: r.kiste_id,
        delta: stueck,
        reason: Some(format!(
            "Bestellung{}",
            o.text("auftrag").map(|a| format!(" {a}")).unwrap_or_default()
        )),
        bestellen_id: Some(id),
        projekt_id: o.int("projekt_id"),
        epreis: ep_stueck,
        fracht: o.text("fracht"),
        anlegen: true,
        ..Default::default()
    };
    let (booking, split, place) = if r.split_reserve {
        let sp = super::reserve::book_split_in_tx(&mut tx, actor, &b, &r.split).await?;
        let main = sp.main_booking().cloned().ok_or_else(|| conflict("Nichts gebucht"))?;
        let home = sp.home_place_id;
        (main, Some(sp), home)
    } else {
        let bk = book_in_tx(&mut tx, actor, &b).await?;
        let place = bk.bauteilkiste_id;
        (bk, None, place)
    };

    let mut epreis_neu = None;
    if let Some(p) = ep_stueck {
        let alt = v.float("epreis");
        let neu = match alt {
            Some(a) if lager_vorher > 0.0 => (lager_vorher * a + stueck * p) / (lager_vorher + stueck),
            _ => p,
        };
        crud::update(&mut tx, "bauteilvariante", vid, &crate::data! {"epreis" => neu}).await?;
        epreis_neu = Some(neu);
    }
    // goods received not invoiced: one WE/RE booking per movement, in this transaction
    let moves: Vec<super::we_re::Movement> = match &split {
        Some(sp) => [(sp.home.as_ref(), sp.home_qty), (sp.reserve.as_ref(), sp.reserve_qty)]
            .into_iter()
            .filter_map(|(b, n)| b.map(|b| super::we_re::Movement { bewegung_id: b.bewegung_id, stueck: n }))
            .collect(),
        None => vec![super::we_re::Movement { bewegung_id: booking.bewegung_id, stueck }],
    };
    let fibu = super::we_re::on_receipt_as(&mut tx, actor, &o, &moves, today(), may_book).await?;
    let summe = schon + menge;
    let status = if summe + 1e-9 >= bestellt { BEST_EINGELAGERT } else { BEST_TEILLIEFERUNG };
    crud::update(
        &mut tx,
        "bestellen",
        id,
        &crate::data! {
            "lager_mengevpesum" => summe,
            "status" => status,
            "sdatum" => today().format("%Y-%m-%d").to_string(),
            "bauteilkiste_id" => place,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Received {
        stueck,
        status,
        booking,
        epreis_neu,
        split,
        buchungen: fibu.buchungen,
        warnungen: fibu.warnungen,
        ausgleich: fibu.ausgleich,
    })
}
