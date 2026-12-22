// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Own receipts and contributions in kind (v37, `docs/BUCHHALTUNG.md`,
//! Eingangsbelege): two kinds of incoming documents ElagER writes itself.
//!
//! * **Eigenbeleg** – replaces a missing original receipt of one purchase:
//!   date of the expense, seller/recipient (address or free name), lines,
//!   gross total, the reason the original is missing (required), project,
//!   booking case and how it was paid (bank, cash, PayPal, privately or open
//!   to the seller). Recognised only in exceptions: the release shows a
//!   warning.
//! * **Einlagebeleg** – the owner contributes goods bought privately: date,
//!   project, lines (value = private gross purchase price, original seller,
//!   date of purchase), the private receipts as attachments. Always booked
//!   to private deposits (`Zahlung_Privat`, booking case `privateinlage`):
//!   one booking of the total on the document's booking case (default
//!   `wareneingang`) – a contribution goes onto one expense account; mixed
//!   cases are separate contributions.
//!
//! Both become a document of `elager_eingangsbeleg` with `Art`, the lines as
//! JSON (`Positionen`) and a PDF rendered from `assets/invoice/eigenbeleg.typ`
//! (title, number EB…, all details, creation date and user, a line "Ort,
//! Datum, Unterschrift") stored as its file with SHA-256, status `neu`, in
//! one transaction with the attachments (`elager_eingangsbeleg_anhang`).
//! From then on release, payment and cancellation are those of
//! `domain::incoming`; what the PDF shows (amount, date, name) is fixed.
//!
//! [`suggestions`] proposes lines from stock movements: receipts whose reason
//! names a contribution ("Einlage") and – with a project – the withdrawals for
//! that project.

use super::einvoice::{self, de_date, de_money, de_qty};
use super::incoming::{self, Form, IncomingDoc, NewFile, KIND_DEPOSIT, KIND_OWN, MAX_FILE, PRIVATE};
use super::invoice::{self, Store};
use super::{conflict, invalid, Actor};
use crate::db::decimal::Scale;
use crate::db::{Db, RowExt, Value};
use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use rust_decimal::prelude::FromPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Most attachments of one document.
pub const MAX_ATTACHMENTS: usize = 20;
/// Most bytes of all attachments of one document together.
pub const MAX_TOTAL: usize = 2 * MAX_FILE;

/// One line of an own receipt or contribution.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct LineIn {
    pub bezeichnung: String,
    pub menge: Decimal,
    /// gross per unit (contribution: the private purchase price)
    pub einzelpreis: Decimal,
    #[serde(default)]
    pub bauteilvariante_id: Option<i64>,
    /// contribution: where it was bought privately
    #[serde(default)]
    pub verkaeufer: Option<String>,
    /// contribution: when it was bought
    #[serde(default)]
    pub kaufdatum: Option<NaiveDate>,
    /// contribution: the stock movement the line was taken from (one contribution per movement)
    #[serde(default)]
    pub bewegung_id: Option<i64>,
}

/// What a form sends.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Input {
    /// date of the expense (own receipt) or of the contribution
    pub belegdatum: Option<NaiveDate>,
    /// seller/recipient (own receipt) or the owner (contribution) as address
    pub adr_id: Option<i64>,
    /// … or as free name (an address is needed for the release)
    pub name: Option<String>,
    #[serde(default)]
    pub positionen: Vec<LineIn>,
    /// gross total; when given it must equal the sum of the lines
    pub brutto: Option<Decimal>,
    /// own receipt: why the original is missing (required)
    pub grund: Option<String>,
    pub projekt_id: Option<i64>,
    /// expense case (contribution: default `wareneingang`)
    pub buchungsfall: Option<String>,
    /// own receipt: bank | kasse | paypal | privat, or none (open to the seller); contribution: always privat
    pub zahlungsart: Option<String>,
    /// with a payment: when (default: `belegdatum`)
    pub bezahlt_am: Option<NaiveDate>,
    pub text: Option<String>,
    pub bemerkung: Option<String>,
}

