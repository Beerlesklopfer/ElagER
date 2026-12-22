// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The inventory list as evidence for insurance and tax (stock valued at
//! replacement cost): downloads as CSV, XLSX, PDF and JSON with a header of
//! evidence ([`Nachweis`]: Stichtag, company, user, coverage, valuation rule,
//! scope) and an entry in the export log `elager_inventur_export` (v52, see
//! `db::ddl_inventur`) with the SHA-256 of every file sent.
//!
//! The places and values come from [`super::stockvalue::inventory`]; this
//! module only adds the header, the file formats and the log.

use super::stockvalue::{self as sv, Filter, Inventory, PlaceValue, Scope, Totals};
use super::Actor;
use crate::db::ddl_inventur::{TABLE, UMFANG_MAX};
use crate::db::{crud, Db, Row, RowExt, Value};
use anyhow::{anyhow, Result};
use chrono::{NaiveDate, NaiveDateTime};
use serde::Serialize;

/// The built-in PDF template (Typst, rendered like the invoice).
pub const TEMPLATE: &str = include_str!("../../assets/invoice/inventurliste.typ");

/// Legend of the column "Vergleichstyp".
pub const LEGENDE_VERGLEICHSTYP: &str = "Vergleichstyp (VT): Der Preis stammt aus einem Angebot für einen vergleichbaren Typ, \
    nicht für das Bauteil selbst; das Angebot ist nur zur Bewertung erfasst (Bemerkung „Vergleichstyp für Bewertung“).";

/// File format of a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Xlsx,
    Pdf,
    Json,
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Xlsx => "xlsx",
            Format::Pdf => "pdf",
            Format::Json => "json",
        }
    }
    pub fn mime(self) -> &'static str {
        match self {
            Format::Csv => "text/csv; charset=utf-8",
            Format::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Format::Pdf => "application/pdf",
            Format::Json => "application/json",
        }
    }
}

/// The header of evidence of an exported list.
#[derive(Debug, Clone, Serialize)]
pub struct Nachweis {
    /// generation time, local (`YYYY-MM-DD HH:MM:SS`)
    pub stichtag: String,
    /// company name (Einstellungen → Betrieb; None: none stored)
    pub firma: Option<String>,
    /// company address in one line
    pub firma_anschrift: Option<String>,
    /// who requested the list: display name and login, or the login
    pub benutzer: String,
    /// share of the pieces that have a price (0..1)
    pub abdeckung: f64,
    /// the boxes and the selection the list covers
    pub umfang: String,
    pub bewertungsregel: &'static str,
    pub legende_vergleichstyp: &'static str,
}

impl Nachweis {
    /// Stichtag in German order (`TT.MM.JJJJ HH:MM`).
    pub fn stichtag_de(&self) -> String {
        NaiveDateTime::parse_from_str(&self.stichtag, "%Y-%m-%d %H:%M:%S").map(|t| t.format("%d.%m.%Y %H:%M").to_string()).unwrap_or_else(|_| self.stichtag.clone())
    }

    /// The header as (title, text) lines, the same in every format.
    pub fn lines(&self, summe: &Totals) -> Vec<(&'static str, String)> {
        let mut v = vec![("Inventurliste", "Bestandsbewertung zum Stichtag".to_string())];
        if let Some(f) = &self.firma {
            v.push(("Firma", f.clone()));
        }
        if let Some(a) = &self.firma_anschrift {
            v.push(("Anschrift", a.clone()));
        }
        v.push(("Stichtag", self.stichtag_de()));
        v.push(("Erstellt von", self.benutzer.clone()));
        v.push(("Umfang", self.umfang.clone()));
        v.push(("Abdeckung", coverage_text(summe)));
        v.push(("Lagerwert", eur(summe.wert)));
        v.push(("Wert Wiederbeschaffung", eur(summe.wert_wiederbeschaffung)));
        v.push(("Wert Einkauf", eur(summe.wert_einkauf)));
        v.push(("Bewertung", self.bewertungsregel.to_string()));
        v.push(("Vergleichstyp", self.legende_vergleichstyp.to_string()));
        v
    }
}

