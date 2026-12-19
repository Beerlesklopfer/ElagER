// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Order confirmations (Auftragsbestätigungen, AB) of suppliers: what was
//! fetched from the mailbox (`crate::orderconfmail`), the order lines they
//! belong to and the changes they suggest. Tables: `db::ddl_orderconf` (v44).
//!
//! * **Supplier** of a mail: the sender's address equals an e-mail address of
//!   an address (`adr.EMail`, `EMail2`, `elager_adr_email`), else its domain
//!   equals the domain of one of them or of the web site (`adr.Internet`;
//!   free-mail domains never count). Several hits: only suppliers
//!   (`adr.Lieferant`), then only those with open order lines; still more
//!   than one, or none: the mail is left alone. A reply to one of our
//!   purchase orders (In-Reply-To/References = Message-ID of its send log)
//!   names supplier and purchase order directly.
//! * **Matching** (computed whenever an AB is shown, so it follows the order
//!   lines): candidates are the supplier's open order lines (status offen,
//!   bestellt, später, Teillieferung; not archived) ordered from it (supplier
//!   1, or 2 with `UseLief12` = 2). A position goes to the line whose order
//!   number (`Lief1_BestellNr`/`Lief2_BestellNr`) equals its article number
//!   (several: the lines of our purchase order, then the same quantity;
//!   still several: not assigned, with a note), else to the line whose
//!   description is clearly the most similar (character bigrams, at least
//!   0.55 and 0.1 ahead of the next). A position assigned by hand wins.
//! * **Changes** per assigned line: `auftrag` (the supplier's order number
//!   into `Auftrag`), `status` (offen/später → bestellt with today as
//!   `SDatum`), `menge` (the confirmed quantity in packs; a quantity equal
//!   to the ordered pieces counts as confirmed and is shown so) and `preis`
//!   (the unit price per pack, net before discount: a gross AB price is
//!   divided by the standard VAT rate of its date). Shipping and total are
//!   only shown: they belong to the incoming invoice later.
//! * **Apply**: only the changes the user ticked (keys `art:bestellen_id`),
//!   recomputed on the locked order lines in one transaction together with
//!   the assignment of the positions and the status `uebernommen` of the AB.
//!   Nothing is applied by itself.

use super::codes::{BEST_BESTELLT, BEST_OFFEN};
use super::invoice::dcol;
use super::orderconf_parse::Parsed;
use super::{conflict, invalid, not_found, today, Actor};
use crate::db::crud::{self, Data};
use crate::db::ddl_orderconf::{ATTACHMENTS, POS, TABLE};
use crate::db::decimal::{self, Scale};
use crate::db::schema::ColKind;
use crate::db::{Backend, Db, Row, RowExt, Tx, Value};
use anyhow::Result;
use chrono::NaiveDate;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as J};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::str::FromStr;

/// Status values.
pub const NEW: &str = "neu";
pub const APPLIED: &str = "uebernommen";
pub const REJECTED: &str = "abgelehnt";
pub const IGNORED: &str = "ignoriert";

/// How a position was assigned by hand.
pub const BY_HAND: &str = "manuell";

/// Largest PDF attachment kept (bytes).
pub const MAX_ATTACHMENT: usize = 20 << 20;
/// Longest text kept per AB (characters).
pub const MAX_TEXT: usize = 60_000;

const NEEDS_V44: &str = "Auftragsbestätigungen fehlen (ElageR-Erweiterung v44): ElageR einmal mit beschreibbarer Datenbank starten";

/// The tables exist (DDL v44) and EleLa's order lines.
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE) && schema.has_table(POS) && schema.has_table(ATTACHMENTS) && schema.has_table("bestellen")
}

fn require(schema: &crate::db::Schema) -> Result<()> {
    match available(schema) {
        true => Ok(()),
        false => Err(conflict(NEEDS_V44)),
    }
}

// ---------------------------------------------------------------------------
// Supplier of a mail
// ---------------------------------------------------------------------------

/// Domains of mail providers: an address there names one person, never a supplier's domain.
const FREEMAIL: &[&str] = &[
    "gmail.com", "googlemail.com", "web.de", "gmx.de", "gmx.net", "gmx.at", "gmx.ch", "t-online.de", "outlook.com", "outlook.de", "hotmail.com", "hotmail.de", "live.com", "live.de", "yahoo.com",
    "yahoo.de", "icloud.com", "me.com", "mac.com", "aol.com", "aol.de", "freenet.de", "posteo.de", "posteo.net", "mailbox.org", "proton.me", "protonmail.com", "online.de", "arcor.de", "1und1.de", "vodafone.de",
    "mail.de", "email.de", "gmx.com", "gmx.eu", "msn.com", "ymail.com", "yahoo.co.uk", "hotmail.co.uk", "outlook.at", "live.at", "web.at", "kabelmail.de", "magenta.de", "versanet.de", "netcologne.de",
    "pm.me", "tutanota.com", "tutanota.de", "tuta.io", "zoho.com", "yandex.com", "yandex.ru", "mail.ru", "qq.com", "163.com",
];

/// Marketplaces and payment or mail platforms: many sellers send from their
/// domains (`amazon.de`, `marketplace.amazon.de`, `ebay.de`, `paypal.de` …), so
/// only the exact address counts, never the domain (any label of the domain).
const PLATFORMS: &[&str] = &["amazon", "amazonses", "ebay", "aliexpress", "alibaba", "paypal", "etsy", "temu", "otto", "kaufland", "shopify", "sendgrid", "mailchimp", "mcsv", "mailjet", "klarna"];

fn platform(domain: &str) -> bool {
    domain.split('.').any(|l| PLATFORMS.contains(&l))
}

/// Free mail or platform domain: only exact addresses count.
fn exact_only(domain: &str) -> bool {
    FREEMAIL.contains(&domain) || platform(domain)
}

/// The address part of a `From` header (`Name <a@b.de>` → `a@b.de`), lower case.
pub fn email_of(from: &str) -> Option<String> {
    let s = match (from.rfind('<'), from.rfind('>')) {
        (Some(a), Some(b)) if b > a => &from[a + 1..b],
        _ => from,
    };
    let s = s.trim().trim_matches(['"', '\'']).to_lowercase();
    (s.contains('@') && !s.contains(char::is_whitespace)).then_some(s)
}

fn domain_of_email(e: &str) -> Option<String> {
    e.rsplit_once('@').map(|(_, d)| d.trim().trim_end_matches('.').to_lowercase()).filter(|d| d.contains('.'))
}

/// The host of a web address (`https://www.sichtboxen.com/shop` → `sichtboxen.com`).
pub fn host_of(url: &str) -> Option<String> {
    let s = url.trim().to_lowercase();
    let s = s.split_once("://").map(|(_, r)| r).unwrap_or(&s);
    let host = s.split(['/', '?', '#', ':']).next().unwrap_or("").trim_start_matches("www.").trim_end_matches('.');
    (host.contains('.') && !host.contains(char::is_whitespace)).then(|| host.to_string())
}

fn same_or_sub(domain: &str, of: &str) -> bool {
    domain == of || domain.ends_with(&format!(".{of}"))
}

/// One address as far as mail recognition is concerned.
#[derive(Debug, Clone, Default)]
pub struct AdrKeys {
    pub adr_id: i64,
    pub name: String,
    pub lieferant: bool,
    pub emails: Vec<String>,
    pub web: Option<String>,
}

/// The supplier a mail came from.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sender {
    pub adr_id: i64,
    pub name: String,
    /// absender | domain | webseite | antwort
    pub erkannt: String,
}

