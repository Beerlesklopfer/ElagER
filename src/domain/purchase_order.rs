// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Purchase orders to suppliers by e-mail. Tables and lock triggers:
//! `db::ddl_sales` (v27); the order lines themselves stay EleLa's `bestellen`.
//!
//! * A document (`elager_bestellung`) groups open lines (status 0, not
//!   archived) of one supplier – the supplier a line is ordered from
//!   (`UseLief12` = 2: supplier 2, else supplier 1). A line is in at most one
//!   draft at a time.
//! * The number `BE{Jahr}-{NNNN}` comes from `elager_nummernkreis` (kind
//!   `Bestellung`, `sales::next_number`) when the document is created, inside
//!   the creating transaction: gap-free. A document is never deleted, only
//!   cancelled (draft only), so every number stays accounted for.
//! * While a draft, lines and note may change and the PDF is a preview with
//!   "ENTWURF" across every page. The first successful send renders the final
//!   PDF (plain PDF, no PDF/A, no XML), stores it read-only in the invoice
//!   folder below `bestellungen/<Jahr>/<Nummer>.pdf` with its SHA-256, and in
//!   one transaction locks the document (`versendet`, snapshot of the lines)
//!   and sets every line to status 1 "bestellt" with `Auftrag` = the number
//!   and `SDatum` = the send date. A failed send leaves everything as it was
//!   (the file is removed again) and is logged.
//! * Sending again attaches the stored PDF (hash checked) and needs `erneut`.
//! * Recipients: e-mail addresses of the supplier by purpose (bestellung →
//!   allgemein), else `adr.EMail`; `{{anrede}}` from the first one; BCC to the
//!   company's own e-mail. Templates in `elager_firma` (`Mail_*_Bestellung`).
//! * Prices are printed as stored in the supplier offer ("Preis laut
//!   Angebot"), without tax statements.
//! * Our customer number at the supplier is `adr.KundNr` of the supplier
//!   address – only when that address is not marked as customer (then the
//!   field is the customer's number with us and is left out).

use super::einvoice::{self, Party};
use super::invoice::{self, Store, Written};
use super::invoice_mail::{render, render_subject, salutation_of, LogEntry};
use super::sales::{self, DocKind};
use super::{codes, conflict, invalid, not_found, Actor};
use crate::db::crud::{self, Data};
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Row, RowExt, Tx, Value};
use crate::mail;
use anyhow::{anyhow, Result};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use std::sync::Mutex;

pub const TABLE: &str = "elager_bestellung";
pub const POS: &str = "elager_bestellungpos";
pub const LOG: &str = "elager_bestellung_versand";

pub const DRAFT: &str = "Entwurf";
pub const SENT: &str = "versendet";
pub const CANCELLED: &str = "storniert";

/// Folder of the stored PDFs inside the invoice folder.
pub const SUBDIR: &str = "bestellungen";

/// Value of `Art` in the send log entries returned.
const LOG_ART: &str = "Bestellung";

/// The tables exist (DDL v27).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE) && schema.has_table(POS) && schema.has_table(LOG)
}

async fn ensure(db: &Db) -> Result<()> {
    match available(&*db.schema().await) {
        true => Ok(()),
        false => Err(invalid("Bestellungen brauchen die ElageR-Erweiterung v27 (ElageR einmal mit beschreibbarer Datenbank starten)")),
    }
}

// ---------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------

/// Placeholders of the order e-mail, with what they stand for.
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("anrede", "nur im Text: Anrede des ersten Empfängers, z. B. „Sehr geehrte Frau Muster,“ (ohne Ansprechpartner: „Sehr geehrte Damen und Herren,“)"),
    ("nummer", "Bestellnummer"),
    ("datum", "Bestelldatum"),
    ("lieferant", "Name des Lieferanten"),
    ("kundennummer", "unsere Kundennummer beim Lieferanten"),
    ("firma", "eigener Firmenname"),
    ("positionen", "nur im Text: die Positionen als Liste (mit Preisen laut Angebot und Summe, wo vorhanden)"),
    ("summe", "Summe der Positionen mit Preis laut Angebot"),
    ("sachbearbeiter", "Name des Sachbearbeiters (angemeldeter Benutzer, Anzeigename)"),
    ("sachbearbeiter_funktion", "Funktion des Sachbearbeiters"),
    ("sachbearbeiter_telefon", "Telefon des Sachbearbeiters"),
    ("sachbearbeiter_email", "E-Mail des Sachbearbeiters"),
];

pub const DEFAULT_SUBJECT: &str = "Bestellung {{nummer}}";
pub const DEFAULT_TEXT: &str = "{{anrede}}\n\nhiermit bestellen wir:\n\n{{positionen}}\n\nDie Bestellung {{nummer}} vom {{datum}} finden Sie auch im Anhang. \
Bitte bestätigen Sie die Bestellung unter Angabe der Bestellnummer.\n\nMit freundlichen Grüßen\n{{firma}}";

/// The defaults, for the GUI (shown greyed where a template is empty).
pub fn defaults() -> serde_json::Value {
    serde_json::json!({
        "mail_betreff_bestellung": DEFAULT_SUBJECT,
        "mail_text_bestellung": DEFAULT_TEXT,
        "platzhalter": PLACEHOLDERS.iter().map(|(k, v)| serde_json::json!({"name": format!("{{{{{k}}}}}"), "bedeutung": v})).collect::<Vec<_>>(),
    })
}

/// Subject and text template of the company version (empty: the default).
fn pick(c: Option<&super::sales_company::Company>) -> (String, String) {
    let own = |o: Option<&String>| o.map(|s| s.trim()).filter(|s| !s.is_empty()).map(str::to_string);
    (
        own(c.and_then(|c| c.mail_betreff_bestellung.as_ref())).unwrap_or_else(|| DEFAULT_SUBJECT.into()),
        own(c.and_then(|c| c.mail_text_bestellung.as_ref())).unwrap_or_else(|| DEFAULT_TEXT.into()),
    )
}

// ---------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------

/// One line of a purchase order: what is (or was) ordered.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Line {
    pub nr: i64,
    /// EleLa's order line (`bestellen.ID`)
    pub bestellen_id: i64,
    pub bezeichnung: String,
    /// small print under the name (manufacturer number, discount)
    pub beschreibung: String,
    /// the supplier's order number of the article (offer, else the variant's number)
    pub artikelnr: String,
    /// packs (VPE) ordered
    pub menge: Decimal,
    /// pieces per pack
    pub vpe: Decimal,
    /// "Stk" or "VPE à 100 Stk"
    pub einheit: String,
    /// price per pack as offered (None: no price)
    pub einzelpreis: Option<Decimal>,
    /// discount in percent (None: none)
    pub rabatt: Option<Decimal>,
    /// line total after discount (None: no price)
    pub gesamt: Option<Decimal>,
    /// the line's status now (codes of `list_orders`; None for a snapshot of a gone line)
    pub status: Option<i64>,
    pub projekt: Option<String>,
    /// the project of the order line (`bestellen.Projekt_ID`; None for a snapshot)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projekt_id: Option<i64>,
    /// the Gerber ZIP the board house gets (file name only, see
    /// [`super::gerberzip`]); also in `beschreibung`, so the snapshot keeps it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gerber: Option<String>,
    /// the order number already in the order line (`bestellen.Auftrag`, e.g. the
    /// supplier's); kept when sending (None for a snapshot)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auftrag: Option<String>,
}

/// A purchase order with its lines and send log.
#[derive(Debug, Clone, Serialize)]
pub struct PurchaseOrder {
    pub id: i64,
    pub nummer: String,
    pub status: String,
    pub datum: Option<NaiveDate>,
    pub adr_id: i64,
    pub lieferant: String,
    pub kunde_nr: Option<String>,
    pub bemerkung: Option<String>,
    /// sum of the lines with a price
    pub summe: Option<Decimal>,
    pub datei: Option<String>,
    pub sha256: Option<String>,
    pub erstellt_von: Option<String>,
    pub versendet_von: Option<String>,
    pub versendet_am: Option<String>,
    /// draft: the current data of the order lines; sent: the snapshot as sent
    pub positionen: Vec<Line>,
    /// why a draft cannot be sent as it is (empty: it can)
    pub probleme: Vec<String>,
    /// notes on a draft that do not block sending (order numbers kept)
    pub hinweise: Vec<String>,
    /// a draft whose e-mail went out (log) but which was not marked sent:
    /// [`finish`] completes it without sending again
    pub abschluss_offen: bool,
    pub versand: Vec<LogEntry>,
    /// its mails stored as drafts (`doc_drafts`, v36)
    pub entwuerfe: Vec<super::doc_drafts::Entry>,
}

fn from_float(v: Option<f64>) -> Option<Decimal> {
    v.filter(|f| f.is_finite()).and_then(|f| Decimal::from_str(&format!("{f}")).ok()).map(|d| d.round_dp(4))
}

