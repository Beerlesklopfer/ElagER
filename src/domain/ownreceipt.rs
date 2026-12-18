// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Own receipts and contributions in kind (v37, `docs/BUCHHALTUNG.md`,
//! Eingangsbelege): two kinds of incoming documents ElageR writes itself.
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
}

fn trimmed(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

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
            bezeichnung: name.chars().take(250).collect(),
            menge,
            einzelpreis,
            gesamt: einvoice::round2(menge * einzelpreis),
            bauteilvariante_id: l.bauteilvariante_id,
            verkaeufer: trimmed(&l.verkaeufer).map(|v| v.chars().take(150).collect()),
            kaufdatum: l.kaufdatum,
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
        return Err(conflict("Eigen- und Einlagebelege brauchen die ElageR-Erweiterung v37: ElageR einmal mit beschreibbarer Datenbank starten"));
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
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(invalid(format!("Höchstens {MAX_ATTACHMENTS} Anhänge")));
    }
    if attachments.iter().map(|a| a.bytes.len()).sum::<usize>() > MAX_TOTAL {
        return Err(invalid(format!("Anhänge zusammen höchstens {} MB", MAX_TOTAL >> 20)));
    }
    for a in &attachments {
        if a.bytes.is_empty() {
            return Err(invalid(format!("Anhang {} ist leer", a.name)));
        }
        if a.bytes.len() > MAX_FILE {
            return Err(invalid(format!("Anhang {} ist zu groß (höchstens {} MB)", a.name, MAX_FILE >> 20)));
        }
    }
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
        (false, Some(g)) => format!("Eigenbeleg: {g}"),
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
        "buchungsfall": incoming::EXPENSE_CASES.iter().find(|c| c.0 == case).map(|c| c.1.to_string()).unwrap_or_else(|| case.clone()),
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
}

/// Lines for a contribution from stock movements: receipts whose reason
/// names a contribution („Einlage“) – with `projekt_id` only those of that
/// project (its `Projekt_ID` or „Projekt <id>“ in the reason) – and the
/// withdrawals for that project. Newest first, at most 500.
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
    let mut params = Vec::new();
    let mut sql = format!("{base} WHERE w.PMMenge > 0 AND LOWER(COALESCE(w.Grund, '')) LIKE '%einlage%'");
    if let Some(p) = projekt_id {
        sql.push_str(" AND (w.Projekt_ID = ? OR LOWER(COALESCE(w.Grund, '')) LIKE ?)");
        params.push(Value::Int(p));
        params.push(Value::Text(format!("%projekt {p}%")));
        sql.push_str(&format!(" UNION ALL {base} WHERE w.PMMenge < 0 AND w.Projekt_ID = ?"));
        params.push(Value::Int(p));
    }
    let rows = db.query(&format!("SELECT * FROM ({sql}) s ORDER BY Datum DESC, ID DESC LIMIT 500"), &params).await?;
    let dec = |f: Option<f64>| f.and_then(Decimal::from_f64).map(|d| d.round_dp(4).normalize());
    Ok(rows
        .iter()
        .map(|r| {
            let pm = r.float("pmmenge").unwrap_or(0.0);
            let name = [r.text("bauteil"), r.text("variante")].into_iter().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            Suggestion {
                bewegung_id: r.int("id").unwrap_or_default(),
                art: if pm > 0.0 { "zugang" } else { "abgang" },
                datum: r.text("datum").map(|d| d.chars().take(10).collect()),
                bauteil_id: r.int("bauteil_id"),
                bauteilvariante_id: r.int("bauteilvariante_id"),
                bezeichnung: if name.is_empty() { format!("Bewegung {}", r.int("id").unwrap_or_default()) } else { name },
                menge: dec(Some(pm.abs())).unwrap_or_default(),
                epreis: dec(r.float("epreis")).filter(|d| *d > Decimal::ZERO),
                grund: r.text("grund").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                projekt_id: r.int("projekt_id").filter(|p| *p > 0),
                kiste: r.text("kiste"),
            }
        })
        .collect())
}

#[cfg(test)]
#[path = "ownreceipt_tests.rs"]
pub(crate) mod tests;