/// The address of sender `email`: Ok(None) unknown, Err(note) ambiguous.
pub fn match_sender(email: &str, list: &[AdrKeys], with_open_lines: &HashSet<i64>) -> std::result::Result<Option<Sender>, String> {
    let Some(dom) = domain_of_email(email) else { return Ok(None) };
    let free = exact_only(&dom);
    let mut exact: Vec<&AdrKeys> = list.iter().filter(|a| a.emails.iter().any(|e| e == email)).collect();
    let mut how = "absender";
    if exact.is_empty() && !free {
        // by domain only a supplier: marked as one, or with open order lines
        let supplier = |a: &&AdrKeys| a.lieferant || with_open_lines.contains(&a.adr_id);
        exact = list.iter().filter(supplier).filter(|a| a.emails.iter().filter_map(|e| domain_of_email(e)).any(|d| !exact_only(&d) && same_or_sub(&dom, &d))).collect();
        how = "domain";
        if exact.is_empty() {
            exact = list.iter().filter(supplier).filter(|a| a.web.as_deref().is_some_and(|w| !exact_only(w) && same_or_sub(&dom, w))).collect();
            how = "webseite";
        }
    }
    fn narrow<'a>(v: Vec<&'a AdrKeys>, f: &dyn Fn(&AdrKeys) -> bool) -> Vec<&'a AdrKeys> {
        let n: Vec<&AdrKeys> = v.iter().copied().filter(|a| f(a)).collect();
        if n.is_empty() { v } else { n }
    }
    let mut ids: Vec<i64> = exact.iter().map(|a| a.adr_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let exact: Vec<&AdrKeys> = ids.iter().filter_map(|i| exact.iter().copied().find(|a| a.adr_id == *i)).collect();
    let exact = narrow(exact, &|a| a.lieferant);
    let exact = narrow(exact, &|a| with_open_lines.contains(&a.adr_id));
    match exact.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(Sender { adr_id: one.adr_id, name: one.name.clone(), erkannt: how.into() })),
        more => Err(format!("Absender {email} passt zu {} Adressen ({}): nicht zugeordnet", more.len(), more.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// The addresses with their e-mail addresses and web site.
pub async fn address_keys(db: &Db) -> Result<Vec<AdrKeys>> {
    let schema = db.schema().await.clone();
    if !schema.has_table("adr") {
        return Ok(Vec::new());
    }
    let col = |c: &str| if schema.has_col("adr", c) { c.to_string() } else { "NULL".to_string() };
    let deleted = if schema.has_col("adr", "Geloescht") { "WHERE (Geloescht = 0 OR Geloescht IS NULL)" } else { "" };
    let rows = db
        .query(
            &format!("SELECT ID, Bezeichnung, {} AS email, {} AS email2, {} AS internet, {} AS lieferant FROM adr {deleted}", col("EMail"), col("EMail2"), col("Internet"), col("Lieferant")),
            &[],
        )
        .await?;
    let mut extra: HashMap<i64, Vec<String>> = HashMap::new();
    if super::address_emails::available(&schema) {
        for r in db.query(&format!("SELECT Adr_ID, Email FROM {}", super::address_emails::TABLE), &[]).await? {
            if let (Some(a), Some(e)) = (r.int("adr_id"), r.text("email")) {
                extra.entry(a).or_default().push(e.trim().to_lowercase());
            }
        }
    }
    Ok(rows
        .iter()
        .filter_map(|r| {
            let id = r.int("id")?;
            let mut emails: Vec<String> = [r.text("email"), r.text("email2")].into_iter().flatten().filter_map(|e| email_of(&e)).collect();
            emails.extend(extra.remove(&id).unwrap_or_default());
            Some(AdrKeys { adr_id: id, name: r.text("bezeichnung").unwrap_or_default(), lieferant: r.int("lieferant").unwrap_or(0) != 0, emails, web: r.text("internet").and_then(|w| host_of(&w)) })
        })
        .collect())
}

/// Suppliers with open order lines (for [`match_sender`]).
pub async fn suppliers_with_open_lines(db: &Db) -> Result<HashSet<i64>> {
    if !db.schema().await.has_table("bestellen") {
        return Ok(HashSet::new());
    }
    let rows = db
        .query(
            &format!(
                "SELECT DISTINCT CASE WHEN UseLief12 = 2 THEN Lief2_Adr_ID ELSE Lief1_Adr_ID END AS adr FROM bestellen \
                 WHERE Status IN {OPEN_SET} AND (Archiv = 0 OR Archiv IS NULL)"
            ),
            &[],
        )
        .await?;
    Ok(rows.iter().filter_map(|r| r.int("adr")).collect())
}

/// Our purchase order a mail answers: (ID, number, supplier) by In-Reply-To/References.
pub async fn replied_po(db: &Db, refs: &[String]) -> Result<Option<(i64, String, i64)>> {
    use super::purchase_order as po;
    if refs.is_empty() || !po::available(&*db.schema().await) {
        return Ok(None);
    }
    for r in refs.iter().take(20) {
        let id = super::projectmail::norm_id(r);
        if id.is_empty() {
            continue;
        }
        let row = db
            .query_one(
                &format!("SELECT b.ID AS id, b.Nummer AS nummer, b.Adr_ID AS adr_id FROM {} v JOIN {} b ON b.ID = v.Bestellung_ID WHERE v.Message_ID IN (?, ?) AND v.Ok <> 0", po::LOG, po::TABLE),
                &[Value::Text(id.clone()), Value::Text(format!("<{id}>"))],
            )
            .await?;
        if let Some(r) = row {
            return Ok(Some((r.int("id").unwrap_or_default(), r.text("nummer").unwrap_or_default().trim().to_string(), r.int("adr_id").unwrap_or_default())));
        }
    }
    Ok(None)
}

/// Our purchase order with number `nr` (named in the AB) of supplier `adr`.
async fn po_by_number(db: &Db, nr: &str, adr: i64) -> Result<Option<i64>> {
    use super::purchase_order as po;
    if !po::available(&*db.schema().await) {
        return Ok(None);
    }
    Ok(db.scalar(&format!("SELECT ID FROM {} WHERE Nummer = ? AND Adr_ID = ?", po::TABLE), &[Value::Text(nr.trim().into()), Value::Int(adr)]).await?.as_i64())
}

/// The order lines of purchase order `id`.
async fn po_lines(db: &Db, id: i64) -> Result<HashSet<i64>> {
    use super::purchase_order as po;
    Ok(db.query(&format!("SELECT Bestellen_ID FROM {} WHERE Bestellung_ID = ?", po::POS), &[Value::Int(id)]).await?.iter().filter_map(|r| r.int("bestellen_id")).collect())
}

// ---------------------------------------------------------------------------
// Order lines
// ---------------------------------------------------------------------------

/// Status „später“ of an order line.
const BEST_SPAETER: i64 = 4;

/// Status codes of open order lines: offen, bestellt, später, Teillieferung.
const OPEN_SET: &str = "(0,1,4,5)";

/// An order line as the AB view shows it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OrderLine {
    pub id: i64,
    pub bezeichnung: String,
    /// the supplier's order number of the article (`Lief1/2_BestellNr`)
    pub bestellnr: Option<String>,
    pub auftrag: Option<String>,
    /// ordered packs (VPE)
    pub menge: f64,
    /// pieces per pack
    pub vpe: f64,
    pub stueck: f64,
    /// price per pack, net, before discount
    pub epreis: Option<f64>,
    pub rabatt: Option<f64>,
    pub status: i64,
    pub eingelagert: f64,
    pub projekt_id: Option<i64>,
    /// text for the description match (variant, part, manufacturer number)
    #[serde(skip)]
    pub match_text: String,
    #[serde(skip)]
    pub slot: &'static str,
}

/// The line `r` as ordered from supplier `adr` (None: another supplier's line).
pub fn order_line_of(r: &Row, adr: i64) -> Option<OrderLine> {
    let slot = if r.int("uselief12") == Some(2) { "lief2_" } else { "lief1_" };
    if r.int(&format!("{slot}adr_id")) != Some(adr) {
        return None;
    }
    let vpe = r.float(&format!("{slot}mengevpe")).or(r.float("lief_mengevpe")).filter(|v| *v > 0.0).unwrap_or(1.0);
    let menge = r.float("menge").unwrap_or(0.0);
    let bez = r.text("bezeichnung").unwrap_or_default();
    let match_text = [Some(bez.clone()), r.text("bauteil"), r.text("variante"), r.text("v_artikelnr")].into_iter().flatten().collect::<Vec<_>>().join(" ");
    Some(OrderLine {
        id: r.int("id")?,
        bezeichnung: bez,
        bestellnr: r.text(&format!("{slot}bestellnr")).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        auftrag: r.text("auftrag").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        menge,
        vpe,
        stueck: menge * vpe,
        epreis: r.float(&format!("{slot}epreis")),
        rabatt: r.float(&format!("{slot}rabatt")).filter(|x| *x > 0.0),
        status: r.int("status").unwrap_or(BEST_OFFEN),
        eingelagert: r.float("lager_mengevpesum").unwrap_or(0.0),
        projekt_id: r.int("projekt_id"),
        match_text,
        slot,
    })
}

fn line_select(schema: &crate::db::Schema) -> String {
    let deleted = if schema.has_col("bestellen", "Geloescht") { " AND (o.Geloescht = 0 OR o.Geloescht IS NULL)" } else { "" };
    format!(
        "SELECT o.*, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, v.ArtikelNr AS v_artikelnr FROM bestellen o \
         LEFT JOIN bauteil b ON b.ID = o.Bauteil_ID LEFT JOIN bauteilvariante v ON v.ID = o.BauteilVariante_ID \
         WHERE o.Status IN {OPEN_SET} AND (o.Archiv = 0 OR o.Archiv IS NULL){deleted}"
    )
}

/// The open order lines ordered from supplier `adr`.
pub async fn open_lines(db: &Db, adr: i64) -> Result<Vec<OrderLine>> {
    let schema = db.schema().await.clone();
    if !schema.has_table("bestellen") {
        return Ok(Vec::new());
    }
    let sql = format!("{} AND (o.Lief1_Adr_ID = ? OR o.Lief2_Adr_ID = ?) ORDER BY o.ID", line_select(&schema));
    Ok(db.query(&sql, &[Value::Int(adr), Value::Int(adr)]).await?.iter().filter_map(|r| order_line_of(r, adr)).collect())
}

/// The order numbers of supplier `adr`'s open lines (for the reader).
pub async fn known_numbers(db: &Db, adr: i64) -> Result<Vec<String>> {
    let mut v: Vec<String> = open_lines(db, adr).await?.into_iter().filter_map(|l| l.bestellnr).collect();
    v.sort();
    v.dedup();
    Ok(v)
}

// ---------------------------------------------------------------------------
// Matching and changes (pure)
// ---------------------------------------------------------------------------

/// A position of an AB as stored.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Pos {
    pub nr: i64,
    pub artikel_nr: Option<String>,
    pub bezeichnung: Option<String>,
    pub menge: Option<Decimal>,
    pub einzelpreis: Option<Decimal>,
    pub gesamtpreis: Option<Decimal>,
    pub unklar: bool,
    pub roh: Option<String>,
    /// as stored (set by hand or when applied); the shown assignment is `Assigned`
    #[serde(rename = "gespeichert_bestellen_id")]
    pub bestellen_id: Option<i64>,
    #[serde(rename = "gespeichert_zuordnung")]
    pub zuordnung: Option<String>,
}