fn trimmed(r: &Row, k: &str) -> String {
    r.text(k).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn opt_trimmed(r: &Row, k: &str) -> Option<String> {
    Some(trimmed(r, k)).filter(|s| !s.is_empty())
}

fn date_of(r: &Row, key: &str) -> Option<NaiveDate> {
    match r.get(key)? {
        Value::Date(d) => Some(*d),
        Value::DateTime(d) => Some(d.date()),
        v => v.to_text().and_then(|t| NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok()),
    }
}

/// Unit text of a pack size.
pub fn unit_text(vpe: Decimal) -> String {
    match vpe > Decimal::ONE {
        true => format!("VPE à {} Stk", einvoice::de_qty(vpe)),
        false => "Stk".into(),
    }
}

/// The supplier (adr.ID) a line is ordered from and the column prefix of its
/// data (`UseLief12` = 2: supplier 2, else supplier 1).
fn supplier_of(r: &Row) -> (Option<i64>, &'static str) {
    match r.int("uselief12") == Some(2) {
        true => (r.int("lief2_adr_id"), "lief2_"),
        false => (r.int("lief1_adr_id"), "lief1_"),
    }
}

/// The order lines `ids` with what a purchase order prints (joined names,
/// numbers of the offers).
const LINE_SELECT: &str = "SELECT o.ID, o.Status, o.Archiv, o.Menge, o.UseLief12, o.Bezeichnung, o.Auftrag, o.Projekt_ID, o.Bemerkung, \
     o.Lief1_Adr_ID, o.Lief1_BestellNr, o.Lief1_MengeVPE, o.Lief1_EPreis, o.Lief1_Rabatt, o.Lief1_GPreis, \
     o.Lief2_Adr_ID, o.Lief2_BestellNr, o.Lief2_MengeVPE, o.Lief2_EPreis, o.Lief2_Rabatt, o.Lief2_GPreis, o.Lief_MengeVPE, \
     b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, v.ArtikelNr AS v_artikelnr, \
     a1.BestellNr AS a1_bestellnr, a2.BestellNr AS a2_bestellnr, pr.Bezeichnung AS projekt \
     FROM bestellen o \
     LEFT JOIN bauteil b ON b.ID = o.Bauteil_ID \
     LEFT JOIN bauteilvariante v ON v.ID = o.BauteilVariante_ID \
     LEFT JOIN bauteiladr a1 ON a1.ID = o.Lief1_BauteilAdr_ID \
     LEFT JOIN bauteiladr a2 ON a2.ID = o.Lief2_BauteilAdr_ID \
     LEFT JOIN projekt pr ON pr.ID = o.Projekt_ID";

fn in_list(ids: &[i64]) -> String {
    ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")
}

/// A line as it would be ordered now, from the joined order line `r`.
pub fn line_of(nr: i64, r: &Row) -> Line {
    let (_, p) = supplier_of(r);
    let f = |k: &str| r.float(&format!("{p}{k}"));
    let menge = from_float(r.float("menge")).unwrap_or_default();
    let vpe = from_float(f("mengevpe").or(r.float("lief_mengevpe")).filter(|v| *v > 0.0)).unwrap_or(Decimal::ONE);
    let ep = from_float(f("epreis"));
    let rabatt = from_float(f("rabatt")).filter(|r| *r > Decimal::ZERO);
    let gesamt = ep.map(|ep| {
        let factor = Decimal::ONE - rabatt.unwrap_or_default() / Decimal::from(100);
        einvoice::round2(ep * menge * factor)
    });
    let bauteil = trimmed(r, "bauteil");
    let variante = trimmed(r, "variante");
    let bezeichnung = match (bauteil.is_empty(), variante.is_empty()) {
        (false, false) => format!("{bauteil} / {variante}"),
        (false, true) => bauteil,
        _ => trimmed(r, "bezeichnung"),
    };
    let offer_nr = Some(trimmed(r, &format!("{p}bestellnr"))).filter(|s| !s.is_empty()).or_else(|| opt_trimmed(r, if p == "lief2_" { "a2_bestellnr" } else { "a1_bestellnr" }));
    let mpn = opt_trimmed(r, "v_artikelnr");
    let mut small = Vec::new();
    if offer_nr.is_some() {
        if let Some(m) = &mpn {
            small.push(format!("Herst.-Nr. {m}"));
        }
    }
    if let Some(rb) = rabatt {
        small.push(format!("abzgl. {} % Rabatt", einvoice::de_qty(rb)));
    }
    let gerber = r.text("bemerkung").and_then(|b| super::gerberzip::note_of(&b));
    if let Some(g) = &gerber {
        small.push(format!("{GERBER_LABEL} {g}"));
    }
    Line {
        nr,
        bestellen_id: r.int("id").unwrap_or_default(),
        bezeichnung,
        beschreibung: small.join(" · "),
        artikelnr: offer_nr.or(mpn).unwrap_or_default(),
        menge,
        vpe,
        einheit: unit_text(vpe),
        einzelpreis: ep,
        rabatt,
        gesamt,
        status: r.int("status"),
        projekt: opt_trimmed(r, "projekt"),
        projekt_id: r.int("projekt_id"),
        gerber,
        auftrag: opt_trimmed(r, "auftrag"),
    }
}

/// How the Gerber ZIP of a line is printed (small print, mail).
pub const GERBER_LABEL: &str = "Gerber:";

/// The Gerber ZIP named in the small print of a line (snapshot of a sent order).
pub fn gerber_of_description(beschreibung: &str) -> Option<String> {
    beschreibung.split(" · ").find_map(|p| p.trim().strip_prefix(GERBER_LABEL)).map(|g| g.trim().to_string()).filter(|g| !g.is_empty())
}

/// Unit price as printed: 2–4 decimals and the currency sign (`0,0123 €`).
pub fn unit_price(p: Decimal) -> String {
    format!("{} €", einvoice::de_price(p))
}

/// A hint (no blocker) on line `l` of a draft: an order number already set
/// stays in the order line when sending.
fn line_hint(l: &Line, nummer: &str) -> Option<String> {
    match l.auftrag.as_deref() {
        Some(a) if a != nummer => Some(format!(
            "Bestellposition #{} ({}) hat schon die Bestellnr. „{a}“: sie bleibt beim Versand stehen, {nummer} wird dort nicht eingetragen",
            l.bestellen_id, l.bezeichnung
        )),
        _ => None,
    }
}

/// Sum of the lines with a price (None: no line has one).
pub fn sum(lines: &[Line]) -> Option<Decimal> {
    let priced: Vec<Decimal> = lines.iter().filter_map(|l| l.gesamt).collect();
    (!priced.is_empty()).then(|| priced.iter().copied().sum())
}

/// Why `r` (the joined order line) cannot be ordered from supplier `adr` now.
fn line_problem(r: &Row, adr: i64) -> Option<String> {
    let id = r.int("id").unwrap_or_default();
    let name = trimmed(r, "bezeichnung");
    if r.int("archiv").unwrap_or(0) != 0 {
        return Some(format!("Bestellposition #{id} ({name}) ist archiviert"));
    }
    let st = r.int("status").unwrap_or(codes::BEST_OFFEN);
    if st != codes::BEST_OFFEN {
        return Some(format!(
            "Bestellposition #{id} ({name}) ist nicht mehr offen (Status {})",
            codes::BESTELL_STATUS.iter().find(|c| c.code == st).map(|c| c.text.to_string()).unwrap_or_else(|| st.to_string())
        ));
    }
    match supplier_of(r).0 {
        Some(a) if a == adr => None,
        _ => Some(format!("Bestellposition #{id} ({name}) wird nicht bei diesem Lieferanten bestellt")),
    }
}

async fn order_lines(tx: &mut Tx, ids: &[i64]) -> Result<Vec<Row>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    tx.query(&format!("{LINE_SELECT} WHERE o.ID IN ({})", in_list(ids)), &[]).await
}

/// The supplier address: name for the address field and our customer number
/// there (see the module documentation).
struct Supplier {
    party: Party,
    land_raw: String,
    kunde_nr: Option<String>,
    gesperrt: bool,
}

async fn supplier(tx: &mut Tx, adr: i64) -> Result<Supplier> {
    let r = tx
        .query_one("SELECT Bezeichnung, Firma, Name, Strasse, PLZ, Ort, Land, KundNr, Kunde, Gesperrt FROM adr WHERE ID = ?", &[Value::Int(adr)])
        .await?
        .ok_or_else(|| not_found(format!("Lieferant (Adresse #{adr}) nicht gefunden")))?;
    let firma = trimmed(&r, "firma");
    let (name, zusatz) = if firma.is_empty() { (trimmed(&r, "bezeichnung"), String::new()) } else { (firma, trimmed(&r, "name")) };
    let kunde = r.int("kunde").unwrap_or(0) != 0;
    Ok(Supplier {
        party: Party { name, zusatz, strasse: trimmed(&r, "strasse"), plz: trimmed(&r, "plz"), ort: trimmed(&r, "ort"), ..Default::default() },
        land_raw: trimmed(&r, "land"),
        kunde_nr: if kunde { None } else { opt_trimmed(&r, "kundnr") },
        gesperrt: r.int("gesperrt").unwrap_or(0) != 0,
    })
}

/// Lines of `ids` that are in another draft (`except`: this document): (line, number).
async fn in_other_draft(tx: &mut Tx, ids: &[i64], except: Option<i64>) -> Result<Vec<(i64, String)>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = tx
        .query(
            &format!(
                "SELECT p.Bestellen_ID AS bid, b.Nummer AS nummer FROM {POS} p JOIN {TABLE} b ON b.ID = p.Bestellung_ID \
                 WHERE b.Status = 'Entwurf' AND b.ID <> ? AND p.Bestellen_ID IN ({})",
                in_list(ids)
            ),
            &[Value::Int(except.unwrap_or(0))],
        )
        .await?;
    Ok(rows.iter().map(|r| (r.int("bid").unwrap_or_default(), trimmed(r, "nummer"))).collect())
}

/// Checks the requested lines in `tx` (locked in ascending ID order) and
/// returns them in the requested order with the supplier: all open, one
/// supplier (`lieferant`, else the one of the lines), in no other draft.
async fn checked_lines(tx: &mut Tx, ids: &[i64], lieferant: Option<i64>, except: Option<i64>) -> Result<(i64, Vec<Row>)> {
    if ids.is_empty() {
        return Err(invalid("Keine Bestellpositionen angegeben"));
    }
    let mut seen = std::collections::HashSet::new();
    if let Some(d) = ids.iter().find(|i| !seen.insert(**i)) {
        return Err(invalid(format!("Bestellposition #{d} ist doppelt angegeben")));
    }
    let mut sorted = ids.to_vec();
    sorted.sort_unstable();
    for id in &sorted {
        if crud::lock_row(tx, "bestellen", *id).await?.is_none() {
            return Err(not_found(format!("Bestellposition #{id} nicht gefunden")));
        }
    }
    let rows = order_lines(tx, ids).await?;
    let adr = match lieferant {
        Some(a) => a,
        None => {
            let mut s: Vec<i64> = rows.iter().filter_map(|r| supplier_of(r).0).collect();
            s.sort_unstable();
            s.dedup();
            match s.as_slice() {
                [a] => *a,
                [] => return Err(invalid("Die Bestellpositionen haben keinen Lieferanten")),
                _ => return Err(invalid("Die Bestellpositionen gehören zu verschiedenen Lieferanten: eine Bestellung geht an genau einen Lieferanten")),
            }
        }
    };
    let probs: Vec<String> = rows.iter().filter_map(|r| line_problem(r, adr)).collect();
    if !probs.is_empty() {
        return Err(invalid(probs.join("; ")));
    }
    let taken = in_other_draft(tx, ids, except).await?;
    if let Some((bid, nr)) = taken.first() {
        return Err(conflict(format!("Bestellposition #{bid} steht schon in der Bestellung {nr} (Entwurf)")));
    }
    let ordered = ids.iter().filter_map(|id| rows.iter().find(|r| r.int("id") == Some(*id)).cloned()).collect();
    Ok((adr, ordered))
}