/// "95,3 % der Stück bepreist (12 von 14 Plätzen)"
pub fn coverage_text(t: &Totals) -> String {
    format!("{} der Stück bepreist ({} von {} Plätzen)", pct(t.abdeckung), t.plaetze_bepreist, t.plaetze)
}

fn pct(v: f64) -> String {
    format!("{:.1} %", v * 100.0).replace('.', ",")
}

/// German amount with thousands separator: `1.234,56 €`.
pub fn eur(v: f64) -> String {
    format!("{} €", de_grouped(v, 2))
}

fn de_grouped(v: f64, decimals: usize) -> String {
    let s = format!("{:.*}", decimals, v.abs());
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let mut g = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            g.push('.');
        }
        g.push(c);
    }
    let sign = if v < 0.0 && s.bytes().any(|b| b.is_ascii_digit() && b != b'0') { "-" } else { "" };
    if frac.is_empty() {
        format!("{sign}{g}")
    } else {
        format!("{sign}{g},{frac}")
    }
}

/// Quantity without trailing zeros, decimal comma.
fn de_qty(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').replace('.', ",")
}

fn de_day(d: &str) -> String {
    NaiveDate::parse_from_str(d.get(..10).unwrap_or(d), "%Y-%m-%d").map(|d| d.format("%d.%m.%Y").to_string()).unwrap_or_else(|_| d.to_string())
}

/// The boxes and the selection in words.
pub async fn scope_text(db: &Db, scope: Scope, filter: Filter, since: Option<&str>) -> Result<String> {
    let boxes = match scope {
        Scope::All => "Alle Kisten".to_string(),
        Scope::Box(0) => "Plätze ohne Kiste".to_string(),
        Scope::Box(id) => {
            let name = db.query_one("SELECT Bezeichnung AS b FROM kiste WHERE ID = ?", &[Value::Int(id)]).await?.and_then(|r| r.text("b"));
            match name {
                Some(n) => format!("Kiste {n} (#{id})"),
                None => format!("Kiste #{id}"),
            }
        }
    };
    Ok(match filter {
        Filter::All => format!("{boxes}, alle Plätze"),
        Filter::MissingPrice => format!("{boxes}, nur Plätze mit Bestand ohne Preis"),
        Filter::NotCounted => match since {
            Some(s) => format!("{boxes}, nur Plätze nicht gezählt seit {}", de_day(s)),
            None => format!("{boxes}, nur nie gezählte Plätze"),
        },
    })
}

/// Who asked: "Anzeigename (login)" when the request acts as a person with a
/// profile (a login session), else the plain user name. A name a client only
/// sends (`X-ElageR-User`) never shows a display name.
async fn user_text(db: &Db, actor: &Actor) -> String {
    let person = actor.person().trim();
    if person.is_empty() || !person.eq_ignore_ascii_case(actor.user.trim()) {
        return actor.user.trim().to_string();
    }
    match super::clerk::of_user(db, person).await {
        Ok(Some(c)) if !c.name.eq_ignore_ascii_case(person) => format!("{} ({person})", c.name),
        _ => person.to_string(),
    }
}

/// The company valid today: name and address line (None, None without
/// company data or before the sales tables).
async fn company(db: &Db) -> Result<(Option<String>, Option<String>, Option<i64>)> {
    if !super::sales_company::available(&*db.schema().await) {
        return Ok((None, None, None));
    }
    let Some(c) = super::sales_company::current(db).await? else { return Ok((None, None, None)) };
    let t = |o: &Option<String>| o.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let plz_ort = [t(&c.plz), t(&c.ort)].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let addr = [t(&c.zusatz), t(&c.strasse), Some(plz_ort).filter(|s| !s.is_empty())].into_iter().flatten().collect::<Vec<_>>().join(", ");
    Ok((t(&c.name), Some(addr).filter(|s| !s.is_empty()), c.logo_id))
}