/// How a position was assigned.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Assigned {
    pub bestellen_id: Option<i64>,
    /// artikelnr | bezeichnung | manuell
    pub zuordnung: Option<String>,
    pub aehnlichkeit: Option<f64>,
    pub hinweis: Option<String>,
}

fn norm_nr(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_uppercase()
}

fn bigrams(s: &str) -> Vec<(char, char)> {
    let n: Vec<char> = s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    n.windows(2).map(|w| (w[0], w[1])).collect()
}

/// Similarity of two descriptions: Dice coefficient of the character bigrams (0…1).
pub fn similarity(a: &str, b: &str) -> f64 {
    let (x, mut y) = (bigrams(a), bigrams(b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let total = x.len() + y.len();
    let mut common = 0;
    for g in &x {
        if let Some(i) = y.iter().position(|h| h == g) {
            y.swap_remove(i);
            common += 1;
        }
    }
    2.0 * common as f64 / total as f64
}

/// Least similarity of a description match, and its lead over the next.
const MIN_SIMILARITY: f64 = 0.55;
const MIN_LEAD: f64 = 0.1;

/// Assigns the positions to `lines`; `preferred`: lines of our purchase order.
pub fn assign(pos: &[Pos], lines: &[OrderLine], preferred: &HashSet<i64>) -> Vec<Assigned> {
    let mut out = vec![Assigned::default(); pos.len()];
    let mut used: HashSet<i64> = HashSet::new();
    // by hand first
    for (i, p) in pos.iter().enumerate() {
        if let (Some(id), Some(BY_HAND)) = (p.bestellen_id, p.zuordnung.as_deref()) {
            out[i] = Assigned { bestellen_id: Some(id), zuordnung: Some(BY_HAND.into()), ..Default::default() };
            used.insert(id);
        }
    }
    // by order number
    for (i, p) in pos.iter().enumerate() {
        if out[i].bestellen_id.is_some() {
            continue;
        }
        let Some(nr) = p.artikel_nr.as_deref().map(norm_nr).filter(|n| !n.is_empty()) else { continue };
        let mut c: Vec<&OrderLine> = lines.iter().filter(|l| !used.contains(&l.id) && l.bestellnr.as_deref().map(norm_nr).as_deref() == Some(nr.as_str())).collect();
        if c.len() > 1 && c.iter().any(|l| preferred.contains(&l.id)) {
            c.retain(|l| preferred.contains(&l.id));
        }
        if c.len() > 1 {
            if let Some(q) = p.menge.and_then(|q| q.to_f64()) {
                let same: Vec<&OrderLine> = c.iter().copied().filter(|l| (l.menge - q).abs() < 1e-9).collect();
                if !same.is_empty() {
                    c = same;
                }
            }
        }
        match c.as_slice() {
            [] => {}
            [one] => {
                out[i] = Assigned { bestellen_id: Some(one.id), zuordnung: Some("artikelnr".into()), ..Default::default() };
                used.insert(one.id);
            }
            more => out[i].hinweis = Some(format!("{} offene Positionen mit Bestellnr. {}: bitte von Hand zuordnen", more.len(), p.artikel_nr.as_deref().unwrap_or(""))),
        }
    }
    // by description
    for (i, p) in pos.iter().enumerate() {
        if out[i].bestellen_id.is_some() || out[i].hinweis.is_some() {
            continue;
        }
        let Some(text) = p.bezeichnung.as_deref().or(p.roh.as_deref()).filter(|t| !t.trim().is_empty()) else { continue };
        let mut scored: Vec<(f64, &OrderLine)> = lines.iter().filter(|l| !used.contains(&l.id)).map(|l| (similarity(text, &l.match_text), l)).collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let Some(&(best, l)) = scored.first() else { continue };
        let second = scored.get(1).map(|s| s.0).unwrap_or(0.0);
        if best >= MIN_SIMILARITY && best - second >= MIN_LEAD {
            out[i] = Assigned { bestellen_id: Some(l.id), zuordnung: Some("bezeichnung".into()), aehnlichkeit: Some((best * 100.0).round() / 100.0), hinweis: None };
            used.insert(l.id);
        } else if best >= MIN_SIMILARITY {
            out[i].hinweis = Some("Bezeichnung passt zu mehreren offenen Positionen: bitte von Hand zuordnen".into());
        }
    }
    out
}

/// A change an AB suggests for one order line.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Change {
    /// `art:bestellen_id` – what `apply` takes
    pub key: String,
    /// auftrag | status | menge | preis
    pub art: String,
    pub bestellen_id: i64,
    pub pos_nr: i64,
    pub alt: J,
    pub neu: J,
    /// German description
    pub text: String,
    /// ticked at first (false: an ambiguous proposal the user must choose)
    pub vorgewaehlt: bool,
}

/// What the changes depend on besides position and line.
#[derive(Debug, Clone, Default)]
pub struct Basis {
    pub auftrag: Option<String>,
    pub netto: bool,
    /// standard VAT rate in percent at the AB's date (None: unknown)
    pub ust_satz: Option<Decimal>,
}

/// A number the German way (`1.234,5`), at most `dp` decimals.
pub fn de(x: f64, dp: u32) -> String {
    let d = Decimal::from_f64_retain(x).unwrap_or_default().round_dp(dp).normalize();
    let s = d.to_string();
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let neg = int.starts_with('-');
    let digits: Vec<char> = int.trim_start_matches('-').chars().collect();
    let mut g = String::new();
    for (i, c) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            g.push('.');
        }
        g.push(*c);
    }
    format!("{}{g}{}", if neg { "-" } else { "" }, if frac.is_empty() { String::new() } else { format!(",{frac}") })
}

fn f(d: Decimal) -> f64 {
    d.to_f64().unwrap_or(0.0)
}