/// Writes the lines of draft `id` (replacing the old ones) as snapshot.
async fn write_lines(tx: &mut Tx, id: i64, lines: &[Line]) -> Result<()> {
    tx.execute(&format!("DELETE FROM {POS} WHERE Bestellung_ID = ?"), &[Value::Int(id)]).await?;
    for l in lines {
        let cut = |s: &str, n: usize| -> Value {
            match s.trim() {
                "" => Value::Null,
                t => Value::Text(t.chars().take(n).collect()),
            }
        };
        let mut d = Data::new();
        d.insert("bestellung_id".into(), Value::Int(id));
        d.insert("nr".into(), Value::Int(l.nr));
        d.insert("bestellen_id".into(), Value::Int(l.bestellen_id));
        d.insert("bezeichnung".into(), cut(&l.bezeichnung, 255));
        d.insert("beschreibung".into(), cut(&l.beschreibung, 255));
        d.insert("artikelnr".into(), cut(&l.artikelnr, 100));
        d.insert("menge".into(), decimal::crud_value(Some(l.menge), Scale::Qty));
        d.insert("vpe".into(), decimal::crud_value(Some(l.vpe), Scale::Qty));
        d.insert("einheit".into(), cut(&l.einheit, 30));
        d.insert("einzelpreis".into(), decimal::crud_value(l.einzelpreis, Scale::Qty));
        d.insert("rabatt".into(), decimal::crud_value(l.rabatt, Scale::Pct));
        d.insert("gesamt".into(), decimal::crud_value(l.gesamt, Scale::Money));
        crud::insert(tx, POS, &d).await?;
    }
    Ok(())
}

fn lines_of(rows: &[Row]) -> Vec<Line> {
    rows.iter().enumerate().map(|(i, r)| line_of(i as i64 + 1, r)).collect()
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

fn header_sql(b: crate::db::Backend) -> String {
    format!(
        "SELECT ID, Nummer, Status, Datum, Adr_ID, Lieferant_Name, Kunde_Nr, Bemerkung, {}, Datei, Sha256, Erstellt_Von, Versendet_Von, Versendet_Am FROM {TABLE}",
        decimal::select(b, "Summe", "summe")
    )
}

async fn snapshot_lines(db: &Db, id: i64) -> Result<Vec<Line>> {
    let b = db.backend;
    let rows = db
        .query(
            &format!(
                "SELECT Nr, Bestellen_ID, Bezeichnung, Beschreibung, ArtikelNr, Einheit, {}, {}, {}, {}, {} FROM {POS} WHERE Bestellung_ID = ? ORDER BY Nr",
                decimal::select(b, "Menge", "menge"),
                decimal::select(b, "VPE", "vpe"),
                decimal::select(b, "Einzelpreis", "einzelpreis"),
                decimal::select(b, "Rabatt", "rabatt"),
                decimal::select(b, "Gesamt", "gesamt")
            ),
            &[Value::Int(id)],
        )
        .await?;
    let mut v = Vec::new();
    for r in rows {
        let rabatt = decimal::get(&r, "rabatt")?;
        v.push(Line {
            nr: r.int("nr").unwrap_or_default(),
            bestellen_id: r.int("bestellen_id").unwrap_or_default(),
            bezeichnung: trimmed(&r, "bezeichnung"),
            gerber: gerber_of_description(&trimmed(&r, "beschreibung")),
            projekt_id: None,
            beschreibung: trimmed(&r, "beschreibung"),
            artikelnr: trimmed(&r, "artikelnr"),
            menge: decimal::get(&r, "menge")?.unwrap_or_default(),
            vpe: decimal::get(&r, "vpe")?.unwrap_or(Decimal::ONE),
            einheit: trimmed(&r, "einheit"),
            einzelpreis: decimal::get(&r, "einzelpreis")?,
            rabatt,
            gesamt: decimal::get(&r, "gesamt")?,
            status: None,
            projekt: None,
            auftrag: None,
        });
    }
    Ok(v)
}

/// The draft's lines as they would be ordered now and why they could not be.
async fn current_lines(db: &Db, id: i64, adr: i64) -> Result<(Vec<Line>, Vec<String>)> {
    let ids: Vec<i64> = db
        .query(&format!("SELECT Bestellen_ID FROM {POS} WHERE Bestellung_ID = ? ORDER BY Nr"), &[Value::Int(id)])
        .await?
        .iter()
        .filter_map(|r| r.int("bestellen_id"))
        .collect();
    if ids.is_empty() {
        return Ok((Vec::new(), vec!["Die Bestellung hat keine Positionen".into()]));
    }
    let rows = db.query(&format!("{LINE_SELECT} WHERE o.ID IN ({})", in_list(&ids)), &[]).await?;
    let mut probs = Vec::new();
    let mut ordered = Vec::new();
    for bid in &ids {
        match rows.iter().find(|r| r.int("id") == Some(*bid)) {
            Some(r) => {
                if let Some(p) = line_problem(r, adr) {
                    probs.push(p);
                }
                ordered.push(r.clone());
            }
            None => probs.push(format!("Bestellposition #{bid} wurde gelöscht")),
        }
    }
    Ok((lines_of(&ordered), probs))
}

/// One purchase order with its lines (a draft: current data) and send log.
pub async fn get(db: &Db, id: i64) -> Result<PurchaseOrder> {
    ensure(db).await?;
    let h = db
        .query_one(&format!("{} WHERE ID = ?", header_sql(db.backend)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Bestellung #{id} nicht gefunden")))?;
    let status = trimmed(&h, "status");
    let adr = h.int("adr_id").unwrap_or_default();
    let (positionen, probleme) = match status.as_str() {
        DRAFT => current_lines(db, id, adr).await?,
        _ => (snapshot_lines(db, id).await?, Vec::new()),
    };
    let lieferant = match opt_trimmed(&h, "lieferant_name") {
        Some(n) if status != DRAFT => n,
        _ => db.scalar("SELECT COALESCE(Firma, Bezeichnung) FROM adr WHERE ID = ?", &[Value::Int(adr)]).await?.to_text().map(|s| s.trim().to_string()).unwrap_or_default(),
    };
    let summe = match status.as_str() {
        DRAFT => sum(&positionen),
        _ => decimal::get(&h, "summe")?,
    };
    let nummer = trimmed(&h, "nummer");
    let hinweise = match status.as_str() {
        DRAFT => positionen.iter().filter_map(|l| line_hint(l, &nummer)).collect(),
        _ => Vec::new(),
    };
    let versand = log(db, id).await?;
    let entwuerfe = super::doc_drafts::list(db, "bestellung", id).await?;
    let abschluss_offen = status == DRAFT && versand.iter().any(|e| e.ok);
    Ok(PurchaseOrder {
        id,
        nummer,
        status,
        datum: date_of(&h, "datum"),
        adr_id: adr,
        lieferant,
        kunde_nr: opt_trimmed(&h, "kunde_nr"),
        bemerkung: opt_trimmed(&h, "bemerkung"),
        summe,
        datei: opt_trimmed(&h, "datei"),
        sha256: opt_trimmed(&h, "sha256"),
        erstellt_von: opt_trimmed(&h, "erstellt_von"),
        versendet_von: opt_trimmed(&h, "versendet_von"),
        versendet_am: opt_trimmed(&h, "versendet_am"),
        positionen,
        probleme,
        hinweise,
        abschluss_offen,
        versand,
        entwuerfe,
    })
}

/// Filter of [`list`].
#[derive(Debug, Default, Deserialize)]
pub struct ListFilter {
    /// Entwurf | versendet | storniert
    pub status: Option<String>,
    /// supplier (adr.ID)
    pub lieferant_id: Option<i64>,
    pub limit: Option<i64>,
}

/// A row of the list.
#[derive(Debug, Clone, Serialize)]
pub struct ListRow {
    pub id: i64,
    pub nummer: String,
    pub status: String,
    pub datum: Option<NaiveDate>,
    pub adr_id: i64,
    pub lieferant: String,
    pub positionen: i64,
    /// sent documents: the total as sent; drafts: as of the last change
    /// (`vorlaeufig`: prices of the offers may have changed since)
    pub summe: Option<Decimal>,
    pub vorlaeufig: bool,
    pub versendet_am: Option<String>,
    /// successful sends
    pub versand_anzahl: i64,
}

/// Purchase orders, newest first (empty before v27).
pub async fn list(db: &Db, f: &ListFilter) -> Result<Vec<ListRow>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let mut wh = vec!["1 = 1".to_string()];
    let mut p = Vec::new();
    if let Some(s) = f.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        wh.push("b.Status = ?".into());
        p.push(Value::Text(s.into()));
    }
    if let Some(a) = f.lieferant_id {
        wh.push("b.Adr_ID = ?".into());
        p.push(Value::Int(a));
    }
    let rows = db
        .query(
            &format!(
                "SELECT b.ID, b.Nummer, b.Status, b.Datum, b.Adr_ID, COALESCE(b.Lieferant_Name, a.Firma, a.Bezeichnung) AS lieferant, {}, b.Versendet_Am, \
                 (SELECT COUNT(*) FROM {POS} p WHERE p.Bestellung_ID = b.ID) AS n, \
                 (SELECT COUNT(*) FROM {LOG} l WHERE l.Bestellung_ID = b.ID AND l.Ok = 1) AS sends \
                 FROM {TABLE} b LEFT JOIN adr a ON a.ID = b.Adr_ID WHERE {} ORDER BY b.ID DESC LIMIT {}",
                decimal::select(db.backend, "b.Summe", "summe"),
                wh.join(" AND "),
                f.limit.unwrap_or(500).clamp(1, 5000)
            ),
            &p,
        )
        .await?;
    let mut v = Vec::new();
    for r in rows {
        v.push(ListRow {
            id: r.int("id").unwrap_or_default(),
            nummer: trimmed(&r, "nummer"),
            status: trimmed(&r, "status"),
            datum: date_of(&r, "datum"),
            adr_id: r.int("adr_id").unwrap_or_default(),
            lieferant: trimmed(&r, "lieferant"),
            positionen: r.int("n").unwrap_or(0),
            summe: decimal::get(&r, "summe")?,
            vorlaeufig: trimmed(&r, "status") == DRAFT,
            versendet_am: opt_trimmed(&r, "versendet_am"),
            versand_anzahl: r.int("sends").unwrap_or(0),
        });
    }
    Ok(v)
}

/// A supplier with open order lines.
#[derive(Debug, Clone, Serialize)]
pub struct OpenSupplier {
    pub adr_id: i64,
    pub lieferant: String,
    pub anzahl: i64,
}

/// An open order line of a supplier, with the draft it is in (if any).
#[derive(Debug, Clone, Serialize)]
pub struct OpenLine {
    pub id: i64,
    #[serde(flatten)]
    pub line: Line,
    /// number of the draft the line is already in
    pub in_bestellung: Option<String>,
}

/// Suppliers with open (status 0, not archived) order lines.
pub async fn open_suppliers(db: &Db) -> Result<Vec<OpenSupplier>> {
    let rows = db
        .query(
            &format!(
                "SELECT CASE WHEN o.UseLief12 = 2 THEN o.Lief2_Adr_ID ELSE o.Lief1_Adr_ID END AS adr, COUNT(*) AS n FROM bestellen o \
                 WHERE o.Status = {} AND (o.Archiv = 0 OR o.Archiv IS NULL) GROUP BY CASE WHEN o.UseLief12 = 2 THEN o.Lief2_Adr_ID ELSE o.Lief1_Adr_ID END",
                codes::BEST_OFFEN
            ),
            &[],
        )
        .await?;
    let mut v = Vec::new();
    for r in rows {
        let Some(a) = r.int("adr") else { continue };
        let name = db.scalar("SELECT COALESCE(Firma, Bezeichnung) FROM adr WHERE ID = ?", &[Value::Int(a)]).await?.to_text().map(|s| s.trim().to_string()).unwrap_or_default();
        v.push(OpenSupplier { adr_id: a, lieferant: name, anzahl: r.int("n").unwrap_or(0) });
    }
    v.sort_by(|a, b| a.lieferant.to_lowercase().cmp(&b.lieferant.to_lowercase()));
    Ok(v)
}

/// Open order lines (status 0, not archived) of supplier `adr`.
pub async fn open_lines(db: &Db, adr: i64) -> Result<Vec<OpenLine>> {
    let rows = db
        .query(
            &format!(
                "{LINE_SELECT} WHERE o.Status = {} AND (o.Archiv = 0 OR o.Archiv IS NULL) \
                 AND ((o.UseLief12 = 2 AND o.Lief2_Adr_ID = ?) OR ((o.UseLief12 IS NULL OR o.UseLief12 <> 2) AND o.Lief1_Adr_ID = ?)) ORDER BY o.ID",
                codes::BEST_OFFEN
            ),
            &[Value::Int(adr), Value::Int(adr)],
        )
        .await?;
    let ids: Vec<i64> = rows.iter().filter_map(|r| r.int("id")).collect();
    let drafts: Vec<(i64, String)> = match available(&*db.schema().await) && !ids.is_empty() {
        true => db
            .query(
                &format!(
                    "SELECT p.Bestellen_ID AS bid, b.Nummer AS nummer FROM {POS} p JOIN {TABLE} b ON b.ID = p.Bestellung_ID \
                     WHERE b.Status = 'Entwurf' AND p.Bestellen_ID IN ({})",
                    in_list(&ids)
                ),
                &[],
            )
            .await?
            .iter()
            .map(|r| (r.int("bid").unwrap_or_default(), trimmed(r, "nummer")))
            .collect(),
        false => Vec::new(),
    };
    Ok(rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let id = r.int("id").unwrap_or_default();
            OpenLine { id, line: line_of(i as i64 + 1, r), in_bestellung: drafts.iter().find(|d| d.0 == id).map(|d| d.1.clone()) }
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Create, change, cancel
// ---------------------------------------------------------------------------

/// A new purchase order.
#[derive(Debug, Default, Deserialize)]
pub struct NewPurchaseOrder {
    /// the supplier (adr.ID); without: the one of the lines
    pub lieferant_id: Option<i64>,
    /// order lines (`bestellen.ID`), open and of that supplier; printed in this order
    pub positionen: Vec<i64>,
    pub bemerkung: Option<String>,
}

/// Longest note (characters).
pub const MAX_NOTE: usize = 2000;

fn clean_note(n: Option<&str>) -> Result<Option<String>> {
    let n = n.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if n.as_ref().is_some_and(|s| s.chars().count() > MAX_NOTE) {
        return Err(invalid(format!("Bemerkung: höchstens {MAX_NOTE} Zeichen")));
    }
    Ok(n)
}

/// Creates a draft with its number `BE…` from the open lines given.
pub async fn create(db: &Db, actor: &Actor, n: &NewPurchaseOrder) -> Result<PurchaseOrder> {
    ensure(db).await?;
    let note = clean_note(n.bemerkung.as_deref())?;
    // the whole transaction again after a deadlock (number range, see `sales::next_number`)
    let id = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let (adr, rows) = checked_lines(&mut tx, &n.positionen, n.lieferant_id, None).await?;
        let sup = supplier(&mut tx, adr).await?;
        if sup.gesperrt {
            return Err(conflict(format!("Lieferant „{}“ ist gesperrt (Adressen → Gesperrt)", sup.party.name)));
        }
        let today = super::today();
        let nummer = sales::next_number(&mut tx, DocKind::PurchaseOrder, today.year()).await?;
        invoice::check_number(&nummer)?;
        let lines = lines_of(&rows);
        let mut d = Data::new();
        d.insert("nummer".into(), Value::Text(nummer.clone()));
        d.insert("status".into(), Value::Text(DRAFT.into()));
        d.insert("datum".into(), Value::Date(today));
        d.insert("adr_id".into(), Value::Int(adr));
        d.insert("lieferant_name".into(), Value::Text(sup.party.name.chars().take(100).collect()));
        d.insert("bemerkung".into(), note.clone().map(Value::Text).unwrap_or(Value::Null));
        d.insert("summe".into(), decimal::crud_value(sum(&lines), Scale::Money));
        d.insert("erstellt_von".into(), Value::Text(actor.user.chars().take(100).collect()));
        let id = crud::insert(&mut tx, TABLE, &d).await?;
        write_lines(&mut tx, id, &lines).await?;
        tx.commit().await?;
        tracing::info!("Bestellung {nummer} an {} angelegt ({})", sup.party.name, actor.user);
        Ok(id)
    })
    .await?;
    get(db, id).await
}

/// Change of a draft: only the given parts change.
#[derive(Debug, Default, Deserialize)]
pub struct DraftPatch {
    /// the new set of lines (same supplier; order as given)
    pub positionen: Option<Vec<i64>>,
    /// Some(None) or "" clears the note
    #[serde(default, deserialize_with = "some_or_null")]
    pub bemerkung: Option<Option<String>>,
}

fn some_or_null<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?))
}