/// The list with its header, as the JSON download carries it.
#[derive(Debug, Clone, Serialize)]
pub struct Export {
    pub nachweis: Nachweis,
    #[serde(flatten)]
    pub inventur: Inventory,
}

/// The list and its header at `now`.
pub async fn build(db: &Db, actor: &Actor, scope: Scope, filter: Filter, since: Option<&str>, now: NaiveDateTime) -> Result<(Export, Option<i64>)> {
    let inventur = sv::inventory(db, scope, filter, since).await?;
    let (firma, firma_anschrift, logo) = company(db).await?;
    let nachweis = Nachweis {
        stichtag: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        firma,
        firma_anschrift,
        benutzer: user_text(db, actor).await,
        abdeckung: inventur.summe.abdeckung,
        umfang: scope_text(db, scope, filter, since).await?,
        bewertungsregel: sv::BEWERTUNGSREGEL,
        legende_vergleichstyp: LEGENDE_VERGLEICHSTYP,
    };
    Ok((Export { nachweis, inventur }, logo))
}

/// A produced file.
#[derive(Debug, Clone)]
pub struct File {
    pub name: String,
    pub format: Format,
    pub bytes: Vec<u8>,
    pub sha256: String,
    /// row of the export log (None: not logged, read-only database or
    /// extension not installed)
    pub protokoll_id: Option<i64>,
}

/// Produces the list in `format` and logs it with its SHA-256.
pub async fn export(db: &Db, actor: &Actor, scope: Scope, filter: Filter, since: Option<&str>, format: Format) -> Result<File> {
    let now = chrono::Local::now().naive_local();
    let (ex, logo_id) = build(db, actor, scope, filter, since, now).await?;
    let bytes = match format {
        Format::Csv => sv::inventory_csv(&ex.inventur, &ex.nachweis.lines(&ex.inventur.summe)).into_bytes(),
        Format::Json => serde_json::to_vec_pretty(&ex)?,
        Format::Xlsx => xlsx(&ex)?,
        Format::Pdf => {
            let logo = match logo_id {
                Some(id) => {
                    let mut rtx = db.begin_read().await?;
                    super::invoice::load_logo(&mut rtx, Some(id)).await?
                }
                None => None,
            };
            let data = pdf_data(&ex);
            let day = now.date();
            tokio::task::spawn_blocking(move || super::invoicepdf::render_plain(TEMPLATE, &data, logo.as_ref(), day))
                .await
                .map_err(|e| anyhow!("PDF-Erzeugung abgebrochen: {e}"))?
                .map_err(|e| anyhow!("{}", e.to_string().replacen("Rechnungsvorlage", "Vorlage der Inventurliste", 1)))?
        }
    };
    let name = format!("inventur-{}.{}", now.format("%Y-%m-%d"), format.ext());
    let sha256 = super::datasheets::sha256_hex(&bytes);
    let mut file = File { name, format, bytes, sha256, protokoll_id: None };
    file.protokoll_id = log(db, actor, &file, now, &ex).await?;
    Ok(file)
}

/// Writes the export log row (None: read-only database or no table v52).
/// An error is returned, not swallowed: a list that cannot be logged is not sent.
async fn log(db: &Db, actor: &Actor, f: &File, now: NaiveDateTime, ex: &Export) -> Result<Option<i64>> {
    if db.readonly || !db.schema().await.has_table(TABLE) {
        tracing::warn!("Inventurliste {} ohne Exportprotokoll (Datenbank schreibgeschützt oder Erweiterung vor v52)", f.name);
        return Ok(None);
    }
    let umfang: String = ex.nachweis.umfang.chars().take(UMFANG_MAX as usize).collect();
    let user: String = actor.user.trim().chars().take(100).collect();
    let d = crate::data! {
        "zeit" => Value::DateTime(now),
        "benutzer" => user,
        "format" => f.format.ext(),
        "dateiname" => f.name.clone(),
        "groesse" => f.bytes.len() as i64,
        "sha256" => f.sha256.clone(),
        "umfang" => umfang,
        "plaetze" => ex.inventur.plaetze.len() as i64,
        "wert" => ex.inventur.summe.wert,
    };
    let mut tx = db.begin(&actor.user).await?;
    let id = crud::insert(&mut tx, TABLE, &d).await?;
    tx.commit().await?;
    Ok(Some(id))
}