/// The changes position `p` suggests for line `l`, and notes on differences.
pub fn changes_for(b: &Basis, p: &Pos, l: &OrderLine) -> (Vec<Change>, Vec<String>) {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    let mk = |art: &str, alt: J, neu: J, text: String| Change { key: format!("{art}:{}", l.id), art: art.into(), bestellen_id: l.id, pos_nr: p.nr, alt, neu, text, vorgewaehlt: true };
    if let Some(a) = b.auftrag.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
        if l.auftrag.as_deref() != Some(a) {
            out.push(mk("auftrag", json!(l.auftrag), json!(a), format!("Auftrag: {} → {a}", l.auftrag.as_deref().unwrap_or("–"))));
        }
    }
    if l.status == BEST_OFFEN || l.status == BEST_SPAETER {
        out.push(mk("status", json!(l.status), json!(BEST_BESTELLT), format!("Status: {} → bestellt (Datum heute)", if l.status == BEST_OFFEN { "offen" } else { "später" })));
    }
    // quantity: the AB counts packs, or pieces when it equals the ordered pieces
    let mut pieces = false;
    // packs or pieces cannot be told apart: nothing about quantity and price is ticked
    let mut ambiguous = false;
    if let Some(q) = p.menge.map(f) {
        let pcs = |packs: f64| if l.vpe > 1.0 { format!(" ({} St.)", de(packs * l.vpe, 4)) } else { String::new() };
        if (q - l.menge).abs() < 1e-9 {
        } else if l.vpe > 1.0 && (q - l.stueck).abs() < 1e-9 {
            pieces = true;
            notes.push(format!("Die AB zählt Stück: {} St. = {} VPE wie bestellt", de(q, 4), de(l.menge, 4)));
        } else if q + 1e-9 < l.eingelagert {
            notes.push(format!("Menge laut AB {} ist kleiner als schon eingelagert ({} VPE): nicht übernehmbar", de(q, 4), de(l.eingelagert, 4)));
        } else {
            let as_packs = q / l.vpe;
            ambiguous = l.vpe > 1.0 && as_packs >= 1.0 && as_packs.fract().abs() < 1e-9 && (as_packs - l.menge).abs() > 1e-9;
            let mut c = mk("menge", json!(l.menge), json!(q), format!("Menge: {}{} → {} VPE{}", de(l.menge, 4), pcs(l.menge), de(q, 4), pcs(q)));
            c.vorgewaehlt = !ambiguous;
            out.push(c);
            if ambiguous {
                notes.push(format!("Unklar, ob die AB VPE oder Stück zählt ({} VPE zu je {} St.): bitte eine Menge wählen; der Preis ist dann ebenfalls nicht vorgewählt", de(l.menge, 4), de(l.vpe, 4)));
                if as_packs + 1e-9 >= l.eingelagert {
                    let mut c = mk("menge_stueck", json!(l.menge), json!(as_packs), format!("Menge, falls die AB Stück zählt: {}{} → {} VPE{}", de(l.menge, 4), pcs(l.menge), de(as_packs, 4), pcs(as_packs)));
                    c.vorgewaehlt = false;
                    out.push(c);
                }
            }
        }
    }
    // unit price per pack, net, compared after discount
    if let Some(u) = p.einzelpreis {
        let per_pack = if pieces { u * Decimal::from_f64_retain(l.vpe).unwrap_or(Decimal::ONE) } else { u };
        let net = match (b.netto, b.ust_satz) {
            (true, _) => Some(per_pack),
            (false, Some(r)) => Some(per_pack * Decimal::ONE_HUNDRED / (Decimal::ONE_HUNDRED + r)),
            (false, None) => {
                notes.push("Kein Umsatzsteuersatz hinterlegt: Bruttopreis der AB nicht mit dem Nettopreis verglichen".into());
                None
            }
        };
        if let Some(net) = net.map(f) {
            let rab = l.rabatt.unwrap_or(0.0);
            let new_ep = if rab > 0.0 && rab < 100.0 { net / (1.0 - rab / 100.0) } else { net };
            let new_ep = (new_ep * 10_000.0).round() / 10_000.0;
            let how = if b.netto { "netto" } else { "brutto" };
            match l.epreis {
                None => {
                    let mut c = mk("preis", J::Null, json!(new_ep), format!("Preis je VPE netto: – → {} € (AB {} € {how})", de(new_ep, 4), de(f(u), 4)));
                    c.vorgewaehlt = !ambiguous;
                    out.push(c);
                }
                Some(ep) => {
                    let eff = ep * (1.0 - rab / 100.0);
                    if (net - eff).abs() > (eff.abs() * 0.005).max(0.01) {
                        let r = if rab > 0.0 { format!(", Rabatt {} % bleibt", de(rab, 2)) } else { String::new() };
                        let mut c = mk("preis", json!(ep), json!(new_ep), format!("Preis je VPE netto: {} → {} € (AB {} € {how}{r})", de(ep, 4), de(new_ep, 4), de(f(u), 4)));
                        c.vorgewaehlt = !ambiguous;
                        out.push(c);
                    }
                }
            }
        }
    }
    (out, notes)
}

// ---------------------------------------------------------------------------
// Stored confirmations
// ---------------------------------------------------------------------------

/// An attachment as listed.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AttachmentInfo {
    pub nr: i64,
    pub name: String,
    pub typ: Option<String>,
    pub groesse: Option<i64>,
}

/// The head of an AB.
#[derive(Debug, Clone, Serialize)]
pub struct Head {
    pub id: i64,
    pub status: String,
    pub adr_id: Option<i64>,
    pub lieferant: Option<String>,
    pub erkannt: Option<String>,
    pub betreff: Option<String>,
    pub von: Option<String>,
    pub mail_datum: Option<String>,
    pub message_id: Option<String>,
    pub konto: Option<String>,
    pub ordner: Option<String>,
    pub bestellung_id: Option<i64>,
    pub bestellung_nr: Option<String>,
    pub bezug: Option<String>,
    pub auftrag: Option<String>,
    pub auftrag_datum: Option<NaiveDate>,
    pub kunden_nr: Option<String>,
    pub zahlungsart: Option<String>,
    pub versand: Option<Decimal>,
    pub summe: Option<Decimal>,
    pub waehrung: Option<String>,
    pub netto: bool,
    pub quelle: Option<String>,
    pub hinweise: Vec<String>,
    pub erfasst: Option<String>,
    pub erledigt_am: Option<String>,
    pub erledigt_von: Option<String>,
    pub ergebnis: Option<String>,
    pub gelesen: bool,
    pub anhaenge: Vec<AttachmentInfo>,
}

/// A position as shown, with its order line and differences.
#[derive(Debug, Clone, Serialize)]
pub struct PosView {
    #[serde(flatten)]
    pub pos: Pos,
    #[serde(flatten)]
    pub assigned: Assigned,
    pub bestellung: Option<OrderLine>,
    pub abweichungen: Vec<String>,
}

/// An AB with its positions, the proposed changes and the lines not confirmed.
#[derive(Debug, Clone, Serialize)]
pub struct View {
    #[serde(flatten)]
    pub head: Head,
    pub positionen: Vec<PosView>,
    pub aenderungen: Vec<Change>,
    /// ordered lines of the supplier (status bestellt, of this order) without a position in the AB
    pub nicht_bestaetigt: Vec<OrderLine>,
    /// positions without an order line (confirmed, but not ordered here)
    pub nicht_bestellt: usize,
    pub ust_satz: Option<Decimal>,
    /// the open order lines of the supplier (choice for a manual assignment; status neu only)
    pub offene: Vec<OrderLine>,
}