/// Locks draft `id` for a change (refused once sent or cancelled).
async fn locked_draft(tx: &mut Tx, id: i64) -> Result<Row> {
    let h = crud::lock_row(tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Bestellung #{id} nicht gefunden")))?;
    let st = trimmed(&h, "status");
    if st != DRAFT {
        return Err(conflict(format!("Bestellung {} ist {st} und lässt sich nicht mehr ändern", trimmed(&h, "nummer"))));
    }
    Ok(h)
}

pub async fn update_draft(db: &Db, actor: &Actor, id: i64, p: &DraftPatch) -> Result<PurchaseOrder> {
    ensure(db).await?;
    if p.positionen.is_none() && p.bemerkung.is_none() {
        return Err(invalid("Keine Änderung angegeben"));
    }
    refuse_while_sending(db, id)?;
    // the whole transaction again after a deadlock (it locks the draft, then its lines)
    crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let h = locked_draft(&mut tx, id).await?;
        let adr = h.int("adr_id").unwrap_or_default();
        let mut d = Data::new();
        if let Some(ids) = &p.positionen {
            let (_, rows) = checked_lines(&mut tx, ids, Some(adr), Some(id)).await?;
            let lines = lines_of(&rows);
            write_lines(&mut tx, id, &lines).await?;
            d.insert("summe".into(), decimal::crud_value(sum(&lines), Scale::Money));
        }
        if let Some(b) = &p.bemerkung {
            d.insert("bemerkung".into(), clean_note(b.as_deref())?.map(Value::Text).unwrap_or(Value::Null));
        }
        if !d.is_empty() {
            crud::update(&mut tx, TABLE, id, &d).await?;
        }
        tx.commit().await?;
        Ok(())
    })
    .await?;
    get(db, id).await
}