/// A line as stored and printed.
#[derive(Debug, Clone, Serialize)]
struct Line {
    nr: usize,
    bezeichnung: String,
    menge: Decimal,
    einzelpreis: Decimal,
    gesamt: Decimal,
    bauteilvariante_id: Option<i64>,
    verkaeufer: Option<String>,
    kaufdatum: Option<NaiveDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bewegung_id: Option<i64>,
}

fn trimmed(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Refuses a text longer than its column (`max` characters) instead of cutting what the PDF shows.
fn too_long(what: &str, s: &str, max: usize) -> Result<()> {
    match s.trim().chars().count() > max {
        true => Err(invalid(format!("{what} ist zu lang (höchstens {max} Zeichen)"))),
        false => Ok(()),
    }
}

/// Longest reason of an own receipt (it goes into `Bemerkung` and the PDF).
pub const MAX_REASON: usize = 500;
/// Longest further note.
pub const MAX_NOTE: usize = 2000;

/// Checks the lines; returns them numbered with their totals and the sum.
fn lines_of(input: &Input, deposit: bool) -> Result<(Vec<Line>, Decimal)> {
    if input.positionen.is_empty() {
        return Err(invalid("Mindestens eine Position angeben"));
    }
    if input.positionen.len() > 500 {
        return Err(invalid("Höchstens 500 Positionen"));
    }
    let mut out = Vec::new();
    for (i, l) in input.positionen.iter().enumerate() {
        let nr = i + 1;
        let name = l.bezeichnung.trim();
        if name.is_empty() {
            return Err(invalid(format!("Position {nr}: Bezeichnung fehlt")));
        }
        too_long(&format!("Position {nr}: Bezeichnung"), name, 250)?;
        too_long(&format!("Position {nr}: Verkäufer"), l.verkaeufer.as_deref().unwrap_or(""), 150)?;
        if l.menge <= Decimal::ZERO {
            return Err(invalid(format!("Position {nr}: Menge muss größer als 0 sein")));
        }
        if l.einzelpreis < Decimal::ZERO || (deposit && l.einzelpreis.is_zero()) {
            return Err(invalid(format!("Position {nr}: {} fehlt oder ist negativ", if deposit { "Wert (privater Einkaufspreis)" } else { "Einzelpreis" })));
        }
        let menge = Scale::Qty.check(l.menge, "Menge")?;
        let einzelpreis = Scale::Qty.check(l.einzelpreis, "Einzelpreis")?;
        out.push(Line {
            nr,
            bezeichnung: name.to_string(),
            menge,
            einzelpreis,
            gesamt: einvoice::round2(menge * einzelpreis),
            bauteilvariante_id: l.bauteilvariante_id,
            verkaeufer: trimmed(&l.verkaeufer),
            kaufdatum: l.kaufdatum,
            bewegung_id: l.bewegung_id.filter(|_| deposit),
        });
    }
    let sum: Decimal = out.iter().map(|l| l.gesamt).sum();
    if sum <= Decimal::ZERO {
        return Err(invalid("Die Summe der Positionen muss größer als 0 sein"));
    }
    if let Some(b) = input.brutto.filter(|b| einvoice::round2(*b) != sum) {
        return Err(invalid(format!("Betrag {} passt nicht zur Summe der Positionen {}", de_money(b, "EUR"), de_money(sum, "EUR"))));
    }
    Ok((out, sum))
}

fn pay_text(z: Option<&str>, am: Option<NaiveDate>) -> String {
    let when = am.map(|d| format!(" am {}", de_date(d))).unwrap_or_default();
    match z {
        Some(incoming::PRIVATE) => format!("privat bezahlt (Privateinlage){when}"),
        Some("bank") => format!("Bank{when}"),
        Some("kasse") => format!("bar (Kasse){when}"),
        Some("paypal") => format!("PayPal{when}"),
        _ => "noch offen".to_string(),
    }
}

/// Creates an own receipt (`kind` = `eigenbeleg`) or a contribution
/// (`einlagebeleg`) with its PDF and the attachments, status `neu`: nothing
/// is booked before the release.
pub async fn create(db: &Db, store: &Store, actor: &Actor, kind: &str, input: &Input, attachments: Vec<NewFile>) -> Result<IncomingDoc> {
    let ready = {
        let schema = db.schema().await;
        incoming::available(&schema) && incoming::has_private(&schema) && schema.has_table(incoming::ATTACHMENTS)
    };
    if !ready {
        return Err(conflict("Eigen- und Einlagebelege brauchen die ElagER-Erweiterung v37: ElagER einmal mit beschreibbarer Datenbank starten"));
    }
    let deposit = match kind {
        KIND_OWN => false,
        KIND_DEPOSIT => true,
        k => return Err(invalid(format!("Art „{k}“ unbekannt: eigenbeleg oder einlagebeleg"))),
    };
    let title = if deposit { "Einlagebeleg" } else { "Eigenbeleg" };
    let today = super::today();
    let datum = input.belegdatum.ok_or_else(|| invalid(format!("{title}: Datum fehlt")))?;
    if datum > today {
        return Err(invalid(format!("Datum {} liegt in der Zukunft", de_date(datum))));
    }
    let (lines, sum) = lines_of(input, deposit)?;
    let grund = trimmed(&input.grund);
    if !deposit && grund.is_none() {
        return Err(invalid("Eigenbeleg: Grund für den fehlenden Originalbeleg angeben (Pflicht)"));
    }
    let name = trimmed(&input.name);
    if !deposit && name.is_none() && input.adr_id.is_none() {
        return Err(invalid("Eigenbeleg: Verkäufer bzw. Empfänger angeben (Adresse oder Name)"));
    }
    if deposit && input.adr_id.is_none() {
        return Err(invalid("Einlagebeleg: Adresse des Inhabers als Einlegenden angeben (nötig für die Freigabe; sie steht im PDF)"));
    }
    too_long("Name", name.as_deref().unwrap_or(""), 150)?;
    too_long("Grund", grund.as_deref().unwrap_or(""), MAX_REASON)?;
    too_long("Text", input.text.as_deref().unwrap_or(""), 250)?;
    too_long("Bemerkung", input.bemerkung.as_deref().unwrap_or(""), MAX_NOTE)?;
    check_files(&attachments, 0, 0, &[])?;
    let zahlungsart = match deposit {
        true => {
            if trimmed(&input.zahlungsart).is_some_and(|z| !z.eq_ignore_ascii_case(PRIVATE)) {
                return Err(invalid("Ein Einlagebeleg wird immer an Privateinlagen gebucht (Zahlungsart privat)"));
            }
            Some(json!(PRIVATE))
        }
        false => trimmed(&input.zahlungsart).map(|z| json!(z)),
    };
    let case = match (trimmed(&input.buchungsfall), deposit) {
        (Some(c), _) => c,
        (None, true) => "wareneingang".to_string(),
        (None, false) => return Err(invalid("Eigenbeleg: Buchungsfall (Aufwandskonto) angeben")),
    };
    // one contribution per stock movement
    let used = deposited(db).await?;
    if let Some((b, nr)) = lines.iter().filter_map(|l| l.bewegung_id).find_map(|b| used.get(&b).map(|nr| (b, nr))) {
        return Err(conflict(format!("Lagerbewegung {b} steckt schon im Einlagebeleg {nr}")));
    }
    // the fields through the same checks as a captured document
    let mut fields = serde_json::Map::new();
    fields.insert("belegdatum".into(), json!(datum));
    fields.insert("brutto".into(), json!(sum.to_string()));
    fields.insert("buchungsfall".into(), json!(case));
    if let Some(z) = zahlungsart {
        fields.insert("zahlungsart".into(), z);
    }
    // paid: on the day of the expense unless said otherwise (a receipt of a purchase paid on the spot)
    if fields.contains_key("zahlungsart") {
        fields.insert("bezahlt_am".into(), json!(input.bezahlt_am.unwrap_or(datum)));
    }
    if let Some(a) = input.adr_id {
        fields.insert("adr_id".into(), json!(a));
    }
    if let Some(n) = &name {
        fields.insert("lieferant_name".into(), json!(n));
    }
    if let Some(p) = input.projekt_id {
        fields.insert("projekt_id".into(), json!(p));
    }
    let text_default = match (deposit, &grund) {
        (true, _) => "Sacheinlage aus dem Privatvermögen".to_string(),
        (false, Some(g)) => format!("Eigenbeleg: {g}").chars().take(250).collect(),
        (false, None) => "Eigenbeleg".to_string(),
    };
    fields.insert("text".into(), json!(trimmed(&input.text).unwrap_or(text_default)));
    let mut bemerkung = Vec::new();
    if let Some(g) = &grund {
        bemerkung.push(format!("Grund für den Eigenbeleg: {g}"));
    }
    if let Some(b) = trimmed(&input.bemerkung) {
        bemerkung.push(b);
    }
    if !bemerkung.is_empty() {
        fields.insert("bemerkung".into(), json!(bemerkung.join("\n")));
    }
    let mut form = Form::default();
    incoming::apply(&mut form, &fields)?;
    form.zuordnung = form.adr_id.map(|_| incoming::MATCH_MANUAL.to_string());
    incoming::check_form(db, &mut form, name.is_none()).await?;
    if let Some(a) = form.adr_id {
        incoming::ensure_creditor(db, actor, a).await?;
    }

    // what the PDF shows besides the lines
    let ext = invoice::Ext::of(db).await;
    let mut rtx = db.begin_read().await?;
    let company = invoice::company(&mut rtx, &ext, today, false).await?.ok_or_else(|| super::sales_company::none_on(today))?;
    let logo = invoice::load_logo(&mut rtx, company.logo_id).await?;
    let projekt = match form.projekt_id {
        Some(p) => invoice::project_name(&mut rtx, p).await?.map(|n| format!("{n} (#{p})")),
        None => None,
    };
    let partner: Vec<String> = match form.adr_id {
        Some(a) => {
            let snap = incoming::supplier_snapshot(db, a).await?;
            [form.lieferant_name.clone().or(snap.as_ref().map(|s| s.name.clone())), snap.and_then(|s| s.anschrift)].into_iter().flatten().collect()
        }
        None => form.lieferant_name.clone().into_iter().collect(),
    };
    drop(rtx);
    let partner = if partner.is_empty() { vec!["Inhaber (Privatvermögen)".to_string()] } else { partner };
    let stored: Vec<serde_json::Value> = lines.iter().map(|l| json!(l)).collect();
    let positionen = serde_json::to_string(&stored)?;
    let names: Vec<String> = attachments.iter().map(|a| incoming::clean_name(&a.name)).collect();

    let mut tx = db.begin(&actor.user).await?;
    let (id, nr) = incoming::insert_kind_tx(&mut tx, actor, &form, None, None, Some((kind, &positionen))).await?;
    let data = json!({
        "titel": title,
        "nummer": nr,
        "datum": de_date(datum),
        "erstellt": de_date(today),
        "ersteller": actor.user,
        // the document author of `render_plain`
        "verkaeufer": &company.party,
        "betrieb": &company.party,
        "partner_titel": if deposit { "Einlegender" } else { "Verkäufer / Empfänger" },
        "partner": partner,
        "grund": grund,
        "projekt": projekt,
        "zahlungsart": pay_text(form.zahlungsart.as_deref(), form.bezahlt_am),
        "buchungsfall": incoming::case_label(&case),
        "einlage": deposit,
        "hinweis": if deposit {
            Some("Sacheinlage aus dem Privatvermögen: Die aufgeführten Waren hat der Inhaber privat gekauft und dem Betrieb überlassen. Die privaten Kaufbelege liegen als Anlagen bei.")
        } else {
            Some("Eigenbeleg anstelle eines fehlenden Originalbelegs. Die Angaben sind vollständig und richtig.")
        },
        "anhaenge": names,
        "positionen": lines.iter().map(|l| json!({
            "nr": l.nr,
            "bezeichnung": l.bezeichnung,
            "menge": de_qty(l.menge),
            "einzelpreis": de_money(l.einzelpreis, "EUR"),
            "gesamt": de_money(l.gesamt, "EUR"),
            "verkaeufer": l.verkaeufer,
            "kaufdatum": l.kaufdatum.map(de_date),
        })).collect::<Vec<_>>(),
        "summe": de_money(sum, "EUR"),
    });
    // Rendered inside the write transaction (number and PDF commit together or not
    // at all): it holds the number range for the render time, well below a second.
    let template = store.own_receipt_template()?;
    let pdf = tokio::task::spawn_blocking(move || super::invoicepdf::render_plain(&template, &data, logo.as_ref(), today))
        .await
        .map_err(|e| anyhow!("PDF-Erzeugung abgebrochen: {e}"))?
        .map_err(|e| anyhow!("{}", e.to_string().replacen("Rechnungsvorlage", "Vorlage des Eigenbelegs", 1)))?;
    let file_name = format!("{nr}-{kind}.pdf");
    let sha = incoming::sha256(&pdf);
    tx.execute(
        &format!("UPDATE {} SET Datei = ?, Datei_Name = ?, Datei_Typ = 'application/pdf', Datei_SHA256 = ?, Format = ? WHERE ID = ?", incoming::TABLE),
        &[Value::Blob(pdf), Value::Text(file_name), Value::Text(sha), Value::Text(super::einvoice_read::FMT_PDF.into()), Value::Int(id)],
    )
    .await?;
    for (i, a) in attachments.iter().enumerate() {
        tx.execute(
            &format!("INSERT INTO {} (Eingangsbeleg_ID, Nr, Datei, Datei_Name, Datei_Typ, Datei_SHA256, Erfasst_Von) VALUES (?, ?, ?, ?, ?, ?, ?)", incoming::ATTACHMENTS),
            &[
                Value::Int(id),
                Value::Int(i as i64 + 1),
                Value::Blob(a.bytes.clone()),
                Value::Text(incoming::clean_name(&a.name)),
                Value::Text(incoming::mime_of(&a.name, &a.bytes).into()),
                Value::Text(incoming::sha256(&a.bytes)),
                super::invoice::opt_text(&actor.user),
            ],
        )
        .await?;
    }
    tx.commit().await?;
    tracing::info!("{title} {nr} erstellt ({})", actor.user);
    incoming::get(db, id).await
}

/// Checks attachments before storing them: at most `MAX_ATTACHMENTS` per
/// document and `MAX_TOTAL` bytes together (with the `count` files of `bytes`
/// already stored), none empty or above `MAX_FILE`, a file named .pdf really a
/// PDF, and no file twice (by SHA-256, also against the stored ones `known`).
fn check_files(files: &[NewFile], count: usize, bytes: usize, known: &[String]) -> Result<()> {
    if count + files.len() > MAX_ATTACHMENTS {
        return Err(invalid(format!("Höchstens {MAX_ATTACHMENTS} Anhänge je Beleg (vorhanden {count}, neu {})", files.len())));
    }
    if bytes + files.iter().map(|a| a.bytes.len()).sum::<usize>() > MAX_TOTAL {
        return Err(invalid(format!("Anhänge zusammen höchstens {} MB je Beleg", MAX_TOTAL >> 20)));
    }
    let mut seen: Vec<String> = known.to_vec();
    for a in files {
        if a.bytes.is_empty() {
            return Err(invalid(format!("Anhang {} ist leer", a.name)));
        }
        if a.bytes.len() > MAX_FILE {
            return Err(invalid(format!("Anhang {} ist zu groß (höchstens {} MB)", a.name, MAX_FILE >> 20)));
        }
        if a.name.to_ascii_lowercase().ends_with(".pdf") && !a.bytes.starts_with(b"%PDF") {
            return Err(invalid(format!("Anhang {} ist keine PDF-Datei (beginnt nicht mit %PDF)", a.name)));
        }
        let sha = incoming::sha256(&a.bytes);
        if seen.contains(&sha) {
            return Err(conflict(format!("Anhang {} ist schon am Beleg (gleicher Inhalt)", a.name)));
        }
        seen.push(sha);
    }
    Ok(())
}

/// Adds attachments (the private receipts) to an own receipt or contribution
/// that is still new: numbered on from the last, each with its SHA-256. The
/// rendered PDF of the document stays as it is; after the release, a reversal
/// or discarding the attachments are locked (also by trigger).
pub async fn add_attachments(db: &Db, actor: &Actor, id: i64, files: Vec<NewFile>) -> Result<IncomingDoc> {
    let schema = db.schema().await;
    if !(incoming::available(&schema) && schema.has_table(incoming::ATTACHMENTS)) {
        return Err(invalid("Anhänge an Eingangsbelege fehlen in der Datenbank: Datenbank-Upgrade ausführen"));
    }
    drop(schema);
    if files.is_empty() {
        return Err(invalid("Keine Datei angegeben (Feld anhang)"));
    }
    let mut tx = db.begin(&actor.user).await?;
    let r = tx
        .query_one(&format!("SELECT Belegnr, Status, Art FROM {} WHERE ID = ?{}", incoming::TABLE, invoice::lock_suffix(tx.backend)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| super::not_found(format!("Eingangsbeleg {id} nicht gefunden")))?;
    let nr = r.get("belegnr").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let status = r.get("status").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let art = r.get("art").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    if art != KIND_OWN && art != KIND_DEPOSIT {
        return Err(conflict(format!("Eingangsbeleg {nr} ist kein Eigen- oder Einlagebeleg: Anhänge lassen sich nur dort nachreichen")));
    }
    if status != incoming::NEW {
        return Err(conflict(format!("Eingangsbeleg {nr} ist {status}: Anhänge lassen sich nur bei neuen Belegen nachreichen")));
    }
    let proof_col = if super::receiptproof::available(&tx.schema) { "Nachweis_Nr" } else { "NULL AS Nachweis_Nr" };
    let rows = tx
        .query(&format!("SELECT Nr, {proof_col}, Datei_SHA256, {} AS Groesse FROM {} WHERE Eingangsbeleg_ID = ?", incoming::length_of(tx.backend, "Datei"), incoming::ATTACHMENTS), &[Value::Int(id)])
        .await?;
    let known: Vec<String> = rows.iter().filter_map(|r| r.get("datei_sha256").and_then(|v| v.as_str().map(str::to_string))).collect();
    let last = rows.iter().filter_map(|r| r.get("nr").and_then(|v| v.as_i64())).max().unwrap_or(0);
    // late proofs (v53) do not count toward the attachment limits (they have their own);
    // their hashes and numbers do count (no file twice, numbers go on)
    let ordinary: Vec<_> = rows.iter().filter(|r| r.get("nachweis_nr").and_then(|v| v.as_i64()).is_none()).collect();
    let bytes: usize = ordinary.iter().filter_map(|r| r.get("groesse").and_then(|v| v.as_i64())).map(|n| n.max(0) as usize).sum();
    check_files(&files, ordinary.len(), bytes, &known)?;
    for (i, a) in files.iter().enumerate() {
        tx.execute(
            &format!("INSERT INTO {} (Eingangsbeleg_ID, Nr, Datei, Datei_Name, Datei_Typ, Datei_SHA256, Erfasst_Von) VALUES (?, ?, ?, ?, ?, ?, ?)", incoming::ATTACHMENTS),
            &[
                Value::Int(id),
                Value::Int(last + i as i64 + 1),
                Value::Blob(a.bytes.clone()),
                Value::Text(incoming::clean_name(&a.name)),
                Value::Text(incoming::mime_of(&a.name, &a.bytes).into()),
                Value::Text(incoming::sha256(&a.bytes)),
                super::invoice::opt_text(&actor.user),
            ],
        )
        .await?;
    }
    tx.commit().await?;
    tracing::info!("Eingangsbeleg {nr}: {} Anhang/Anhänge nachgereicht ({})", files.len(), actor.user);
    incoming::get(db, id).await
}

/// A line proposed from a stock movement.
#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    pub bewegung_id: i64,
    /// `zugang` (receipt naming a contribution) or `abgang` (withdrawal for the project)
    pub art: &'static str,
    pub datum: Option<String>,
    pub bauteil_id: Option<i64>,
    pub bauteilvariante_id: Option<i64>,
    pub bezeichnung: String,
    pub menge: Decimal,
    /// unit price of the movement, if any (often not set: the value comes from the user)
    pub epreis: Option<Decimal>,
    pub grund: Option<String>,
    pub projekt_id: Option<i64>,
    pub kiste: Option<String>,
    /// the contribution (number) that holds this movement already
    pub eingelegt: Option<String>,
}

/// The stock movements in a live contribution (neu or freigegeben): movement → document number.
async fn deposited(db: &Db) -> Result<std::collections::HashMap<i64, String>> {
    let mut out = std::collections::HashMap::new();
    if !db.schema().await.has_col(incoming::TABLE, "Art") {
        return Ok(out);
    }
    let rows = db
        .query(
            &format!("SELECT Belegnr, Positionen FROM {} WHERE Art = ? AND Status IN ('neu', 'freigegeben')", incoming::TABLE),
            &[Value::Text(KIND_DEPOSIT.into())],
        )
        .await?;
    for r in rows {
        let nr = r.text("belegnr").unwrap_or_default();
        let lines: serde_json::Value = r.text("positionen").and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_default();
        for b in lines.as_array().into_iter().flatten().filter_map(|l| l.get("bewegung_id").and_then(|v| v.as_i64())) {
            out.insert(b, nr.clone());
        }
    }
    Ok(out)
}

/// The lower-case words (letter runs) of `s`.
fn words(s: &str) -> Vec<String> {
    s.to_lowercase().split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// The reason names a contribution: the word „Einlage“ or a compound ending in it
/// (Sacheinlage, Privateinlage) – not „Einlagerung“, „einlagern“.
fn names_deposit(grund: &str) -> bool {
    words(grund).iter().any(|w| w.ends_with("einlage"))
}

/// The reason names project `p`: „Projekt 40“, „Projekt40“ – as a whole number („Projekt 4“ is not 40).
fn names_project(grund: &str, p: i64) -> bool {
    let low = grund.to_lowercase();
    let mut rest = low.as_str();
    while let Some(i) = rest.find("projekt") {
        let starts_word = rest[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after = rest[i + "projekt".len()..].trim_start();
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if starts_word && digits.parse::<i64>().is_ok_and(|n| n == p) {
            return true;
        }
        rest = &rest[i + "projekt".len()..];
    }
    false
}

/// Lines for a contribution from stock movements: receipts whose reason names
/// a contribution („Einlage“ as a word) – with `projekt_id` only those of
/// that project: their `Projekt_ID`, or without one „Projekt <id>“ in the
/// reason – and the withdrawals for that project whose part has no such
/// receipt (the same goods are proposed once, the receipt first). Movements
/// already in a contribution carry its number (`eingelegt`). Newest first, at
/// most 500.
pub async fn suggestions(db: &Db, projekt_id: Option<i64>) -> Result<Vec<Suggestion>> {
    let ready = {
        let schema = db.schema().await;
        schema.has_table("bauteilbewegung") && schema.has_col("bauteilbewegung", "Grund") && schema.has_col("bauteilbewegung", "Projekt_ID")
    };
    if !ready {
        return Ok(Vec::new());
    }
    let base = "SELECT w.ID, w.Datum, w.Bauteil_ID, w.BauteilVariante_ID, w.PMMenge, w.EPreis, w.Grund, w.Projekt_ID, \
                b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, x.Bezeichnung AS kiste \
                FROM bauteilbewegung w LEFT JOIN bauteil b ON b.ID = w.Bauteil_ID \
                LEFT JOIN bauteilvariante v ON v.ID = w.BauteilVariante_ID \
                LEFT JOIN bauteilkiste k ON k.ID = w.BauteilKiste_ID LEFT JOIN kiste x ON x.ID = k.Kiste_ID";
    // the database narrows down, the words are checked here
    let mut params = Vec::new();
    let mut sql = format!("{base} WHERE w.PMMenge > 0 AND LOWER(COALESCE(w.Grund, '')) LIKE '%einlage%'");
    if let Some(p) = projekt_id {
        sql.push_str(&format!(" UNION ALL {base} WHERE w.PMMenge < 0 AND w.Projekt_ID = ?"));
        params.push(Value::Int(p));
    }
    let rows = db.query(&format!("SELECT * FROM ({sql}) s ORDER BY Datum DESC, ID DESC LIMIT 5000"), &params).await?;
    let used = deposited(db).await?;
    let dec = |f: Option<f64>| f.and_then(Decimal::from_f64).map(|d| d.round_dp(4).normalize());
    let all: Vec<Suggestion> = rows
        .iter()
        .map(|r| {
            let pm = r.float("pmmenge").unwrap_or(0.0);
            let id = r.int("id").unwrap_or_default();
            let name = [r.text("bauteil"), r.text("variante")].into_iter().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            Suggestion {
                bewegung_id: id,
                art: if pm > 0.0 { "zugang" } else { "abgang" },
                datum: r.text("datum").map(|d| d.chars().take(10).collect()),
                bauteil_id: r.int("bauteil_id"),
                bauteilvariante_id: r.int("bauteilvariante_id"),
                bezeichnung: if name.is_empty() { format!("Bewegung {id}") } else { name },
                menge: dec(Some(pm.abs())).unwrap_or_default(),
                epreis: dec(r.float("epreis")).filter(|d| *d > Decimal::ZERO),
                grund: r.text("grund").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                projekt_id: r.int("projekt_id").filter(|p| *p > 0),
                kiste: r.text("kiste"),
                eingelegt: used.get(&id).cloned(),
            }
        })
        .collect();
    let receipts: Vec<Suggestion> = all
        .iter()
        .filter(|s| s.art == "zugang" && names_deposit(s.grund.as_deref().unwrap_or("")))
        .filter(|s| match (projekt_id, s.projekt_id) {
            (None, _) => true,
            // the movement's project decides; the reason only without one
            (Some(p), Some(q)) => p == q,
            (Some(p), None) => names_project(s.grund.as_deref().unwrap_or(""), p),
        })
        .cloned()
        .collect();
    let part = |s: &Suggestion| (s.bauteilvariante_id, s.bauteil_id);
    let mut out: Vec<Suggestion> = all
        .iter()
        .filter(|s| s.art == "abgang" && !receipts.iter().any(|r| part(r) == part(s)))
        .cloned()
        .chain(receipts.iter().cloned())
        .collect();
    out.sort_by(|a, b| (b.datum.as_deref(), b.bewegung_id).cmp(&(a.datum.as_deref(), a.bewegung_id)));
    out.truncate(500);
    Ok(out)
}

#[cfg(test)]
#[path = "ownreceipt_tests.rs"]
pub(crate) mod tests;