fn opt_t(r: &Row, k: &str) -> Option<String> {
    r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn date_col(r: &Row, k: &str) -> Option<NaiveDate> {
    super::invoice::date(r, k)
}

fn head_select(b: Backend) -> String {
    format!(
        "SELECT a.ID, a.Status, a.Adr_ID, a.Erkannt, a.Betreff, a.Von, a.Mail_Datum, a.Message_ID, a.Konto, a.Ordner, a.Bestellung_ID, a.Bezug, a.Auftrag, a.Auftrag_Datum, \
         a.Kunden_Nr, a.Zahlungsart, {}, {}, a.Waehrung, a.Netto, a.Quelle, a.Hinweise, a.Erfasst, a.Erledigt_Am, a.Erledigt_Von, a.Ergebnis, a.Gelesen, \
         l.Bezeichnung AS lieferant FROM {TABLE} a LEFT JOIN adr l ON l.ID = a.Adr_ID",
        dcol(b, "a.Versand"),
        dcol(b, "a.Summe")
    )
}

fn head_of(r: &Row) -> Result<Head> {
    Ok(Head {
        id: r.int("id").unwrap_or_default(),
        status: opt_t(r, "status").unwrap_or_else(|| NEW.into()),
        adr_id: r.int("adr_id"),
        lieferant: opt_t(r, "lieferant"),
        erkannt: opt_t(r, "erkannt"),
        betreff: opt_t(r, "betreff"),
        von: opt_t(r, "von"),
        mail_datum: opt_t(r, "mail_datum"),
        message_id: opt_t(r, "message_id"),
        konto: opt_t(r, "konto"),
        ordner: opt_t(r, "ordner"),
        bestellung_id: r.int("bestellung_id"),
        bestellung_nr: None,
        bezug: opt_t(r, "bezug"),
        auftrag: opt_t(r, "auftrag"),
        auftrag_datum: date_col(r, "auftrag_datum"),
        kunden_nr: opt_t(r, "kunden_nr"),
        zahlungsart: opt_t(r, "zahlungsart"),
        versand: decimal::get(r, "versand")?,
        summe: decimal::get(r, "summe")?,
        waehrung: opt_t(r, "waehrung"),
        netto: r.int("netto").unwrap_or(0) != 0,
        quelle: opt_t(r, "quelle"),
        hinweise: opt_t(r, "hinweise").map(|h| h.lines().map(str::to_string).filter(|l| !l.trim().is_empty()).collect()).unwrap_or_default(),
        erfasst: opt_t(r, "erfasst"),
        erledigt_am: opt_t(r, "erledigt_am"),
        erledigt_von: opt_t(r, "erledigt_von"),
        ergebnis: opt_t(r, "ergebnis"),
        gelesen: r.int("gelesen").unwrap_or(0) != 0,
        anhaenge: Vec::new(),
    })
}

async fn positions(db: &Db, id: i64) -> Result<Vec<Pos>> {
    Ok(positions_of(db, &[id]).await?.remove(&id).unwrap_or_default())
}

/// The positions of the ABs `ids` (one query).
async fn positions_of(db: &Db, ids: &[i64]) -> Result<HashMap<i64, Vec<Pos>>> {
    let mut out: HashMap<i64, Vec<Pos>> = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let b = db.backend;
    let marks = vec!["?"; ids.len()].join(", ");
    let rows = db
        .query(
            &format!(
                "SELECT AB_ID, Nr, ArtikelNr, Bezeichnung, {}, {}, {}, Unklar, Roh, Bestellen_ID, Zuordnung FROM {POS} WHERE AB_ID IN ({marks}) ORDER BY AB_ID, Nr",
                dcol(b, "Menge"),
                dcol(b, "Einzelpreis"),
                dcol(b, "Gesamtpreis")
            ),
            &ids.iter().map(|i| Value::Int(*i)).collect::<Vec<_>>(),
        )
        .await?;
    for r in &rows {
        out.entry(r.int("ab_id").unwrap_or_default()).or_default().push(pos_of(r)?);
    }
    Ok(out)
}

fn pos_of(r: &Row) -> Result<Pos> {
            Ok(Pos {
                nr: r.int("nr").unwrap_or_default(),
                artikel_nr: opt_t(r, "artikelnr"),
                bezeichnung: opt_t(r, "bezeichnung"),
                menge: decimal::get(r, "menge")?,
                einzelpreis: decimal::get(r, "einzelpreis")?,
                gesamtpreis: decimal::get(r, "gesamtpreis")?,
                unklar: r.int("unklar").unwrap_or(0) != 0,
                roh: opt_t(r, "roh"),
                bestellen_id: r.int("bestellen_id"),
                zuordnung: opt_t(r, "zuordnung"),
            })
}

async fn head(db: &Db, id: i64) -> Result<Head> {
    let r = db.query_one(&format!("{} WHERE a.ID = ?", head_select(db.backend)), &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Auftragsbestätigung #{id} nicht gefunden")))?;
    let mut h = head_of(&r)?;
    h.anhaenge = db
        .query(&format!("SELECT Nr, Name, Typ, Groesse FROM {ATTACHMENTS} WHERE AB_ID = ? ORDER BY Nr"), &[Value::Int(id)])
        .await?
        .iter()
        .map(|r| AttachmentInfo { nr: r.int("nr").unwrap_or_default(), name: opt_t(r, "name").unwrap_or_else(|| "anhang.pdf".into()), typ: opt_t(r, "typ"), groesse: r.int("groesse") })
        .collect();
    if let Some(po) = h.bestellung_id {
        if super::purchase_order::available(&*db.schema().await) {
            h.bestellung_nr = db.scalar(&format!("SELECT Nummer FROM {} WHERE ID = ?", super::purchase_order::TABLE), &[Value::Int(po)]).await?.to_text().map(|s| s.trim().to_string());
        }
    }
    Ok(h)
}

/// The standard VAT rate on `on` (None without the sales tables or a rate).
async fn vat_on(db: &Db, on: NaiveDate) -> Result<Option<Decimal>> {
    if !db.schema().await.has_table("elager_ust_satz") {
        return Ok(None);
    }
    let mut tx = db.begin_read().await?;
    Ok(super::sales::vat_rate(&mut tx, "S", super::sales::LEVEL_NORMAL, on).await?.map(|v| v.rate))
}

/// Builds the view of AB `h` with its positions.
async fn view_of(db: &Db, h: Head, pos: Vec<Pos>) -> Result<View> {
    let open = match h.adr_id {
        Some(a) => open_lines(db, a).await?,
        None => Vec::new(),
    };
    view_with(db, h, pos, open).await
}

/// [`view_of`] with the open lines of the supplier already read.
async fn view_with(db: &Db, h: Head, pos: Vec<Pos>, open: Vec<OrderLine>) -> Result<View> {
    let preferred = match h.bestellung_id {
        Some(po) if super::purchase_order::available(&*db.schema().await) => po_lines(db, po).await?,
        _ => HashSet::new(),
    };
    let new = h.status == NEW;
    // applied/rejected: the assignment as stored; new: computed now
    let assigned: Vec<Assigned> = match new {
        true => assign(&pos, &open, &preferred),
        false => pos.iter().map(|p| Assigned { bestellen_id: p.bestellen_id, zuordnung: p.zuordnung.clone(), ..Default::default() }).collect(),
    };
    let ust = if h.netto { None } else { vat_on(db, h.auftrag_datum.unwrap_or_else(today)).await? };
    let basis = Basis { auftrag: h.auftrag.clone(), netto: h.netto, ust_satz: ust };
    let by_id: HashMap<i64, &OrderLine> = open.iter().map(|l| (l.id, l)).collect();
    let mut views = Vec::new();
    let mut changes = Vec::new();
    for (p, a) in pos.into_iter().zip(assigned) {
        let line = a.bestellen_id.and_then(|id| by_id.get(&id).copied().cloned());
        let mut notes = Vec::new();
        if let (Some(l), true) = (&line, new) {
            let (c, n) = changes_for(&basis, &p, l);
            changes.extend(c);
            notes = n;
        }
        if new && a.bestellen_id.is_some() && line.is_none() {
            notes.push("Die zugeordnete Bestellposition ist nicht mehr offen".into());
        }
        views.push(PosView { pos: p, assigned: a, bestellung: line, abweichungen: notes });
    }
    let matched: HashSet<i64> = views.iter().filter_map(|v| v.assigned.bestellen_id).collect();
    let nicht_bestellt = views.iter().filter(|v| v.assigned.bestellen_id.is_none()).count();
    let nicht_bestaetigt = match new {
        true => open
            .iter()
            .filter(|l| !matched.contains(&l.id))
            .filter(|l| {
                preferred.contains(&l.id)
                    || (l.status == BEST_BESTELLT
                        && match &l.auftrag {
                            None => true,
                            Some(x) => Some(x) == h.auftrag.as_ref() || Some(x) == h.bestellung_nr.as_ref() || Some(x) == h.bezug.as_ref(),
                        })
            })
            .cloned()
            .collect(),
        false => Vec::new(),
    };
    let offene = if new { open } else { Vec::new() };
    Ok(View { head: h, positionen: views, aenderungen: changes, nicht_bestaetigt, nicht_bestellt, ust_satz: ust, offene })
}

/// AB `id` with positions, assignment and proposed changes.
pub async fn get(db: &Db, id: i64) -> Result<View> {
    require(&*db.schema().await)?;
    let h = head(db, id).await?;
    let pos = positions(db, id).await?;
    view_of(db, h, pos).await
}

/// One AB in the list.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    #[serde(flatten)]
    pub head: Head,
    pub positionen: usize,
    /// proposed changes (status neu only)
    pub aenderungen: usize,
}

/// The ABs with status `status` (None: all), newest first.
pub async fn list(db: &Db, status: Option<&str>, limit: Option<i64>) -> Result<Vec<Summary>> {
    let schema = db.schema().await.clone();
    if !available(&schema) {
        return Ok(Vec::new());
    }
    if let Some(s) = status {
        if !crate::db::ddl_orderconf::STATES.contains(&s) {
            return Err(invalid(format!("Unbekannter Status „{s}“ (neu, uebernommen, abgelehnt, ignoriert)")));
        }
    }
    let (wh, p) = match status {
        Some(s) => (" WHERE a.Status = ?", vec![Value::Text(s.into())]),
        None => ("", Vec::new()),
    };
    let lim = limit.unwrap_or(100).clamp(1, 1000);
    let rows = db.query(&format!("{}{wh} ORDER BY a.ID DESC LIMIT {lim}", head_select(db.backend)), &p).await?;
    // a few queries for the whole list: positions at once, open lines once per supplier
    let heads: Vec<Head> = rows.iter().map(head_of).collect::<Result<_>>()?;
    let mut pos = positions_of(db, &heads.iter().map(|h| h.id).collect::<Vec<_>>()).await?;
    let mut open: HashMap<i64, Vec<OrderLine>> = HashMap::new();
    let mut out = Vec::new();
    for h in heads {
        let p = pos.remove(&h.id).unwrap_or_default();
        let n = p.len();
        let changes = match (h.status == NEW, h.adr_id) {
            (true, Some(a)) => {
                if !open.contains_key(&a) {
                    open.insert(a, open_lines(db, a).await?);
                }
                view_with(db, h.clone(), p, open[&a].clone()).await?.aenderungen.len()
            }
            _ => 0,
        };
        out.push(Summary { head: h, positionen: n, aenderungen: changes });
    }
    Ok(out)
}

/// PDF attachment `nr` of AB `id`: (name, content type, bytes).
pub async fn attachment(db: &Db, id: i64, nr: i64) -> Result<(String, String, Vec<u8>)> {
    require(&*db.schema().await)?;
    let r = db
        .query_one(&format!("SELECT Name, Typ, Datei FROM {ATTACHMENTS} WHERE AB_ID = ? AND Nr = ?"), &[Value::Int(id), Value::Int(nr)])
        .await?
        .ok_or_else(|| not_found(format!("Anhang {nr} der Auftragsbestätigung #{id} nicht gefunden")))?;
    let bytes = match r.get("datei") {
        Some(Value::Blob(b)) => b.clone(),
        _ => return Err(not_found(format!("Anhang {nr} der Auftragsbestätigung #{id} hat keine Datei"))),
    };
    Ok((opt_t(&r, "name").unwrap_or_else(|| format!("ab-{id}-{nr}.pdf")), opt_t(&r, "typ").unwrap_or_else(|| "application/pdf".into()), bytes))
}

/// The mail an AB came from (to mark it read).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MailRef {
    pub konto_id: Option<i64>,
    pub ordner: Option<String>,
    pub uid: Option<u32>,
    pub uidvalidity: Option<u32>,
    pub message_id: Option<String>,
}