/// Cancels a draft: its number stays used, its lines are free again.
pub async fn cancel(db: &Db, actor: &Actor, id: i64) -> Result<PurchaseOrder> {
    ensure(db).await?;
    refuse_while_sending(db, id)?;
    let mut tx = db.begin(&actor.user).await?;
    let h = locked_draft(&mut tx, id).await?;
    // its e-mail went out already: complete it instead (see `finish`)
    let sent: i64 = tx
        .scalar(&format!("SELECT COUNT(*) FROM {LOG} WHERE Bestellung_ID = ? AND Ok = 1"), &[Value::Int(id)])
        .await?
        .as_i64()
        .unwrap_or(0);
    if sent > 0 {
        return Err(conflict(format!(
            "Bestellung {} wurde schon per E-Mail versendet und lässt sich nicht stornieren: „Versand abschließen“ setzt sie auf versendet",
            trimmed(&h, "nummer")
        )));
    }
    crud::update(&mut tx, TABLE, id, &crate::data! {"status" => CANCELLED}).await?;
    tx.commit().await?;
    tracing::info!("Bestellung {} storniert ({})", trimmed(&h, "nummer"), actor.user);
    get(db, id).await
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

/// What the PDF is made from.
struct View {
    nummer: String,
    datum: NaiveDate,
    lines: Vec<Line>,
    bemerkung: Option<String>,
    supplier: Supplier,
    company: invoice::Company,
    logo: Option<super::invoicepdf::Logo>,
    /// the clerk ("Ihr Ansprechpartner: …", `clerk::line`)
    ansprechpartner: Option<String>,
}

const COMPANY_ADDRESS: &str = "Betriebsdaten unvollständig: Lieferanschrift und Absender brauchen Name, Straße, PLZ und Ort (Einstellungen → Betrieb)";

/// Reads what the PDF of draft or document `po` shows today (company, supplier, logo).
/// Stores the clerk the kept final PDF names (see `clerk::keep`); a failure
/// is logged only: the mail and the PDF are what count.
async fn keep_clerk(db: &Db, id: i64, clerk: Option<&super::clerk::Clerk>) {
    if let Some(c) = clerk {
        if let Err(e) = super::clerk::keep(db, "bestellung", id, c).await {
            tracing::warn!("Sachbearbeiter zu Bestellung #{id} nicht gespeichert: {e}");
        }
    }
}

async fn view(db: &Db, po: &PurchaseOrder, datum: NaiveDate) -> Result<View> {
    let ext = invoice::Ext::of(db).await;
    let mut tx = db.begin_read().await?;
    let today = super::today();
    let company = invoice::company(&mut tx, &ext, today, false).await?.ok_or_else(|| super::sales_company::none_on(today))?;
    let p = &company.party;
    if [&p.name, &p.strasse, &p.plz, &p.ort].iter().any(|s| s.trim().is_empty()) {
        return Err(invalid(COMPANY_ADDRESS));
    }
    let supplier = supplier(&mut tx, po.adr_id).await?;
    let logo = invoice::load_logo(&mut tx, company.logo_id).await?;
    drop(tx);
    let ansprechpartner = super::clerk::get(db, "bestellung", po.id).await?.as_ref().map(super::clerk::line);
    Ok(View { nummer: po.nummer.clone(), datum, lines: po.positionen.clone(), bemerkung: po.bemerkung.clone(), supplier, company, logo, ansprechpartner })
}

/// The data of the template (`assets/invoice/bestellung.typ`).
fn template_data(v: &View) -> serde_json::Value {
    use serde_json::json;
    let cur = "EUR";
    let own_land = if v.company.party.land.is_empty() { "DE".to_string() } else { v.company.party.land.clone() };
    let land = match invoice::country_code(&v.supplier.land_raw, &own_land) {
        Some(c) if c == own_land => None,
        Some(c) => Some(einvoice::country_name(&c).to_uppercase()),
        None => Some(v.supplier.land_raw.to_uppercase()),
    };
    let summe = sum(&v.lines);
    let all_priced = v.lines.iter().all(|l| l.gesamt.is_some());
    json!({
        "titel": format!("Bestellung {}", v.nummer),
        "nummer": v.nummer,
        "datum": einvoice::de_date(v.datum),
        "verkaeufer": v.company.party,
        "banken": v.company.banken,
        "lieferant": v.supplier.party,
        "lieferant_land": land,
        "kundennr": v.supplier.kunde_nr,
        "lieferanschrift": v.company.party,
        "positionen": v.lines.iter().map(|l| json!({
            "nr": l.nr,
            "artikelnr": l.artikelnr,
            "bezeichnung": l.bezeichnung,
            "beschreibung": l.beschreibung,
            "menge": einvoice::de_qty(l.menge),
            "einheit": l.einheit,
            "einzelpreis": l.einzelpreis.map(unit_price),
            "gesamt": l.gesamt.map(|g| einvoice::de_money(g, cur)),
        })).collect::<Vec<_>>(),
        "summe": summe.map(|s| einvoice::de_money(s, cur)),
        "summe_text": if all_priced { "Summe laut Angebot" } else { "Summe der Positionen mit Preis laut Angebot" },
        "bemerkung": v.bemerkung,
        "ansprechpartner": v.ansprechpartner,
    })
}

async fn render_pdf(store: &Store, v: &View, draft: bool) -> Result<Vec<u8>> {
    let template = store.order_template()?;
    let data = template_data(v);
    let day = v.datum;
    let logo = v.logo.as_ref().map(|l| super::invoicepdf::Logo { bytes: l.bytes.clone(), ext: l.ext.clone() });
    tokio::task::spawn_blocking(move || match draft {
        true => super::invoicepdf::render_draft(&template, &data, logo.as_ref(), day),
        false => super::invoicepdf::render_plain(&template, &data, logo.as_ref(), day),
    })
    .await
    .map_err(|e| anyhow!("PDF-Erzeugung abgebrochen: {e}"))?
    // the shared renderer speaks of invoices
    .map_err(|e| anyhow!("{}", e.to_string().replacen("Rechnungsvorlage", "Bestellvorlage", 1)))
}

/// Preview of a draft: as it would be sent today, with "ENTWURF" across every
/// page. Nothing stored. A sent document: its stored PDF ([`pdf`]).
pub async fn preview(db: &Db, store: &Store, id: i64) -> Result<Vec<u8>> {
    preview_as(db, store, id, "").await
}

/// [`preview`] with the clerk the purchase order would name when `user` sent it.
pub async fn preview_as(db: &Db, store: &Store, id: i64, user: &str) -> Result<Vec<u8>> {
    let po = get(db, id).await?;
    if po.status != DRAFT {
        return Err(invalid("Die Vorschau gibt es nur für Entwürfe; eine versendete Bestellung als PDF öffnen"));
    }
    if po.positionen.is_empty() {
        return Err(invalid("Die Bestellung hat keine Positionen"));
    }
    let mut v = view(db, &po, super::today()).await?;
    if v.ansprechpartner.is_none() {
        v.ansprechpartner = super::clerk::of_user(db, user).await?.as_ref().map(super::clerk::line);
    }
    render_pdf(store, &v, true).await
}

/// The stored PDF of a sent purchase order: file name and bytes, SHA-256 checked.
pub async fn pdf(db: &Db, store: &Store, id: i64) -> Result<(String, Vec<u8>)> {
    ensure(db).await?;
    let r = db
        .query_one(&format!("SELECT Nummer, Datei, Sha256 FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Bestellung #{id} nicht gefunden")))?;
    let rel = opt_trimmed(&r, "datei").ok_or_else(|| invalid("Ein Entwurf hat noch kein PDF: die Vorschau öffnen oder die Bestellung versenden"))?;
    let path = store.path(&rel)?;
    let bytes = tokio::fs::read(&path).await.map_err(|e| not_found(format!("PDF {} nicht lesbar: {e}", path.display())))?;
    let sha = super::datasheets::sha256_hex(&bytes);
    match opt_trimmed(&r, "sha256") {
        Some(s) if s.eq_ignore_ascii_case(&sha) => Ok((format!("{}.pdf", trimmed(&r, "nummer")), bytes)),
        Some(_) => Err(conflict(format!("PDF {} wurde nach dem Versand verändert (SHA-256 stimmt nicht)", path.display()))),
        None => Err(conflict("Für diese Bestellung ist kein SHA-256 gespeichert: das PDF lässt sich nicht prüfen")),
    }
}

// ---------------------------------------------------------------------------
// Mail
// ---------------------------------------------------------------------------

/// The lines as plain text for `{{positionen}}` (one block per line, the
/// sum at the end where prices exist).
pub fn lines_text(lines: &[Line]) -> String {
    let cur = "EUR";
    let mut out = Vec::new();
    for l in lines {
        let mut detail = Vec::new();
        if !l.artikelnr.is_empty() {
            detail.push(format!("Art.-Nr. {}", l.artikelnr));
        }
        detail.push(format!("Menge {} {}", einvoice::de_qty(l.menge), l.einheit));
        if let Some(p) = l.einzelpreis {
            detail.push(format!("Preis laut Angebot {}", unit_price(p)));
        }
        if let Some(r) = l.rabatt {
            detail.push(format!("abzgl. {} % Rabatt", einvoice::de_qty(r)));
        }
        if let Some(g) = l.gesamt {
            detail.push(format!("Gesamt {}", einvoice::de_money(g, cur)));
        }
        let mut block = format!("{}) {}\n   {}", l.nr, l.bezeichnung, detail.join(" · "));
        // the board house finds the files by this name (no attachment)
        if let Some(g) = &l.gerber {
            block.push_str(&format!("\n   {GERBER_LABEL} {g}"));
        }
        out.push(block);
    }
    let mut s = out.join("\n");
    if let Some(total) = sum(lines) {
        let label = if lines.iter().all(|l| l.gesamt.is_some()) { "Summe laut Angebot" } else { "Summe der Positionen mit Preis laut Angebot" };
        s.push_str(&format!("\n\n{label}: {}", einvoice::de_money(total, cur)));
    }
    s
}

/// The placeholder values of a purchase order.
pub fn values(po: &PurchaseOrder, datum: NaiveDate, kunde_nr: Option<&str>, firma: &str, anrede: &str) -> Vec<(&'static str, String)> {
    vec![
        ("anrede", anrede.to_string()),
        ("nummer", po.nummer.clone()),
        ("datum", einvoice::de_date(datum)),
        ("lieferant", po.lieferant.clone()),
        ("kundennummer", kunde_nr.unwrap_or_default().to_string()),
        ("firma", firma.to_string()),
        ("positionen", lines_text(&po.positionen)),
        ("summe", sum(&po.positionen).map(|s| einvoice::de_money(s, "EUR")).unwrap_or_default()),
    ]
}

/// Send log of purchase order `id`, newest first.
pub async fn log(db: &Db, id: i64) -> Result<Vec<LogEntry>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let konto = if db.schema().await.has_col(LOG, "konto") { ", Konto" } else { "" };
    let rows = db
        .query(
            &format!("SELECT ID, Zeit, An, Bcc, Absender, Betreff, Message_ID, Benutzer, Ok, Fehler{konto} FROM {LOG} WHERE Bestellung_ID = ? ORDER BY Zeit DESC, ID DESC"),
            &[Value::Int(id)],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| LogEntry {
            id: r.int("id").unwrap_or_default(),
            art: LOG_ART.into(),
            zeit: opt_trimmed(r, "zeit"),
            an: trimmed(r, "an"),
            bcc: opt_trimmed(r, "bcc"),
            absender: opt_trimmed(r, "absender"),
            betreff: opt_trimmed(r, "betreff"),
            message_id: opt_trimmed(r, "message_id"),
            benutzer: opt_trimmed(r, "benutzer"),
            konto: opt_trimmed(r, "konto"),
            ok: r.int("ok").unwrap_or(0) != 0,
            fehler: opt_trimmed(r, "fehler"),
        })
        .collect())
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

struct Attempt<'a> {
    an: &'a str,
    bcc: Option<&'a str>,
    absender: &'a str,
    betreff: &'a str,
    message_id: Option<&'a str>,
    fehler: Option<&'a str>,
    /// the sending mail account (short name)
    konto: Option<&'a str>,
}