/// The latest entries of the export log, newest first.
pub async fn exports(db: &Db, limit: i64) -> Result<Vec<Row>> {
    if !db.schema().await.has_table(TABLE) {
        return Ok(vec![]);
    }
    db.query(
        &format!(
            "SELECT ID AS id, Zeit AS zeit, Benutzer AS benutzer, Format AS format, Dateiname AS dateiname, Groesse AS groesse, \
             Sha256 AS sha256, Umfang AS umfang, Plaetze AS plaetze, Wert AS wert FROM {TABLE} ORDER BY Zeit DESC, ID DESC LIMIT {}",
            limit.clamp(1, 1000)
        ),
        &[],
    )
    .await
}

// ---------------------------------------------------------------------------
// XLSX
// ---------------------------------------------------------------------------

/// The list as workbook: sheet "Übersicht" (header of evidence, totals per
/// box and overall) and sheet "Lagerplätze" (one row per place, a subtotal
/// row after every box, the total at the end). Numbers are numbers, amounts
/// in € format; texts are always written as text, never as formulas.
pub fn xlsx(ex: &Export) -> Result<Vec<u8>> {
    use rust_xlsxwriter::{ExcelDateTime, Format as XFormat, FormatBorder, Workbook};
    let inv = &ex.inventur;
    let mut wb = Workbook::new();
    let bold = XFormat::new().set_bold();
    let title = XFormat::new().set_bold().set_font_size(14);
    let head = XFormat::new().set_bold().set_border_bottom(FormatBorder::Thin).set_text_wrap();
    let money = XFormat::new().set_num_format("#,##0.00 \"€\"");
    let money_b = money.clone().set_bold().set_border_top(FormatBorder::Thin);
    let price = XFormat::new().set_num_format("#,##0.0000 \"€\"");
    // whole numbers without decimal separator ("#,##0.###" would show "5,")
    let qty_int = XFormat::new().set_num_format("#,##0");
    let qty = XFormat::new().set_num_format("#,##0.###");
    let qty_int_b = qty_int.clone().set_bold().set_border_top(FormatBorder::Thin);
    let qty_b = qty.clone().set_bold().set_border_top(FormatBorder::Thin);
    let pick = |v: f64, int: &'_ XFormat, frac: &'_ XFormat| -> XFormat { if v.fract() == 0.0 { int.clone() } else { frac.clone() } };
    let pct = XFormat::new().set_num_format("0.0 %");
    let date = XFormat::new().set_num_format("dd.mm.yyyy");
    let wrap = XFormat::new().set_text_wrap();
    let sub = XFormat::new().set_bold().set_border_top(FormatBorder::Thin);
    let e = |e: rust_xlsxwriter::XlsxError| anyhow!("XLSX nicht erzeugbar: {e}");

    // overview
    let ws = wb.add_worksheet();
    ws.set_name("Übersicht").map_err(e)?;
    ws.set_column_width(0, 26).map_err(e)?;
    ws.set_column_width(1, 16).map_err(e)?;
    for c in 2..=6 {
        ws.set_column_width(c, 18).map_err(e)?;
    }
    let lines = ex.nachweis.lines(&inv.summe);
    let mut r: u32 = 0;
    for (i, (k, v)) in lines.iter().enumerate() {
        ws.write_string_with_format(r, 0, *k, if i == 0 { &title } else { &bold }).map_err(e)?;
        if i == 0 {
            ws.write_string(r, 1, v).map_err(e)?;
        } else {
            ws.merge_range(r, 1, r, 6, v, &wrap).map_err(e)?;
            if v.chars().count() > 90 {
                ws.set_row_height(r, 15.0 * (v.chars().count() as f64 / 90.0).ceil()).map_err(e)?;
            }
        }
        r += 1;
    }
    r += 1;
    let cols = ["Kiste", "Plätze", "Stück", "Wert", "Wert Wiederbeschaffung", "Wert Einkauf", "Abdeckung"];
    for (c, t) in cols.iter().enumerate() {
        ws.write_string_with_format(r, c as u16, *t, &head).map_err(e)?;
    }
    let total_row = |ws: &mut rust_xlsxwriter::Worksheet, r: u32, name: &str, t: &Totals, f: [&XFormat; 5]| -> Result<()> {
        let [f_text, f_int, f_qty, f_money, f_pct] = f;
        ws.write_string_with_format(r, 0, name, f_text).map_err(e)?;
        ws.write_number_with_format(r, 1, t.plaetze as f64, f_int).map_err(e)?;
        ws.write_number_with_format(r, 2, t.stueck, &pick(t.stueck, f_int, f_qty)).map_err(e)?;
        ws.write_number_with_format(r, 3, t.wert, f_money).map_err(e)?;
        ws.write_number_with_format(r, 4, t.wert_wiederbeschaffung, f_money).map_err(e)?;
        ws.write_number_with_format(r, 5, t.wert_einkauf, f_money).map_err(e)?;
        ws.write_number_with_format(r, 6, t.abdeckung, f_pct).map_err(e)?;
        Ok(())
    };
    let plain = XFormat::new();
    for k in &inv.kisten {
        r += 1;
        total_row(ws, r, k.kiste.as_deref().unwrap_or("ohne Kiste"), &k.summe, [&plain, &qty_int, &qty, &money, &pct])?;
    }
    r += 1;
    let pct_b = pct.clone().set_bold().set_border_top(FormatBorder::Thin);
    total_row(ws, r, "Gesamt", &inv.summe, [&sub, &qty_int_b, &qty_b, &money_b, &pct_b])?;

    // places
    let ws = wb.add_worksheet();
    ws.set_name("Lagerplätze").map_err(e)?;
    let widths = [18.0, 8.0, 26.0, 22.0, 12.0, 9.0, 12.0, 11.0, 16.0, 16.0, 11.0, 6.0, 30.0, 13.0, 14.0, 20.0, 13.0, 11.0];
    for (c, w) in widths.iter().enumerate() {
        ws.set_column_width(c as u16, *w).map_err(e)?;
    }
    for (c, t) in sv::COLUMNS.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, *t, &head).map_err(e)?;
    }
    ws.set_freeze_panes(1, 0).map_err(e)?;
    let mut r: u32 = 1;
    let text = |ws: &mut rust_xlsxwriter::Worksheet, r: u32, c: u16, v: Option<&str>| -> Result<()> {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            // a cell holds at most 32767 characters (a long offer note would fail the file)
            match v.char_indices().nth(32_000) {
                Some((i, _)) => ws.write_string(r, c, format!("{}…", &v[..i])).map_err(e)?,
                None => ws.write_string(r, c, v).map_err(e)?,
            };
        }
        Ok(())
    };
    let opt_money = |ws: &mut rust_xlsxwriter::Worksheet, r: u32, c: u16, v: Option<f64>, f: &XFormat| -> Result<()> {
        if let Some(v) = v {
            ws.write_number_with_format(r, c, v, f).map_err(e)?;
        }
        Ok(())
    };
    let day = |ws: &mut rust_xlsxwriter::Worksheet, r: u32, c: u16, v: Option<&str>| -> Result<()> {
        let Some(v) = v.and_then(|v| v.get(..10)) else { return Ok(()) };
        match ExcelDateTime::parse_from_str(v) {
            Ok(d) => ws.write_datetime_with_format(r, c, &d, &date).map(|_| ()).map_err(e),
            Err(_) => ws.write_string(r, c, v).map(|_| ()).map_err(e),
        }
    };
    let mut boxes = inv.kisten.iter();
    let mut current: Option<Option<i64>> = None;
    let place_row = |ws: &mut rust_xlsxwriter::Worksheet, r: u32, p: &PlaceValue| -> Result<()> {
        text(ws, r, 0, Some(p.kiste.as_deref().unwrap_or("ohne Kiste")))?;
        text(ws, r, 1, p.lagernr.as_deref())?;
        text(ws, r, 2, p.bauteil.as_deref())?;
        text(ws, r, 3, p.variante.as_deref())?;
        text(ws, r, 4, p.gehause.as_deref())?;
        ws.write_number_with_format(r, 5, p.menge, &pick(p.menge, &qty_int, &qty)).map_err(e)?;
        opt_money(ws, r, 6, p.preis_stueck, &price)?;
        text(ws, r, 7, Some(sv::source_label(p.preis_quelle)))?;
        text(ws, r, 8, p.lieferant.as_deref())?;
        text(ws, r, 9, p.bestellnr.as_deref())?;
        day(ws, r, 10, p.preis_datum.as_deref())?;
        if p.vergleichstyp {
            ws.write_string(r, 11, "ja").map_err(e)?;
        }
        text(ws, r, 12, p.bemerkung.as_deref())?;
        ws.write_number_with_format(r, 13, p.wert, &money).map_err(e)?;
        opt_money(ws, r, 14, p.wert_wiederbeschaffung, &money)?;
        text(ws, r, 15, p.angebot_wiederbeschaffung.as_deref())?;
        opt_money(ws, r, 16, p.wert_einkauf, &money)?;
        day(ws, r, 17, p.inventur.as_deref())?;
        Ok(())
    };
    let subtotal = |ws: &mut rust_xlsxwriter::Worksheet, r: u32, name: &str, t: &Totals| -> Result<()> {
        for c in 0..sv::COLUMNS.len() as u16 {
            ws.write_blank(r, c, &sub).map_err(e)?;
        }
        ws.write_string_with_format(r, 2, name, &sub).map_err(e)?;
        ws.write_number_with_format(r, 5, t.stueck, &pick(t.stueck, &qty_int_b, &qty_b)).map_err(e)?;
        ws.write_number_with_format(r, 13, t.wert, &money_b).map_err(e)?;
        ws.write_number_with_format(r, 14, t.wert_wiederbeschaffung, &money_b).map_err(e)?;
        ws.write_number_with_format(r, 16, t.wert_einkauf, &money_b).map_err(e)?;
        Ok(())
    };
    // the places come grouped by box in the order of `kisten`
    let mut open: Option<&sv::BoxTotals> = None;
    for p in &inv.plaetze {
        if current != Some(p.kiste_id) {
            if let Some(b) = open.take() {
                subtotal(ws, r, &format!("Summe {}", b.kiste.as_deref().unwrap_or("ohne Kiste")), &b.summe)?;
                r += 2;
            }
            current = Some(p.kiste_id);
            open = boxes.find(|b| b.kiste_id == p.kiste_id);
        }
        place_row(ws, r, p)?;
        r += 1;
    }
    if let Some(b) = open.take() {
        subtotal(ws, r, &format!("Summe {}", b.kiste.as_deref().unwrap_or("ohne Kiste")), &b.summe)?;
        r += 2;
    }
    subtotal(ws, r, "Gesamt", &inv.summe)?;
    wb.save_to_buffer().map_err(e)
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