pub async fn mail_ref(db: &Db, id: i64) -> Result<MailRef> {
    let r = db.query_one(&format!("SELECT Konto_ID, Ordner, UID, UIDValidity, Message_ID FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Auftragsbestätigung #{id} nicht gefunden")))?;
    Ok(MailRef {
        konto_id: r.int("konto_id"),
        ordner: opt_t(&r, "ordner"),
        uid: opt_t(&r, "uid").and_then(|s| s.parse().ok()),
        uidvalidity: opt_t(&r, "uidvalidity").and_then(|s| s.parse().ok()).filter(|v| *v != 0),
        message_id: opt_t(&r, "message_id"),
    })
}

/// Notes that the mail of AB `id` was marked read.
pub async fn set_read(db: &Db, id: i64) -> Result<()> {
    let mut tx = db.begin("ElageR").await?;
    crud::update(&mut tx, TABLE, id, &crate::data! {"gelesen" => 1}).await?;
    tx.commit().await
}

// ---------------------------------------------------------------------------
// Capture
// ---------------------------------------------------------------------------

/// SHA-256 of a Message-ID (normalised): the key of a mail.
pub fn mail_key(message_id: &str) -> String {
    super::incoming::sha256(super::projectmail::norm_id(message_id).to_lowercase().as_bytes())
}

/// The mail was captured before.
pub async fn known(db: &Db, key: &str) -> Result<bool> {
    Ok(db.scalar(&format!("SELECT ID FROM {TABLE} WHERE Mail_Key = ?"), &[Value::Text(key.into())]).await?.as_i64().is_some())
}

/// A mail recognised as AB, ready to store.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Capture {
    pub message_id: String,
    pub konto_id: Option<i64>,
    pub konto: String,
    pub ordner: String,
    pub uid: u32,
    pub uidvalidity: u32,
    pub betreff: Option<String>,
    pub von: Option<String>,
    pub mail_datum: Option<String>,
    pub lieferant: Sender,
    pub bestellung_id: Option<i64>,
    pub parsed: Parsed,
    /// text | html | pdf
    pub quelle: String,
    #[serde(skip)]
    pub text: String,
    /// (name, content type, bytes)
    #[serde(skip)]
    pub anhaenge: Vec<(String, String, Vec<u8>)>,
    pub anhang_namen: Vec<String>,
}

impl Default for Sender {
    fn default() -> Self {
        Sender { adr_id: 0, name: String::new(), erkannt: String::new() }
    }
}

/// `s` trimmed, at most `n` characters, without NUL (PostgreSQL refuses it in text).
fn cut(s: Option<&str>, n: usize) -> Value {
    match s.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Value::Text(s.chars().filter(|c| *c != '\0').take(n).collect()),
        None => Value::Null,
    }
}

/// A long text for a TEXT column: at most [`MAX_TEXT`] bytes (MySQL/MariaDB
/// TEXT holds 65 535 bytes), cut at a character boundary, without NUL.
fn cut_text(s: &str) -> Value {
    let s: String = s.trim().chars().filter(|c| *c != '\0').collect();
    if s.is_empty() {
        return Value::Null;
    }
    let mut end = s.len().min(MAX_TEXT);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    Value::Text(s[..end].to_string())
}

fn dec_val(d: Option<Decimal>, scale: Scale) -> Value {
    decimal::crud_value(d, scale)
}