async fn write_log(db: &Db, actor: &Actor, id: i64, a: &Attempt<'_>) -> Result<i64> {
    let mut tx = db.begin(&actor.user).await?;
    let opt = |s: Option<&str>, n: usize| s.map(|s| Value::Text(cut(s, n))).unwrap_or(Value::Null);
    let mut d = Data::new();
    d.insert("bestellung_id".into(), Value::Int(id));
    d.insert("zeit".into(), Value::DateTime(crate::db::value::now()));
    d.insert("an".into(), Value::Text(cut(a.an, 500)));
    d.insert("bcc".into(), opt(a.bcc, 250));
    d.insert("absender".into(), Value::Text(cut(a.absender, 250)));
    d.insert("betreff".into(), Value::Text(cut(a.betreff, 255)));
    d.insert("message_id".into(), opt(a.message_id, 255));
    d.insert("benutzer".into(), Value::Text(cut(&actor.user, 100)));
    d.insert("ok".into(), Value::Int(a.fehler.is_none() as i64));
    d.insert("fehler".into(), opt(a.fehler, 4000));
    if tx.schema.has_col(LOG, "konto") {
        d.insert("konto".into(), opt(a.konto, 32));
    }
    let n = crud::insert(&mut tx, LOG, &d).await?;
    tx.commit().await?;
    Ok(n)
}

/// Company name, e-mail and the version valid today.
async fn company_now(db: &Db) -> Result<(String, Option<String>, Option<super::sales_company::Company>)> {
    Ok(match super::sales_company::valid_on(db, super::today()).await? {
        Some(c) => (c.name.clone().unwrap_or_default(), c.email.clone(), Some(c)),
        None => (String::new(), None, None),
    })
}

/// Our customer number at the supplier as the document shows it.
async fn customer_number(db: &Db, po: &PurchaseOrder) -> Result<Option<String>> {
    if po.status != DRAFT {
        return Ok(po.kunde_nr.clone());
    }
    let r = db.query_one("SELECT KundNr, Kunde FROM adr WHERE ID = ?", &[Value::Int(po.adr_id)]).await?;
    Ok(r.filter(|r| r.int("kunde").unwrap_or(0) == 0).and_then(|r| opt_trimmed(&r, "kundnr")))
}

/// The send dialog prefilled.
#[derive(Debug, Clone, Serialize)]
pub struct Prepared {
    pub bestellung_id: i64,
    pub nummer: String,
    pub status: String,
    pub an: String,
    /// bestellung, allgemein, adresse (adr.EMail) or empty
    pub an_quelle: String,
    pub bcc: Option<String>,
    pub betreff: String,
    pub text: String,
    pub anhang: String,
    pub mail: mail::Status,
    pub versand: Vec<LogEntry>,
    /// the mail stored as draft (`doc_drafts`, v36)
    pub entwuerfe: Vec<super::doc_drafts::Entry>,
    /// sent before: sending again needs `erneut`
    pub schon_versendet: bool,
    /// why it cannot be sent now (empty: it can)
    pub probleme: Vec<String>,
    /// notes that do not block sending
    pub hinweise: Vec<String>,
    /// sent but not completed: [`finish`] instead of sending
    pub abschluss_offen: bool,
    /// the clerk the mail names (stored at the first send, else the user who sends)
    pub sachbearbeiter: Option<super::clerk::Clerk>,
}

/// Prefilled send dialog of purchase order `id` (refused when cancelled).
pub async fn prepare(db: &Db, status: mail::Status, actor: &Actor, id: i64) -> Result<Prepared> {
    let po = get(db, id).await?;
    if po.status == CANCELLED {
        return Err(invalid(format!("Bestellung {} ist storniert und wird nicht versendet", po.nummer)));
    }
    let (firma, bcc, c) = company_now(db).await?;
    let r = super::address_emails::resolve_rows(db, Some(po.adr_id), super::address_emails::FOR_ORDER).await?;
    let datum = if po.status == DRAFT { super::today() } else { po.datum.unwrap_or_else(super::today) };
    let kn = customer_number(db, &po).await?;
    let clerk = super::clerk::current(db, actor.person(), "bestellung", id).await?;
    let mut vals = values(&po, datum, kn.as_deref(), &firma, &salutation_of(r.rows.first()));
    vals.extend(super::clerk::values(clerk.as_ref()));
    let (s, t) = pick(c.as_ref());
    let t = super::clerk::drop_empty_lines(&t, clerk.as_ref());
    // the footer of the organisation, visible and editable in the dialog
    let sig = super::mail_footer::rendered(db, clerk.as_ref()).await?;
    Ok(Prepared {
        bestellung_id: id,
        entwuerfe: super::doc_drafts::list(db, "bestellung", id).await?,
        nummer: po.nummer.clone(),
        status: po.status.clone(),
        an: r.emails.join(", "),
        an_quelle: r.source,
        // "BCC an mich": the sending account's address, else the company e-mail
        bcc: status.bcc.clone().or(bcc),
        betreff: render_subject(&s, &vals),
        text: super::mail_footer::append(&render(&t, &vals), sig.as_deref()),
        anhang: format!("{}.pdf", po.nummer),
        mail: status,
        schon_versendet: already_sent(db, &po),
        probleme: po.probleme.clone(),
        hinweise: po.hinweise.clone(),
        abschluss_offen: po.abschluss_offen,
        versand: po.versand,
        sachbearbeiter: clerk,
    })
}

fn already_sent(db: &Db, po: &PurchaseOrder) -> bool {
    po.status == SENT || is_unlogged(db, po.id) || po.versand.iter().any(|e| e.ok)
}

/// A send request (GUI dialog, MCP).
#[derive(Debug, Clone, Deserialize, Default)]
pub struct SendRequest {
    /// recipient(s), `,` or `;` separated; empty: the supplier's
    #[serde(default)]
    pub an: Option<String>,
    /// blind copy to the company's own e-mail (default true)
    #[serde(default)]
    pub bcc: Option<bool>,
    #[serde(default)]
    pub betreff: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    /// required: the user checked recipients and text
    #[serde(default)]
    pub confirm: bool,
    /// required when it was sent before
    #[serde(default)]
    pub erneut: bool,
    /// store the mail as draft in the account's Drafts folder instead of
    /// sending it (no `confirm` needed; the order stays a draft, its final
    /// PDF is stored with the draft)
    #[serde(default)]
    pub entwurf: bool,
}

/// Result of a successful send.
#[derive(Debug, Clone, Serialize)]
pub struct Sent {
    pub ok: bool,
    pub nummer: String,
    pub message_id: String,
    pub an: String,
    pub bcc: Option<String>,
    pub anhang: String,
    /// the order lines set to "bestellt" (first send only)
    pub positionen_bestellt: usize,
    /// 0 when the log row could not be written (see `warnung`)
    pub protokoll_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnung: Option<String>,
    /// stored as draft in this folder instead of sent (`entwurf`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entwurf_ordner: Option<String>,
}

/// Sent, but the log row or the document could not be written (database, ID):
/// treated like a logged send, so nothing goes out twice by accident.
static UNLOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn key(db: &Db, id: i64) -> String {
    format!("{}#bestellung#{id}", db.display_url)
}

fn mark_unlogged(db: &Db, id: i64) {
    let k = key(db, id);
    let mut v = UNLOGGED.lock().unwrap_or_else(|e| e.into_inner());
    if !v.contains(&k) {
        v.push(k);
    }
}

fn is_unlogged(db: &Db, id: i64) -> bool {
    UNLOGGED.lock().unwrap_or_else(|e| e.into_inner()).contains(&key(db, id))
}

static SENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct SendingGuard(String);

impl SendingGuard {
    fn take(db: &Db, id: i64) -> Result<SendingGuard> {
        let k = key(db, id);
        let mut s = SENDING.lock().unwrap_or_else(|e| e.into_inner());
        if s.contains(&k) {
            return Err(conflict("Diese Bestellung wird gerade versendet: bitte warten"));
        }
        s.push(k.clone());
        Ok(SendingGuard(k))
    }
}

fn is_sending(db: &Db, id: i64) -> bool {
    SENDING.lock().unwrap_or_else(|e| e.into_inner()).contains(&key(db, id))
}

/// A draft being sent right now is not changed or cancelled.
fn refuse_while_sending(db: &Db, id: i64) -> Result<()> {
    match is_sending(db, id) {
        true => Err(conflict("Diese Bestellung wird gerade versendet: Änderungen erst danach")),
        false => Ok(()),
    }
}

/// Refuses a blocked supplier (checked again at send time).
async fn refuse_blocked(db: &Db, adr: i64) -> Result<()> {
    let r = db.query_one("SELECT Gesperrt, COALESCE(Firma, Bezeichnung) AS name FROM adr WHERE ID = ?", &[Value::Int(adr)]).await?;
    match r {
        Some(r) if r.int("gesperrt").unwrap_or(0) != 0 => Err(conflict(format!("Lieferant „{}“ ist gesperrt (Adressen → Gesperrt)", trimmed(&r, "name")))),
        Some(_) => Ok(()),
        None => Err(not_found(format!("Lieferant (Adresse #{adr}) nicht gefunden"))),
    }
}

impl Drop for SendingGuard {
    fn drop(&mut self) {
        SENDING.lock().unwrap_or_else(|e| e.into_inner()).retain(|k| *k != self.0);
    }
}

/// Where the PDF of a purchase order sent on `datum` is stored (relative to the store).
fn final_rel(nummer: &str, datum: NaiveDate) -> String {
    format!("{SUBDIR}/{}/{nummer}.pdf", datum.year())
}

/// Renders the final PDF of a draft and stores it (read-only); the guard
/// removes it again unless kept.
async fn store_final(store: &Store, v: &View) -> Result<(String, String, Vec<u8>, Written)> {
    invoice::check_number(&v.nummer)?;
    let bytes = render_pdf(store, v, false).await?;
    let rel = final_rel(&v.nummer, v.datum);
    let path = store.path(&rel)?;
    // a file without a successful send (aborted attempt, crash): never mailed,
    // so it is set aside instead of blocking the order for good
    if path.exists() {
        let aside = path.with_extension(format!("pdf.verworfen-{}", chrono::Local::now().format("%Y%m%d%H%M%S")));
        std::fs::rename(&path, &aside).map_err(|e| anyhow!("Altes PDF {} nicht beiseitelegbar: {e}", path.display()))?;
        tracing::warn!("Bestellung {}: PDF ohne erfolgreichen Versand beiseitegelegt: {}", v.nummer, aside.display());
    }
    let (p2, b2, nr) = (path.clone(), bytes.clone(), v.nummer.clone());
    tokio::task::spawn_blocking(move || invoice::write_pdf(&p2, &nr, &b2)).await.map_err(|e| anyhow!("Schreiben abgebrochen: {e}"))??;
    let sha = super::datasheets::sha256_hex(&bytes);
    Ok((rel, sha, bytes, Written(Some(path))))
}