/// The template data of the PDF: everything already formatted in German.
pub fn pdf_data(ex: &Export) -> serde_json::Value {
    use serde_json::json;
    let inv = &ex.inventur;
    let n = &ex.nachweis;
    let opt_eur = |v: Option<f64>| v.map(eur).unwrap_or_default();
    let sums = |t: &Totals| {
        json!({
            "plaetze": t.plaetze.to_string(),
            "stueck": de_qty(t.stueck),
            "wert": eur(t.wert),
            "wert_wb": eur(t.wert_wiederbeschaffung),
            "wert_ek": eur(t.wert_einkauf),
            "abdeckung": pct(t.abdeckung),
        })
    };
    let mut kisten: Vec<serde_json::Value> = Vec::new();
    let mut boxes = inv.kisten.iter();
    let mut current: Option<Option<i64>> = None;
    for p in &inv.plaetze {
        if current != Some(p.kiste_id) {
            current = Some(p.kiste_id);
            let b = boxes.find(|b| b.kiste_id == p.kiste_id);
            kisten.push(json!({
                "name": p.kiste.clone().unwrap_or_else(|| "ohne Kiste".into()),
                "summe": b.map(|b| sums(&b.summe)).unwrap_or_else(|| sums(&Totals::default())),
                "plaetze": [],
            }));
        }
        let quelle = match (p.preis_quelle, &p.lieferant) {
            ("angebot", Some(l)) => format!("Angebot {l}"),
            (q, _) => sv::source_label(q).to_string(),
        };
        // the offer behind the replacement value when the value is the variant's own price
        let quelle = match &p.angebot_wiederbeschaffung {
            Some(a) => format!("{quelle}\nWB: {a}"),
            None => quelle,
        };
        let note: Option<String> = p.bemerkung.as_ref().map(|b| {
            let one = b.split_whitespace().collect::<Vec<_>>().join(" ");
            if one.chars().count() > 120 {
                format!("{}…", one.chars().take(119).collect::<String>())
            } else {
                one
            }
        });
        let variante = [p.variante.clone(), p.gehause.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let row = json!({
            "fach": p.lagernr.clone().unwrap_or_default(),
            "bauteil": p.bauteil.clone().unwrap_or_default(),
            "variante": variante,
            "bemerkung": note,
            "menge": de_qty(p.menge),
            "preis": p.preis_stueck.map(|v| format!("{} €", de_grouped(v, 4))).unwrap_or_default(),
            "quelle": quelle,
            "ohne_preis": p.preis_stueck.is_none() && p.menge > 0.0,
            "bestellnr": p.bestellnr.clone().unwrap_or_default(),
            "preis_datum": p.preis_datum.as_deref().map(de_day).unwrap_or_default(),
            "vt": p.vergleichstyp,
            "wert": if p.preis_stueck.is_some() { eur(p.wert) } else { String::new() },
            "wert_wb": opt_eur(p.wert_wiederbeschaffung),
            "wert_ek": opt_eur(p.wert_einkauf),
            "inventur": p.inventur.as_deref().map(de_day).unwrap_or_else(|| "nie".into()),
        });
        if let Some(serde_json::Value::Array(a)) = kisten.last_mut().and_then(|k| k.get_mut("plaetze")) {
            a.push(row);
        }
    }
    json!({
        "titel": "Inventurliste",
        // `render_plain` sets the document author from it
        "verkaeufer": { "name": n.firma.clone().unwrap_or_default() },
        "firma": n.firma,
        "anschrift": n.firma_anschrift,
        "stichtag": n.stichtag_de(),
        "benutzer": n.benutzer,
        "umfang": n.umfang,
        "abdeckung": coverage_text(&inv.summe),
        "regel": n.bewertungsregel,
        "legende": n.legende_vergleichstyp,
        "kisten": kisten,
        "summe": sums(&inv.summe),
        "leer": inv.plaetze.is_empty(),
    })
}

#[cfg(test)]
#[path = "inventurnachweis_tests.rs"]
mod tests;