/// Stores `c` (head, positions, attachments) in one transaction; None when the mail was there already.
pub async fn store(db: &Db, actor: &Actor, c: &Capture) -> Result<Option<i64>> {
    require(&*db.schema().await)?;
    let key = mail_key(&c.message_id);
    if known(db, &key).await? {
        return Ok(None);
    }
    // our purchase order named in the AB (`Ihre Bestellung BE2026-0007`)
    let po = match (c.bestellung_id, c.parsed.bezug.as_deref()) {
        (Some(id), _) => Some(id),
        (None, Some(nr)) => po_by_number(db, nr, c.lieferant.adr_id).await?,
        _ => None,
    };
    let p = &c.parsed;
    let mut hints = p.hinweise.clone();
    if p.auftrag.is_none() {
        hints.push("Keine Auftragsnummer des Lieferanten erkannt".into());
    }
    // MySQL/MariaDB refuse a statement larger than max_allowed_packet: such an
    // attachment is left out (the mail keeps it), with a note
    let packet = match db.backend {
        crate::db::Backend::MySql => db.scalar("SELECT CAST(@@max_allowed_packet AS SIGNED) AS m", &[]).await.ok().and_then(|v| v.as_i64()).map(|m| m.max(0) as usize),
        _ => None,
    };
    let fits = |n: usize| packet.is_none_or(|m| n + (64 << 10) < m);
    let files: Vec<&(String, String, Vec<u8>)> = c.anhaenge.iter().filter(|(_, _, b)| fits(b.len())).collect();
    for (name, _, b) in c.anhaenge.iter().filter(|(_, _, b)| !fits(b.len())) {
        hints.push(format!("Anhang „{name}“ ({} KB) nicht gespeichert: größer als max_allowed_packet der Datenbank; er liegt weiter in der Mail", b.len() >> 10));
    }
    let mut tx = db.begin(&actor.user).await?;
    let mut d: Data = Data::new();
    for (k, v) in [
        ("mail_key", Value::Text(key.clone())),
        ("message_id", cut(Some(&c.message_id), 255)),
        ("konto_id", c.konto_id.map(Value::Int).unwrap_or(Value::NullOf(ColKind::Int))),
        ("konto", cut(Some(&c.konto), 32)),
        ("ordner", cut(Some(&c.ordner), 500)),
        ("uid", Value::Text(c.uid.to_string())),
        // 0: the server gave none – never compared later (no mark read)
        ("uidvalidity", if c.uidvalidity == 0 { Value::Null } else { Value::Text(c.uidvalidity.to_string()) }),
        ("betreff", cut(c.betreff.as_deref(), 255)),
        ("von", cut(c.von.as_deref(), 255)),
        ("mail_datum", cut(c.mail_datum.as_deref(), 64)),
        ("adr_id", Value::Int(c.lieferant.adr_id)),
        ("erkannt", cut(Some(&c.lieferant.erkannt), 20)),
        ("bestellung_id", po.map(Value::Int).unwrap_or(Value::NullOf(ColKind::Int))),
        ("bezug", cut(p.bezug.as_deref(), 50)),
        ("auftrag", cut(p.auftrag.as_deref(), 50)),
        ("auftrag_datum", p.datum.map(Value::Date).unwrap_or(Value::NullOf(ColKind::Date))),
        ("kunden_nr", cut(p.kunden_nr.as_deref(), 50)),
        ("zahlungsart", cut(p.zahlungsart.as_deref(), 50)),
        ("versand", dec_val(p.versand, Scale::Money)),
        ("summe", dec_val(p.summe, Scale::Money)),
        ("waehrung", cut(p.waehrung.as_deref(), 3)),
        ("netto", Value::Int(p.netto as i64)),
        ("quelle", cut(Some(&c.quelle), 10)),
        ("text", cut_text(&c.text)),
        ("hinweise", cut_text(&hints.join("\n"))),
        ("status", Value::Text(NEW.into())),
        ("erfasst", Value::DateTime(crate::db::value::now())),
        ("gelesen", Value::Int(0)),
    ] {
        d.insert(k.into(), v);
    }
    let id = match crud::insert(&mut tx, TABLE, &d).await {
        Ok(id) => id,
        // the same mail in a run at the same time: the unique key refused it
        Err(e) if known(db, &key).await.unwrap_or(false) => {
            tracing::info!("Auftragsbestätigung {} schon erfasst: {e:#}", c.message_id);
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    for (i, l) in p.positionen.iter().enumerate() {
        let d = crate::data! {
            "ab_id" => id,
            "nr" => (i + 1) as i64,
            "artikelnr" => cut(l.artikel_nr.as_deref(), 60),
            "bezeichnung" => cut(l.bezeichnung.as_deref(), 250),
            "menge" => dec_val(l.menge, Scale::Qty),
            "einzelpreis" => dec_val(l.einzelpreis, Scale::Qty),
            "gesamtpreis" => dec_val(l.gesamtpreis, Scale::Money),
            "unklar" => l.unklar as i64,
            "roh" => cut(Some(&l.roh), 500),
        };
        crud::insert(&mut tx, POS, &d).await?;
    }
    for (i, (name, typ, bytes)) in files.into_iter().enumerate() {
        let d = crate::data! {
            "ab_id" => id,
            "nr" => (i + 1) as i64,
            "name" => cut(Some(name), 255),
            "typ" => cut(Some(typ), 100),
            "groesse" => bytes.len() as i64,
            "sha256" => super::incoming::sha256(bytes),
            "datei" => Value::Blob(bytes.clone()),
        };
        crud::insert(&mut tx, ATTACHMENTS, &d).await?;
    }
    tx.commit().await?;
    tracing::info!("Auftragsbestätigung #{id} von {} ({}) erfasst: {} Positionen", c.lieferant.name, c.message_id, p.positionen.len());
    Ok(Some(id))
}

// ---------------------------------------------------------------------------
// Apply, reject, assign
// ---------------------------------------------------------------------------

/// What `apply` did.
#[derive(Debug, Clone, Serialize)]
pub struct Applied {
    pub id: i64,
    pub angewendet: Vec<Change>,
    /// positions whose order line was recorded
    pub zugeordnet: usize,
}

async fn lock_head(tx: &mut Tx, id: i64) -> Result<Row> {
    let r = crud::lock_row(tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Auftragsbestätigung #{id} nicht gefunden")))?;
    Ok(r)
}

fn status_of(r: &Row) -> String {
    r.text("status").map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Applies the changes `keys` (`art:bestellen_id`, as listed in `aenderungen`)
/// of AB `id` in one transaction, records the assignment of its positions
/// and sets it `uebernommen`. An empty list only closes the AB.
pub async fn apply(db: &Db, actor: &Actor, id: i64, keys: &[String]) -> Result<Applied> {
    // a deadlock (MySQL 1213, PostgreSQL 40P01) rolled everything back: once more
    crate::db::retry_deadlock(|| apply_once(db, actor, id, keys)).await
}

async fn apply_once(db: &Db, actor: &Actor, id: i64, keys: &[String]) -> Result<Applied> {
    require(&*db.schema().await)?;
    let v = get(db, id).await?;
    if v.head.status != NEW {
        return Err(conflict(format!("Auftragsbestätigung #{id} ist schon {} – nichts zu übernehmen", v.head.status)));
    }
    let mut wanted: Vec<String> = keys.iter().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect();
    wanted.sort();
    wanted.dedup();
    let unknown: Vec<&String> = wanted.iter().filter(|k| !v.aenderungen.iter().any(|c| &c.key == *k)).collect();
    if !unknown.is_empty() {
        return Err(conflict(format!(
            "Änderung(en) {} sind nicht (mehr) vorgeschlagen – Auftragsbestätigung neu laden",
            unknown.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(", ")
        )));
    }
    // one quantity per line: packs or pieces, not both
    if let Some(k) = wanted.iter().find(|k| k.starts_with("menge_stueck:") && wanted.contains(&k.replacen("menge_stueck:", "menge:", 1))) {
        return Err(invalid(format!("Für Bestellposition #{} nur eine Menge wählen (VPE oder Stück)", &k["menge_stueck:".len()..])));
    }
    let adr = v.head.adr_id.ok_or_else(|| conflict("Die Auftragsbestätigung hat keinen Lieferanten"))?;
    let basis = Basis { auftrag: v.head.auftrag.clone(), netto: v.head.netto, ust_satz: v.ust_satz };
    // per order line: its position
    let mut by_line: BTreeMap<i64, &PosView> = BTreeMap::new();
    for p in &v.positionen {
        if let Some(l) = p.assigned.bestellen_id {
            by_line.insert(l, p);
        }
    }
    let lines_wanted: HashSet<i64> = v.aenderungen.iter().filter(|c| wanted.contains(&c.key)).map(|c| c.bestellen_id).collect();
    let mut tx = db.begin(&actor.user).await?;
    let h = lock_head(&mut tx, id).await?;
    if status_of(&h) != NEW {
        return Err(conflict(format!("Auftragsbestätigung #{id} wurde gerade bearbeitet ({})", status_of(&h))));
    }
    let select = format!("{} AND o.ID = ?", line_select(&tx.schema));
    let mut done: Vec<Change> = Vec::new();
    // lines in ID order (lock order)
    for (line_id, pv) in &by_line {
        if !lines_wanted.contains(line_id) {
            continue;
        }
        crud::lock_row(&mut tx, "bestellen", *line_id).await?.ok_or_else(|| not_found(format!("Bestellposition #{line_id} nicht gefunden")))?;
        let row = tx.query_one(&select, &[Value::Int(*line_id)]).await?;
        let l = row.as_ref().and_then(|r| order_line_of(r, adr)).ok_or_else(|| conflict(format!("Bestellposition #{line_id} ist nicht mehr offen bei diesem Lieferanten – neu laden")))?;
        let (now, _) = changes_for(&basis, &pv.pos, &l);
        let mut d = Data::new();
        let mut menge = l.menge;
        let mut ep = l.epreis;
        for k in wanted.iter().filter(|k| k.ends_with(&format!(":{line_id}"))) {
            let c = now.iter().find(|c| &c.key == k).ok_or_else(|| conflict(format!("Änderung {k} ist nicht mehr nötig oder möglich – Auftragsbestätigung neu laden")))?;
            match c.art.as_str() {
                "auftrag" => {
                    let val = Value::Text(c.neu.as_str().unwrap_or_default().to_string());
                    if let Some((_, max)) = super::misc::too_long(&tx.schema, "bestellen", "auftrag", &val) {
                        return Err(invalid(format!("Auftrag: höchstens {max} Zeichen")));
                    }
                    d.insert("auftrag".into(), val);
                }
                "status" => {
                    d.insert("status".into(), Value::Int(BEST_BESTELLT));
                    d.insert("sdatum".into(), Value::Text(today().format("%Y-%m-%d").to_string()));
                }
                "menge" | "menge_stueck" => {
                    let q = c.neu.as_f64().unwrap_or(0.0);
                    if q <= 0.0 || q + 1e-9 < l.eingelagert {
                        return Err(conflict(format!("Bestellposition #{line_id}: Menge {q} nicht möglich (eingelagert {})", l.eingelagert)));
                    }
                    menge = q;
                    d.insert("menge".into(), Value::Float(q));
                }
                "preis" => {
                    let p = c.neu.as_f64().ok_or_else(|| invalid("Preis fehlt"))?;
                    ep = Some(p);
                    d.insert(format!("{}epreis", l.slot), Value::Float(p));
                }
                _ => {}
            }
            done.push(c.clone());
        }
        // totals follow quantity and price (as orders::change_line does)
        if d.contains_key("menge") || d.keys().any(|k| k.ends_with("epreis")) {
            let r = row.as_ref().expect("row read above");
            for s in ["lief1_", "lief2_"] {
                let e = if s == l.slot { ep } else { r.float(&format!("{s}epreis")) };
                if let Some(e) = e {
                    let rab = r.float(&format!("{s}rabatt")).unwrap_or(0.0);
                    d.insert(format!("{s}gpreis"), Value::Float(e * menge * (1.0 - rab / 100.0)));
                }
            }
        }
        if !d.is_empty() {
            crud::update(&mut tx, "bestellen", *line_id, &d).await?;
        }
    }
    // the assignment of every position, as shown
    let mut n = 0;
    for p in &v.positionen {
        if let Some(l) = p.assigned.bestellen_id {
            tx.execute(
                &format!("UPDATE {POS} SET Bestellen_ID = ?, Zuordnung = ? WHERE AB_ID = ? AND Nr = ?"),
                &[Value::Int(l), cut(p.assigned.zuordnung.as_deref(), 20), Value::Int(id), Value::Int(p.pos.nr)],
            )
            .await?;
            n += 1;
        }
    }
    let result = match done.is_empty() {
        true => "Ohne Änderung an den Bestellpositionen abgeschlossen".to_string(),
        false => done.iter().map(|c| format!("#{}: {}", c.bestellen_id, c.text)).collect::<Vec<_>>().join("\n"),
    };
    let d = crate::data! {
        "status" => APPLIED,
        "erledigt_am" => Value::DateTime(crate::db::value::now()),
        "erledigt_von" => cut(Some(&actor.user), 100),
        "ergebnis" => cut_text(&result),
    };
    crud::update(&mut tx, TABLE, id, &d).await?;
    tx.commit().await?;
    tracing::info!("Auftragsbestätigung #{id} übernommen von {}: {} Änderungen", actor.user, done.len());
    Ok(Applied { id, angewendet: done, zugeordnet: n })
}

/// Sets AB `id` to `abgelehnt` or `ignoriert` (from `neu`) or back to `neu`.
pub async fn set_status(db: &Db, actor: &Actor, id: i64, status: &str, grund: Option<&str>) -> Result<Head> {
    require(&*db.schema().await)?;
    if ![REJECTED, IGNORED, NEW].contains(&status) {
        return Err(invalid(format!("Status „{status}“ nicht möglich (abgelehnt, ignoriert oder neu)")));
    }
    let mut tx = db.begin(&actor.user).await?;
    let h = lock_head(&mut tx, id).await?;
    let cur = status_of(&h);
    let ok = match status {
        NEW => cur == REJECTED || cur == IGNORED,
        _ => cur == NEW,
    };
    if !ok {
        return Err(conflict(format!("Auftragsbestätigung #{id} ist {cur}: „{status}“ geht nicht")));
    }
    let d = match status {
        NEW => crate::data! {"status" => NEW, "erledigt_am" => Value::NullOf(ColKind::DateTime), "erledigt_von" => Value::Null, "ergebnis" => Value::Null},
        _ => crate::data! {
            "status" => status,
            "erledigt_am" => Value::DateTime(crate::db::value::now()),
            "erledigt_von" => cut(Some(&actor.user), 100),
            "ergebnis" => cut(grund, 2000),
        },
    };
    crud::update(&mut tx, TABLE, id, &d).await?;
    tx.commit().await?;
    head(db, id).await
}

/// Assigns position `nr` of AB `id` by hand to order line `bestellen_id`
/// (an open line of its supplier), or back to automatic (None).
pub async fn assign_by_hand(db: &Db, actor: &Actor, id: i64, nr: i64, bestellen_id: Option<i64>) -> Result<View> {
    require(&*db.schema().await)?;
    let h = head(db, id).await?;
    if h.status != NEW {
        return Err(conflict(format!("Auftragsbestätigung #{id} ist {}: Zuordnung nicht mehr änderbar", h.status)));
    }
    if let Some(l) = bestellen_id {
        let adr = h.adr_id.ok_or_else(|| conflict("Die Auftragsbestätigung hat keinen Lieferanten"))?;
        if !open_lines(db, adr).await?.iter().any(|x| x.id == l) {
            return Err(invalid(format!("Bestellposition #{l} ist keine offene Position dieses Lieferanten")));
        }
    }
    let mut tx = db.begin(&actor.user).await?;
    let h2 = lock_head(&mut tx, id).await?;
    if status_of(&h2) != NEW {
        return Err(conflict(format!("Auftragsbestätigung #{id} wurde gerade bearbeitet")));
    }
    if let Some(l) = bestellen_id {
        // one line per AB: another position assigned by hand to it lets go
        tx.execute(&format!("UPDATE {POS} SET Bestellen_ID = NULL, Zuordnung = NULL WHERE AB_ID = ? AND Bestellen_ID = ? AND Nr <> ?"), &[Value::Int(id), Value::Int(l), Value::Int(nr)]).await?;
    }
    let n = tx
        .execute(
            &format!("UPDATE {POS} SET Bestellen_ID = ?, Zuordnung = ? WHERE AB_ID = ? AND Nr = ?"),
            &[bestellen_id.map(Value::Int).unwrap_or(Value::NullOf(ColKind::Int)), if bestellen_id.is_some() { Value::Text(BY_HAND.into()) } else { Value::Null }, Value::Int(id), Value::Int(nr)],
        )
        .await?
        .rows_affected;
    if n == 0 {
        return Err(not_found(format!("Position {nr} der Auftragsbestätigung #{id} nicht gefunden")));
    }
    tx.commit().await?;
    get(db, id).await
}

/// The input of `apply` (REST and MCP).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApplyInput {
    #[serde(default)]
    pub aenderungen: Vec<String>,
    #[serde(default)]
    pub confirm: bool,
}

/// A decimal from a stored text (tests, MCP).
pub fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap_or_default()
}

#[cfg(test)]
#[path = "orderconf_tests.rs"]
pub(crate) mod tests;