/// After the first successful send, in one transaction: the document is
/// locked as sent (snapshot, file, hash) and its order lines become
/// "bestellt" with the send date – only lines still open, not archived and of
/// this supplier; an order number already in a line stays. Returns the lines
/// changed and what was left out (the mail is out: warnings, no error).
async fn mark_sent(db: &Db, actor: &Actor, po: &PurchaseOrder, v: &View, datei: &str, sha: &str) -> Result<(usize, Vec<String>)> {
    // the whole transaction again after a deadlock (draft first, then its lines
    // in id order; receipts take a sent purchase order before their line too)
    crate::db::retry_deadlock(|| mark_sent_once(db, actor, po, v, datei, sha)).await
}

async fn mark_sent_once(db: &Db, actor: &Actor, po: &PurchaseOrder, v: &View, datei: &str, sha: &str) -> Result<(usize, Vec<String>)> {
    let mut tx = db.begin(&actor.user).await?;
    locked_draft(&mut tx, po.id).await?;
    write_lines(&mut tx, po.id, &v.lines).await?;
    let day = v.datum.format("%Y-%m-%d").to_string();
    let mut ids: Vec<i64> = v.lines.iter().map(|l| l.bestellen_id).collect();
    ids.sort_unstable();
    let mut n = 0;
    let mut warn = Vec::new();
    for bid in ids {
        let Some(row) = crud::lock_row(&mut tx, "bestellen", bid).await? else {
            warn.push(format!("Bestellposition #{bid} wurde inzwischen gelöscht"));
            continue;
        };
        // never moves a delivered, stored or cancelled line back to "bestellt"
        if let Some(p) = line_problem(&row, po.adr_id) {
            warn.push(format!("{p}: nicht auf „bestellt“ gesetzt"));
            continue;
        }
        let mut d = crate::data! {"status" => codes::BEST_BESTELLT, "sdatum" => day.clone()};
        match opt_trimmed(&row, "auftrag") {
            None => {
                d.insert("auftrag".into(), tx.schema.coerce("bestellen", "auftrag", Value::Text(po.nummer.clone())));
            }
            Some(a) if a == po.nummer => {}
            Some(a) => warn.push(format!("Bestellposition #{bid}: die Bestellnr. „{a}“ bleibt stehen ({} nicht eingetragen)", po.nummer)),
        }
        crud::update(&mut tx, "bestellen", bid, &d).await?;
        n += 1;
    }
    let mut d = Data::new();
    d.insert("status".into(), Value::Text(SENT.into()));
    d.insert("datum".into(), Value::Date(v.datum));
    d.insert("lieferant_name".into(), Value::Text(cut(&v.supplier.party.name, 100)));
    d.insert("kunde_nr".into(), v.supplier.kunde_nr.as_deref().map(|k| Value::Text(cut(k, 30))).unwrap_or(Value::Null));
    d.insert("summe".into(), decimal::crud_value(sum(&v.lines), Scale::Money));
    d.insert("datei".into(), Value::Text(datei.into()));
    d.insert("sha256".into(), Value::Text(sha.into()));
    d.insert("versendet_von".into(), Value::Text(cut(&actor.user, 100)));
    d.insert("versendet_am".into(), Value::DateTime(crate::db::value::now()));
    crud::update(&mut tx, TABLE, po.id, &d).await?;
    tx.commit().await?;
    Ok((n, warn))
}

/// Result of [`finish`].
#[derive(Debug, Clone, Serialize)]
pub struct Finished {
    pub nummer: String,
    pub positionen_bestellt: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnung: Option<String>,
}

/// Completes a draft whose e-mail went out (successful log row) but which was
/// not marked sent (database error, restart): marks it sent with the stored
/// PDF of that send – nothing is sent again. Needs the stored file.
pub async fn finish(db: &Db, store: &Store, actor: &Actor, id: i64) -> Result<Finished> {
    let _guard = SendingGuard::take(db, id)?;
    let po = get(db, id).await?;
    if po.status != DRAFT {
        return Err(conflict(format!("Bestellung {} ist {} – nichts abzuschließen", po.nummer, po.status)));
    }
    // the oldest successful send: the PDF that went out
    let Some(sent) = po.versand.iter().rev().find(|e| e.ok) else {
        return Err(conflict(format!("Bestellung {} wurde noch nicht erfolgreich versendet: „Per E-Mail senden“", po.nummer)));
    };
    let datum = sent.zeit.as_deref().and_then(|z| NaiveDate::parse_from_str(z.get(..10).unwrap_or(z), "%Y-%m-%d").ok()).unwrap_or_else(super::today);
    let rel = final_rel(&po.nummer, datum);
    let path = store.path(&rel)?;
    let bytes = tokio::fs::read(&path).await.map_err(|e| {
        conflict(format!(
            "Bestellung {}: das versendete PDF {} fehlt ({e}); erneut senden (mit Rückfrage) legt ein neues an",
            po.nummer,
            path.display()
        ))
    })?;
    let sha = super::datasheets::sha256_hex(&bytes);
    let v = view(db, &po, datum).await?;
    let (n, warn) = mark_sent(db, actor, &po, &v, &rel, &sha).await?;
    tracing::info!("Bestellung {} nachträglich als versendet abgeschlossen ({})", po.nummer, actor.user);
    Ok(Finished { nummer: po.nummer, positionen_bestellt: n, warnung: (!warn.is_empty()).then(|| warn.join("; ")) })
}

/// Longest mail text accepted (characters).
pub const MAX_TEXT: usize = super::invoice_mail::MAX_TEXT;

/// Sends purchase order `id` by e-mail. The first send renders and stores the
/// final PDF and marks the order lines "bestellt"; a later one attaches the
/// stored PDF (needs `erneut`). `cfg`: the mail settings.
pub async fn send(db: &Db, store: &Store, cfg: Result<mail::Config>, actor: &Actor, id: i64, req: &SendRequest) -> Result<Sent> {
    // a draft is checked later, in the mail app, before it is sent
    if !req.confirm && !req.entwurf {
        return Err(invalid("Versand braucht die ausdrückliche Bestätigung (confirm: true): Empfänger und Text vorher prüfen"));
    }
    let po = get(db, id).await?;
    if po.status == CANCELLED {
        return Err(invalid(format!("Bestellung {} ist storniert und wird nicht versendet", po.nummer)));
    }
    let first = po.status == DRAFT;
    if first && !po.probleme.is_empty() {
        return Err(invalid(format!("Bestellung {} lässt sich so nicht versenden: {}", po.nummer, po.probleme.join("; "))));
    }
    let mut cfg = cfg.map_err(|e| invalid(e.to_string()))?;
    let _guard = SendingGuard::take(db, id)?;
    // read again under the guard: a send that just finished, a change or a
    // cancellation in between is seen
    let po = get(db, id).await?;
    if po.status == CANCELLED {
        return Err(invalid(format!("Bestellung {} ist storniert und wird nicht versendet", po.nummer)));
    }
    let first = po.status == DRAFT;
    if first && !po.probleme.is_empty() {
        return Err(invalid(format!("Bestellung {} lässt sich so nicht versenden: {}", po.nummer, po.probleme.join("; "))));
    }
    if po.abschluss_offen {
        return Err(conflict(format!(
            "Bestellung {} wurde schon per E-Mail versendet, aber nicht abgeschlossen: erst „Versand abschließen“ (setzt sie ohne erneuten Versand auf versendet)",
            po.nummer
        )));
    }
    refuse_blocked(db, po.adr_id).await?;
    if already_sent(db, &po) && !req.erneut && !req.entwurf {
        let prev = po.versand.iter().find(|e| e.ok);
        return Err(conflict(match prev {
            Some(p) => format!(
                "Bestellung {} wurde schon am {} an {} versendet: erneut senden nur nach Rückfrage (erneut: true)",
                po.nummer,
                p.zeit.clone().unwrap_or_default(),
                p.an
            ),
            None => format!("Bestellung {} wurde schon versendet: erneut senden nur nach Rückfrage (erneut: true)", po.nummer),
        }));
    }
    let resolved = super::address_emails::resolve_rows(db, Some(po.adr_id), super::address_emails::FOR_ORDER).await?;
    let given = req.an.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let an_text = match given {
        Some(a) => a.to_string(),
        None => resolved.emails.join(", "),
    };
    let to = mail::mailboxes(&an_text).map_err(|e| invalid(format!("Empfänger: {e}")))?;
    if to.is_empty() {
        return Err(invalid("Kein Empfänger: E-Mail-Adresse eintragen (beim Lieferanten unter E-Mail-Adressen oder im Dialog)"));
    }
    let anrede = match given {
        None => salutation_of(resolved.rows.first()),
        Some(_) => salutation_of(resolved.first_contact(&to[0].email.to_string())),
    };
    let an_text = to.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", ");
    let (firma, own_mail, company) = company_now(db).await?;
    let bcc = match req.bcc.unwrap_or(true) {
        false => Vec::new(),
        // the sending mail account's own address, else the company e-mail
        true => match &cfg.bcc {
            Some(m) => vec![m.clone()],
            None => {
                let e = own_mail.ok_or_else(|| invalid("BCC an mich: unter Einstellungen → Betrieb ist keine E-Mail-Adresse eingetragen"))?;
                mail::mailboxes(&e).map_err(|e| invalid(format!("E-Mail des Betriebs: {e}")))?
            }
        },
    };
    let bcc_text = (!bcc.is_empty()).then(|| bcc.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", "));
    let datum = if first { super::today() } else { po.datum.unwrap_or_else(super::today) };
    let kn = customer_number(db, &po).await?;
    // the clerk: the stored one, else the sender; stored only once the final
    // PDF naming them is kept (sent, or kept with a draft), never on failure
    let clerk = super::clerk::current(db, actor.person(), "bestellung", id).await?;
    if let Some(r) = super::clerk::reply_to(clerk.as_ref(), &cfg.sender) {
        cfg.reply_to = Some(r);
    }
    let mut vals = values(&po, datum, kn.as_deref(), &firma, &anrede);
    vals.extend(super::clerk::values(clerk.as_ref()));
    let (st, tt) = pick(company.as_ref());
    let tt = super::clerk::drop_empty_lines(&tt, clerk.as_ref());
    let footer = super::mail_footer::rendered(db, clerk.as_ref()).await?;
    let betreff = match req.betreff.as_deref().map(str::trim) {
        None => render_subject(&st, &vals),
        Some("") => return Err(invalid("Betreff ist leer")),
        Some(b) => b.to_string(),
    };
    let text = match req.text.as_deref() {
        // the template with the footer (the dialog shows both)
        None => super::mail_footer::append(&render(&tt, &vals), footer.as_deref()),
        Some(t) if t.trim().is_empty() => return Err(invalid("Text ist leer")),
        // the footer goes under every mail: added unless the text has it (or its own)
        Some(t) => super::mail_footer::ensure(t, footer.as_deref()),
    };
    if text.chars().count() > MAX_TEXT {
        return Err(invalid(format!("Text: höchstens {MAX_TEXT} Zeichen")));
    }
    if betreff.chars().count() > 255 {
        return Err(invalid("Betreff: höchstens 255 Zeichen"));
    }
    let absender = cfg.sender.to_string();
    // the attachment: first send – the final PDF, stored now; else the stored one
    let attachment = match first {
        true => match view(db, &po, datum).await {
            Ok(mut v) => {
                v.ansprechpartner = clerk.as_ref().map(super::clerk::line);
                store_final(store, &v).await.map(|(rel, sha, bytes, w)| (bytes, Some((v, rel, sha, w))))
            }
            Err(e) => Err(e),
        },
        false => pdf(db, store, id).await.map(|(_, b)| (b, None)),
    };
    let (bytes, fresh) = match attachment {
        Ok(a) => a,
        Err(e) if req.entwurf => return Err(e),
        Err(e) => {
            let msg = e.to_string();
            let a = Attempt { an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: None, fehler: Some(&msg), konto: cfg.konto.as_deref() };
            if let Err(le) = write_log(db, actor, id, &a).await {
                tracing::error!("Versandprotokoll zu Bestellung #{id} nicht geschrieben: {le}");
            }
            return Err(e);
        }
    };
    let anhang = format!("{}.pdf", po.nummer);
    let out = mail::Outgoing {
        to,
        bcc,
        subject: betreff.clone(),
        body: text,
        attachments: vec![mail::Attachment { name: anhang.clone(), content_type: "application/pdf".into(), bytes }],
    };
    if req.entwurf {
        let mut info = super::doc_drafts::Info { an: an_text.clone(), bcc: bcc_text.clone(), absender, betreff, ..Default::default() };
        // first mail: the final PDF stays with the draft; the order stays a draft until it is sent
        if let Some((v, rel, sha, _)) = &fresh {
            info.datum = Some(v.datum);
            info.datei = Some(rel.clone());
            info.sha256 = Some(sha.clone());
            info.stand = Some(lines_fingerprint(&v.lines));
        }
        let d = super::doc_drafts::store(db, &cfg, actor, "bestellung", id, None, &out, &info).await?;
        if let Some((_, _, _, written)) = fresh {
            written.keep();
            keep_clerk(db, id, clerk.as_ref()).await;
        }
        return Ok(Sent {
            ok: true,
            nummer: po.nummer.clone(),
            message_id: d.message_id,
            an: an_text,
            bcc: bcc_text,
            anhang,
            positionen_bestellt: 0,
            protokoll_id: 0,
            warnung: None,
            entwurf_ordner: Some(d.ordner),
        });
    }
    match mail::send_message(&cfg, &out).await {
        Ok((mid, copy)) => {
            tracing::info!("Bestellung {} per E-Mail an {} versendet von {} ({mid})", po.nummer, an_text, actor.user);
            let mut warnungen = Vec::new();
            let mut n = 0;
            if let Some((v, rel, sha, written)) = fresh {
                // the mail went out with this file: it stays in any case
                written.keep();
                keep_clerk(db, id, clerk.as_ref()).await;
                match mark_sent(db, actor, &po, &v, &rel, &sha).await {
                    Ok((k, w)) => {
                        n = k;
                        if !w.is_empty() {
                            warnungen.push(format!("Versendet; nicht alle Positionen auf „bestellt“ gesetzt: {}.", w.join("; ")));
                        }
                    }
                    Err(e) => {
                        tracing::error!("Bestellung {} versendet ({mid}), aber nicht als versendet gespeichert: {e}", po.nummer);
                        mark_unlogged(db, id);
                        warnungen.push(format!(
                            "Die E-Mail wurde versendet (Message-ID {mid}), die Bestellung ließ sich aber nicht als versendet speichern: {e}. „Versand abschließen“ holt das ohne erneuten Versand nach"
                        ));
                    }
                }
            }
            let a = Attempt { an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: Some(&mid), fehler: None, konto: cfg.konto.as_deref() };
            let log_id = match write_log(db, actor, id, &a).await {
                Ok(l) => l,
                Err(e) => {
                    tracing::error!("Versandprotokoll zu Bestellung #{id} ({mid}) nicht geschrieben: {e}");
                    mark_unlogged(db, id);
                    warnungen.push(format!("Die E-Mail wurde versendet (Message-ID {mid}), das Versandprotokoll ließ sich aber nicht schreiben: {e}"));
                    0
                }
            };
            // the copy into the account's IMAP folder Gesendet: after the log, in the background
            // and into the mail folders of the projects of its lines (`crate::projectmail`)
            if let Some(c) = copy {
                let mut projects: Vec<i64> = po.positionen.iter().filter_map(|l| l.projekt_id).filter(|p| *p > 0).collect();
                projects.sort_unstable();
                projects.dedup();
                c.spawn_for(projects, "bestellung", id);
            }
            Ok(Sent {
                ok: true,
                nummer: po.nummer.clone(),
                message_id: mid,
                an: an_text.clone(),
                bcc: bcc_text.clone(),
                anhang,
                positionen_bestellt: n,
                protokoll_id: log_id,
                warnung: (!warnungen.is_empty()).then(|| warnungen.join(" ")),
                entwurf_ordner: None,
            })
        }
        Err(e) => {
            // the stored file of a first send goes again (guard dropped)
            drop(fresh);
            let msg = e.to_string();
            let a = Attempt { an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: None, fehler: Some(&msg), konto: cfg.konto.as_deref() };
            if let Err(le) = write_log(db, actor, id, &a).await {
                tracing::error!("Versandprotokoll zu Bestellung #{id} nicht geschrieben: {le}");
            }
            Err(conflict(msg))
        }
    }
}

/// Fingerprint of the lines of a purchase order (what its PDF shows).
fn lines_fingerprint<T: std::fmt::Debug>(lines: &[T]) -> String {
    super::datasheets::sha256_hex(format!("{lines:?}").as_bytes())
}

/// The projects of the lines of `po` (for the copy into their mail folders).
fn line_projects(po: &PurchaseOrder) -> Vec<i64> {
    let mut projects: Vec<i64> = po.positionen.iter().filter_map(|l| l.projekt_id).filter(|p| *p > 0).collect();
    projects.sort_unstable();
    projects.dedup();
    projects
}

/// The mail app sent the stored draft `r` of a purchase order: an order
/// still in draft status is marked sent with the PDF stored with the draft
/// (only when file and lines are unchanged since; else a warning and
/// „Versand abschließen“ later), and its send log gets the row the dialog
/// would have written. Returns the projects and warnings.
pub async fn log_from_draft(db: &Db, store: &Store, actor: &Actor, r: &super::doc_drafts::Row, sent: &super::doc_drafts::SentInfo) -> Result<(Vec<i64>, Vec<String>)> {
    let _guard = SendingGuard::take(db, r.beleg_id)?;
    let po = get(db, r.beleg_id).await?;
    tracing::info!("Bestellung {} aus der Mail-App versendet ({}) von {}", po.nummer, sent.message_id, actor.user);
    let mut warn = Vec::new();
    if po.status == DRAFT {
        let check = async {
            let (Some(datum), Some(rel), Some(sha), Some(stand)) = (r.datum, r.datei.as_deref(), r.sha256.as_deref(), r.stand.as_deref()) else {
                anyhow::bail!("zum Entwurf ist kein PDF gespeichert");
            };
            let bytes = tokio::fs::read(store.path(rel)?).await.map_err(|e| anyhow!("das PDF des Entwurfs fehlt ({e})"))?;
            if super::datasheets::sha256_hex(&bytes) != sha {
                anyhow::bail!("das PDF des Entwurfs wurde inzwischen ersetzt");
            }
            let v = view(db, &po, datum).await?;
            if lines_fingerprint(&v.lines) != stand {
                anyhow::bail!("die Positionen haben sich seit dem Entwurf geändert");
            }
            mark_sent(db, actor, &po, &v, rel, sha).await
        };
        match check.await {
            Ok((_, w)) if !w.is_empty() => warn.push(format!("Versendet; nicht alle Positionen auf „bestellt“ gesetzt: {}.", w.join("; "))),
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("Bestellung {} aus der Mail-App versendet, aber nicht als versendet abgeschlossen: {e:#}", po.nummer);
                warn.push(format!("Bestellung {} versendet, aber nicht als versendet abgeschlossen: {e:#}", po.nummer));
            }
        }
    }
    let a = Attempt { an: &sent.an, bcc: sent.bcc.as_deref(), absender: &sent.absender, betreff: &sent.betreff, message_id: Some(&sent.message_id), fehler: None, konto: sent.konto.as_deref() };
    if let Err(e) = write_log(db, actor, r.beleg_id, &a).await {
        tracing::error!("Versandprotokoll zu Bestellung #{} ({}) nicht geschrieben: {e}", r.beleg_id, sent.message_id);
        mark_unlogged(db, r.beleg_id);
        warn.push(format!("Versendet, das Versandprotokoll der Bestellung ließ sich aber nicht schreiben: {e}"));
    }
    Ok((line_projects(&po), warn))
}

#[cfg(test)]
#[path = "purchase_order_tests.rs"]
pub(crate) mod tests;
