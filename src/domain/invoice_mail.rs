// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Sending an issued invoice by e-mail, and the payment reminder
//! (`docs/ANGEBOT-RECHNUNG.md`, "Rechnung versenden"). The SMTP part is the
//! generic `crate::mail`; this module knows invoices.
//!
//! * Only issued documents (status ≠ Entwurf) are sent; the attachment is
//!   always the stored PDF/A-3 (`invoice::pdf`, SHA-256 checked against the
//!   hash recorded at issue), file name `<Nummer>.pdf`. A cancelled invoice
//!   is not sent again (its cancellation invoice is).
//! * Payment reminder (`Erinnerung`): only for an issued, unpaid invoice
//!   (kind Rechnung) whose due date has passed. No fees, no dunning levels.
//! * Recipients: the e-mail addresses of the invoice's address by purpose
//!   (`address_emails`: invoices rechnung → allgemein, reminders mahnung →
//!   rechnung → allgemein), else `adr.EMail`; editable. BCC to the company's own e-mail
//!   (`elager_firma.Email`) on request: in the envelope only.
//! * Subject and text: the templates of the company version valid today
//!   (`elager_firma.Mail_*`, empty: [`DEFAULT_SUBJECT_INVOICE`] …) with
//!   placeholders ([`PLACEHOLDERS`], `{{name}}`; the older `{name}` still
//!   works); editable before sending. `{{anrede}}`
//!   comes from the contact person of the first recipient ([`salutation`]).
//! * Every attempt that reached the attachment or the SMTP server is logged in
//!   `elager_rechnung_versand` (also failures, with the error); the invoice
//!   row itself is never changed (issued invoices are locked, GoBD).
//! * Sending again (same kind already sent successfully) needs `erneut`.

use super::invoice::{self, Invoice};
use super::{conflict, invalid, Actor};
use crate::db::{crud, Db, RowExt, Value};
use crate::mail;
use anyhow::Result;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

pub const TABLE: &str = "elager_rechnung_versand";

/// What is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Kind {
    /// the invoice (or cancellation invoice) itself
    #[default]
    Rechnung,
    /// payment reminder for an overdue invoice
    Erinnerung,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Rechnung => "Rechnung",
            Kind::Erinnerung => "Erinnerung",
        }
    }

    pub fn parse(s: &str) -> Result<Kind> {
        match s.trim().to_lowercase().as_str() {
            "" | "rechnung" => Ok(Kind::Rechnung),
            "erinnerung" | "zahlungserinnerung" => Ok(Kind::Erinnerung),
            o => Err(invalid(format!("Unbekannte Versandart {o} (Rechnung, Erinnerung)"))),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Rechnung => "Rechnung",
            Kind::Erinnerung => "Zahlungserinnerung",
        }
    }
}

// ---------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------

/// Placeholders of the templates (in braces), with what they stand for.
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("anrede", "nur im Text: Anrede des ersten Empfängers, z. B. „Sehr geehrte Frau Muster,“ (ohne Ansprechpartner: „Sehr geehrte Damen und Herren,“)"),
    ("nummer", "Rechnungsnummer"),
    ("art", "Rechnung bzw. Stornorechnung"),
    ("datum", "Rechnungsdatum"),
    ("faellig", "Fälligkeitsdatum"),
    ("betrag", "Gesamtbetrag (brutto)"),
    ("kunde", "Name des Kunden"),
    ("kundennummer", "Kundennummer"),
    ("projekt", "Projekt"),
    ("firma", "eigener Firmenname"),
    ("bezug", "stornierte Rechnung (bei Stornorechnungen)"),
    ("sachbearbeiter", "Name des Sachbearbeiters (angemeldeter Benutzer, Anzeigename)"),
    ("sachbearbeiter_funktion", "Funktion des Sachbearbeiters"),
    ("sachbearbeiter_telefon", "Telefon des Sachbearbeiters"),
    ("sachbearbeiter_email", "E-Mail des Sachbearbeiters"),
];

pub const DEFAULT_SUBJECT_INVOICE: &str = "{{art}} {{nummer}}";
pub const DEFAULT_TEXT_INVOICE: &str = "{{anrede}}\n\nanbei erhalten Sie unsere Rechnung {{nummer}} vom {{datum}} über {{betrag}}. \
Bitte überweisen Sie den Betrag bis zum {{faellig}}.\n\nVielen Dank für Ihren Auftrag.\n\nMit freundlichen Grüßen\n{{firma}}";
/// A cancellation invoice without own template text.
pub const DEFAULT_TEXT_STORNO: &str =
    "{{anrede}}\n\nanbei erhalten Sie unsere Stornorechnung {{nummer}} vom {{datum}} zur Rechnung {{bezug}}.\n\nMit freundlichen Grüßen\n{{firma}}";
pub const DEFAULT_SUBJECT_REMINDER: &str = "Zahlungserinnerung zur Rechnung {{nummer}}";
pub const DEFAULT_TEXT_REMINDER: &str = "{{anrede}}\n\nsicher ist es Ihrer Aufmerksamkeit entgangen: Unsere Rechnung {{nummer}} vom {{datum}} \
über {{betrag}} war am {{faellig}} fällig. Bis heute konnten wir keinen Zahlungseingang feststellen.\n\nBitte überweisen Sie den offenen Betrag \
in den nächsten Tagen. Sollten Sie inzwischen bezahlt haben, betrachten Sie diese Nachricht bitte als gegenstandslos.\n\n\
Die Rechnung finden Sie noch einmal im Anhang.\n\nMit freundlichen Grüßen\n{{firma}}";

/// The company's own templates (None or empty: the default).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Templates {
    pub betreff_rechnung: Option<String>,
    pub text_rechnung: Option<String>,
    pub betreff_erinnerung: Option<String>,
    pub text_erinnerung: Option<String>,
}

impl Templates {
    pub fn of(c: &super::sales_company::Company) -> Templates {
        Templates {
            betreff_rechnung: c.mail_betreff_rechnung.clone(),
            text_rechnung: c.mail_text_rechnung.clone(),
            betreff_erinnerung: c.mail_betreff_erinnerung.clone(),
            text_erinnerung: c.mail_text_erinnerung.clone(),
        }
    }

    /// Subject and text template for `kind` (`storno`: a cancellation
    /// invoice, its default text names the cancelled invoice).
    pub fn pick(&self, kind: Kind, storno: bool) -> (String, String) {
        let own = |o: &Option<String>| o.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        match kind {
            Kind::Rechnung => (
                own(&self.betreff_rechnung).unwrap_or_else(|| DEFAULT_SUBJECT_INVOICE.into()),
                own(&self.text_rechnung).unwrap_or_else(|| if storno { DEFAULT_TEXT_STORNO } else { DEFAULT_TEXT_INVOICE }.into()),
            ),
            Kind::Erinnerung => (
                own(&self.betreff_erinnerung).unwrap_or_else(|| DEFAULT_SUBJECT_REMINDER.into()),
                own(&self.text_erinnerung).unwrap_or_else(|| DEFAULT_TEXT_REMINDER.into()),
            ),
        }
    }
}

/// The defaults, for the GUI (shown greyed where a template is empty).
pub fn defaults() -> serde_json::Value {
    serde_json::json!({
        "mail_betreff_rechnung": DEFAULT_SUBJECT_INVOICE,
        "mail_text_rechnung": DEFAULT_TEXT_INVOICE,
        "mail_betreff_erinnerung": DEFAULT_SUBJECT_REMINDER,
        "mail_text_erinnerung": DEFAULT_TEXT_REMINDER,
        "platzhalter": PLACEHOLDERS.iter().map(|(k, v)| serde_json::json!({"name": format!("{{{{{k}}}}}"), "bedeutung": v})).collect::<Vec<_>>(),
    })
}

/// Salutation without a contact person.
pub const SALUTATION_DEFAULT: &str = "Sehr geehrte Damen und Herren,";

/// The salutation `{{anrede}}` of a contact person (`anrede`: frau | herr |
/// neutral | None; `du`: informal):
/// * du: „Hallo {vorname},“ (no first name: the last name)
/// * frau/herr with last name: „Sehr geehrte Frau {nachname},“ / „Sehr geehrter Herr {nachname},“
/// * otherwise with a name: „Guten Tag {vorname} {nachname},“
/// * no name: „Sehr geehrte Damen und Herren,“
pub fn salutation(anrede: Option<&str>, vorname: Option<&str>, nachname: Option<&str>, du: bool) -> String {
    let clean = |s: Option<&str>| s.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty());
    let (vor, nach) = (clean(vorname), clean(nachname));
    if du {
        if let Some(n) = vor.as_ref().or(nach.as_ref()) {
            return format!("Hallo {n},");
        }
        return SALUTATION_DEFAULT.into();
    }
    let a = anrede.map(|a| a.trim().to_lowercase());
    match (a.as_deref(), &nach) {
        (Some("frau"), Some(n)) => format!("Sehr geehrte Frau {n},"),
        (Some("herr"), Some(n)) => format!("Sehr geehrter Herr {n},"),
        _ => {
            let name = [vor, nach].into_iter().flatten().collect::<Vec<_>>().join(" ");
            match name.is_empty() {
                true => SALUTATION_DEFAULT.into(),
                false => format!("Guten Tag {name},"),
            }
        }
    }
}

/// The salutation of e-mail row `row` (None: no contact data).
pub fn salutation_of(row: Option<&super::address_emails::AdrEmail>) -> String {
    match row {
        Some(r) => salutation(r.anrede.as_deref(), r.vorname.as_deref(), r.nachname.as_deref(), r.du),
        None => SALUTATION_DEFAULT.into(),
    }
}

/// German date `15.12.2026`.
fn de_date(d: Option<NaiveDate>) -> String {
    d.map(|d| d.format("%d.%m.%Y").to_string()).unwrap_or_default()
}

/// German amount `1.234,50 €` (other currencies by code).
pub fn de_amount(d: Decimal, currency: &str) -> String {
    let r = d.round_dp(2);
    let neg = r.is_sign_negative() && !r.is_zero();
    let s = format!("{:.2}", r.abs());
    let (int, frac) = s.split_once('.').unwrap_or((&s, "00"));
    let mut grouped = String::new();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(ch);
    }
    let cur = match currency.trim() {
        "" | "EUR" => "€".to_string(),
        c => c.to_string(),
    };
    format!("{}{grouped},{frac} {cur}", if neg { "-" } else { "" })
}

/// The placeholder values of an invoice (`anrede`: see [`salutation`]).
pub fn values(inv: &Invoice, firma: &str, anrede: &str) -> Vec<(&'static str, String)> {
    let betrag = inv.summe_brutto.unwrap_or(inv.summen.brutto);
    vec![
        ("anrede", anrede.to_string()),
        ("nummer", inv.nummer.clone().unwrap_or_default()),
        ("art", if inv.art == "Storno" { "Stornorechnung".into() } else { "Rechnung".into() }),
        ("datum", de_date(inv.datum)),
        ("faellig", de_date(inv.faellig)),
        ("betrag", de_amount(betrag, &inv.waehrung)),
        ("kunde", inv.kunde.name.clone()),
        ("kundennummer", inv.kunde_nr.clone().unwrap_or_default()),
        ("projekt", inv.projekt_name.clone().unwrap_or_default()),
        ("firma", firma.to_string()),
        ("bezug", inv.bezug_nummer.clone().unwrap_or_default()),
    ]
}

/// Fills placeholders in one pass: `{{name}}` (spaces inside the braces
/// allowed, `{{ name }}`) and the older single-brace `{name}` of templates
/// stored before. Unknown placeholders and lone braces stay as written;
/// inserted values are never expanded again.
pub fn render(template: &str, values: &[(&str, String)]) -> String {
    let get = |name: &str| values.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str());
    let mut out = String::with_capacity(template.len() + 64);
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        // {{name}}
        if let Some(inner) = after.strip_prefix('{') {
            if let Some((v, j)) = inner.find("}}").and_then(|j| get(inner[..j].trim()).map(|v| (v, j))) {
                out.push_str(v);
                rest = &inner[j + 2..];
                continue;
            }
        }
        // {name}
        if let Some((v, j)) = after.find('}').and_then(|j| get(&after[..j]).map(|v| (v, j))) {
            out.push_str(v);
            rest = &after[j + 1..];
            continue;
        }
        out.push('{');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Fills the subject: like [`render`], but `{{anrede}}` belongs to the text
/// only: in the subject (a header) it becomes empty and the spaces around
/// it are collapsed. So does every value of several lines (a list such as
/// the lines of a purchase order).
pub fn render_subject(template: &str, values: &[(&str, String)]) -> String {
    const MARK: &str = "\u{1}";
    let v: Vec<(&str, String)> = values
        .iter()
        .map(|(k, val)| match *k == "anrede" || val.contains(['\n', '\r']) {
            true => (*k, MARK.to_string()),
            false => (*k, val.clone()),
        })
        .chain(std::iter::once(("anrede", MARK.to_string())))
        .collect();
    let s = render(template, &v);
    match s.contains(MARK) {
        true => s.replace(MARK, " ").split_whitespace().collect::<Vec<_>>().join(" "),
        false => s,
    }
}

// ---------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------

/// Why `inv` cannot be sent as `kind` today (None: it can).
pub fn refusal(inv: &Invoice, kind: Kind, today: NaiveDate) -> Option<String> {
    if inv.status == invoice::DRAFT {
        return Some("Ein Entwurf kann nicht versendet werden: erst ausstellen".into());
    }
    match kind {
        Kind::Rechnung if inv.status == invoice::CANCELLED => {
            Some("Die Rechnung ist storniert und wird nicht mehr versendet; die Stornorechnung versenden".into())
        }
        Kind::Rechnung => None,
        Kind::Erinnerung if inv.art != "Rechnung" => Some("Zahlungserinnerungen gibt es nur für Rechnungen, nicht für Storno- oder Gutschriften".into()),
        Kind::Erinnerung if inv.status == invoice::PAID => Some("Die Rechnung ist bezahlt: keine Zahlungserinnerung".into()),
        Kind::Erinnerung if inv.status == invoice::CANCELLED => Some("Die Rechnung ist storniert: keine Zahlungserinnerung".into()),
        Kind::Erinnerung if inv.status != invoice::ISSUED => Some(format!("Rechnung im Status {}: keine Zahlungserinnerung", inv.status)),
        Kind::Erinnerung => match inv.faellig {
            None => Some("Die Rechnung hat kein Fälligkeitsdatum: keine Zahlungserinnerung".into()),
            Some(f) if f >= today => Some(format!("Die Rechnung ist erst am {} fällig: Zahlungserinnerung erst danach", de_date(Some(f)))),
            Some(_) => None,
        },
    }
}

/// A payment reminder is possible for `inv` today.
pub fn reminder_possible(inv: &Invoice, today: NaiveDate) -> bool {
    refusal(inv, Kind::Erinnerung, today).is_none()
}

// ---------------------------------------------------------------------------
// Send log
// ---------------------------------------------------------------------------

/// One entry of the send log.
#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub id: i64,
    pub art: String,
    pub zeit: Option<String>,
    pub an: String,
    pub bcc: Option<String>,
    pub absender: Option<String>,
    pub betreff: Option<String>,
    pub message_id: Option<String>,
    pub benutzer: Option<String>,
    /// the mail account that sent (short name, v45; None: `[Mail]` of the ini or older)
    pub konto: Option<String>,
    pub ok: bool,
    pub fehler: Option<String>,
}

/// The send log exists (DDL v25).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE)
}

/// Send log of invoice `id`, newest first (empty before v25).
pub async fn log(db: &Db, id: i64) -> Result<Vec<LogEntry>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let konto = if db.schema().await.has_col(TABLE, "konto") { ", Konto" } else { "" };
    let rows = db
        .query(
            &format!("SELECT ID, Art, Zeit, An, Bcc, Absender, Betreff, Message_ID, Benutzer, Ok, Fehler{konto} FROM {TABLE} WHERE Rechnung_ID = ? ORDER BY Zeit DESC, ID DESC"),
            &[Value::Int(id)],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            LogEntry {
                id: r.int("id").unwrap_or_default(),
                art: t("art").unwrap_or_default(),
                zeit: t("zeit"),
                an: t("an").unwrap_or_default(),
                bcc: t("bcc"),
                absender: t("absender"),
                betreff: t("betreff"),
                message_id: t("message_id"),
                benutzer: t("benutzer"),
                konto: t("konto"),
                ok: r.int("ok").unwrap_or(0) != 0,
                fehler: t("fehler"),
            }
        })
        .collect())
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// What one attempt writes into the log.
struct Attempt<'a> {
    kind: Kind,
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
    let mut d = crud::Data::new();
    d.insert("rechnung_id".into(), Value::Int(id));
    d.insert("art".into(), Value::Text(a.kind.as_str().into()));
    d.insert("zeit".into(), Value::DateTime(crate::db::value::now()));
    d.insert("an".into(), Value::Text(cut(a.an, 500)));
    d.insert("bcc".into(), opt(a.bcc, 250));
    d.insert("absender".into(), Value::Text(cut(a.absender, 250)));
    d.insert("betreff".into(), Value::Text(cut(a.betreff, 255)));
    d.insert("message_id".into(), opt(a.message_id, 255));
    d.insert("benutzer".into(), Value::Text(cut(&actor.user, 100)));
    d.insert("ok".into(), Value::Int(a.fehler.is_none() as i64));
    d.insert("fehler".into(), opt(a.fehler, 4000));
    if tx.schema.has_col(TABLE, "konto") {
        d.insert("konto".into(), opt(a.konto, 32));
    }
    let n = crud::insert(&mut tx, TABLE, &d).await?;
    tx.commit().await?;
    Ok(n)
}

// ---------------------------------------------------------------------------
// Prepare and send
// ---------------------------------------------------------------------------

/// The send dialog prefilled: recipient, BCC, subject and text from the
/// template, attachment name, mail status and the log so far.
#[derive(Debug, Clone, Serialize)]
pub struct Prepared {
    pub rechnung_id: i64,
    pub nummer: Option<String>,
    pub art: Kind,
    /// recipient(s); empty: the address has none
    pub an: String,
    /// where `an` came from: a purpose (`rechnung`, `mahnung`, `allgemein`), `adresse` (adr.EMail), empty
    pub an_quelle: String,
    /// the company's e-mail for BCC (None: not set)
    pub bcc: Option<String>,
    pub betreff: String,
    pub text: String,
    pub anhang: String,
    pub mail: mail::Status,
    pub versand: Vec<LogEntry>,
    /// the mail stored as draft (`doc_drafts`, v36)
    pub entwuerfe: Vec<super::doc_drafts::Entry>,
    /// a successful send of the same kind exists: sending again needs `erneut`
    pub schon_versendet: bool,
    pub erinnerung_moeglich: bool,
    /// the clerk the mail names (stored at the invoice, else the user who sends)
    pub sachbearbeiter: Option<super::clerk::Clerk>,
}

/// Recipients of `kind` to address `adr` (see `address_emails::resolve_rows`).
pub async fn recipients(db: &Db, adr: Option<i64>, kind: Kind) -> Result<super::address_emails::Resolved> {
    let order = match kind {
        Kind::Rechnung => super::address_emails::FOR_INVOICE,
        Kind::Erinnerung => super::address_emails::FOR_REMINDER,
    };
    super::address_emails::resolve_rows(db, adr, order).await
}

/// Company name, e-mail and templates of the version valid today.
async fn company_now(db: &Db) -> Result<(String, Option<String>, Templates)> {
    Ok(match super::sales_company::valid_on(db, super::today()).await? {
        Some(c) => (c.name.clone().unwrap_or_default(), c.email.clone(), Templates::of(&c)),
        None => (String::new(), None, Templates::default()),
    })
}

/// Prefilled data of the send dialog; refused for drafts and where `kind` is
/// not possible (reminder before the due date …).
pub async fn prepare(db: &Db, status: mail::Status, actor: &Actor, id: i64, kind: Kind) -> Result<Prepared> {
    let inv = invoice::get(db, id).await?;
    let today = super::today();
    if let Some(why) = refusal(&inv, kind, today) {
        return Err(invalid(why));
    }
    let (firma, bcc, tpl) = company_now(db).await?;
    let r = recipients(db, inv.adr_id, kind).await?;
    let clerk = super::clerk::current(db, actor.person(), "rechnung", id).await?;
    let mut vals = values(&inv, &firma, &salutation_of(r.rows.first()));
    vals.extend(super::clerk::values(clerk.as_ref()));
    let (an, an_quelle) = (r.emails.join(", "), r.source);
    let (s, t) = tpl.pick(kind, inv.art == "Storno");
    let t = super::clerk::drop_empty_lines(&t, clerk.as_ref());
    // the footer of the organisation, visible and editable in the dialog
    let sig = super::mail_footer::rendered(db, clerk.as_ref()).await?;
    let versand = log(db, id).await?;
    Ok(Prepared {
        rechnung_id: id,
        nummer: inv.nummer.clone(),
        art: kind,
        an,
        an_quelle,
        // "BCC an mich": the sending account's address, else the company e-mail
        bcc: status.bcc.clone().or(bcc),
        betreff: render_subject(&s, &vals),
        text: super::mail_footer::append(&render(&t, &vals), sig.as_deref()),
        anhang: format!("{}.pdf", inv.nummer.clone().unwrap_or_default()),
        mail: status,
        schon_versendet: is_unlogged(db, id, kind) || versand.iter().any(|e| e.ok && e.art == kind.as_str()),
        versand,
        entwuerfe: super::doc_drafts::list(db, "rechnung", id).await?,
        erinnerung_moeglich: reminder_possible(&inv, today),
        sachbearbeiter: clerk,
    })
}

/// A send request (GUI dialog, MCP).
#[derive(Debug, Clone, Deserialize, Default)]
pub struct SendRequest {
    #[serde(default)]
    pub art: Kind,
    /// recipient(s), `,` or `;` separated; empty: the address's (see [`recipients`])
    #[serde(default)]
    pub an: Option<String>,
    /// blind copy to the company's own e-mail (default true)
    #[serde(default)]
    pub bcc: Option<bool>,
    /// empty: from the template
    #[serde(default)]
    pub betreff: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    /// required: the user checked recipient and text
    #[serde(default)]
    pub confirm: bool,
    /// required when the same kind was already sent successfully
    #[serde(default)]
    pub erneut: bool,
    /// store the mail as draft in the account's Drafts folder instead of
    /// sending it (no `confirm` needed, nothing logged as sent)
    #[serde(default)]
    pub entwurf: bool,
}

/// Result of a successful send.
#[derive(Debug, Clone, Serialize)]
pub struct Sent {
    pub ok: bool,
    pub art: Kind,
    pub message_id: String,
    pub an: String,
    pub bcc: Option<String>,
    pub anhang: String,
    /// 0 when the log row could not be written (see `warnung`)
    pub protokoll_id: i64,
    /// sent, but something went wrong afterwards (the log row is missing)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnung: Option<String>,
    /// stored as draft in this folder instead of sent (`entwurf`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entwurf_ordner: Option<String>,
}

/// Longest mail text accepted (characters).
pub const MAX_TEXT: usize = 20_000;

/// Sends that went out but whose log row could not be written (database, ID,
/// kind): treated like a logged send, so nothing goes out twice by accident.
static UNLOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn unlogged_key(db: &Db, id: i64, kind: Kind) -> String {
    format!("{}#{id}#{}", db.display_url, kind.as_str())
}

fn mark_unlogged(db: &Db, id: i64, kind: Kind) {
    let k = unlogged_key(db, id, kind);
    let mut v = UNLOGGED.lock().unwrap_or_else(|e| e.into_inner());
    if !v.contains(&k) {
        v.push(k);
    }
}

fn is_unlogged(db: &Db, id: i64, kind: Kind) -> bool {
    UNLOGGED.lock().unwrap_or_else(|e| e.into_inner()).contains(&unlogged_key(db, id, kind))
}

/// Invoices being sent right now (database and ID; one send per invoice at a time).
static SENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct SendingGuard(String);

impl SendingGuard {
    fn take(db: &Db, id: i64) -> Result<SendingGuard> {
        let key = format!("{}#{id}", db.display_url);
        let mut s = SENDING.lock().unwrap_or_else(|e| e.into_inner());
        if s.contains(&key) {
            return Err(conflict("Diese Rechnung wird gerade versendet: bitte warten"));
        }
        s.push(key.clone());
        Ok(SendingGuard(key))
    }
}

impl Drop for SendingGuard {
    fn drop(&mut self) {
        SENDING.lock().unwrap_or_else(|e| e.into_inner()).retain(|k| *k != self.0);
    }
}

/// Two notes for the sender in one (either may be missing).
pub(super) fn join_notes(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    }
}

/// The BCC of a document mail: with "BCC an mich" the sending account's own
/// address, else the company e-mail; the archive copy of a personal mailbox
/// (`cfg.bcc_archive`: the company's address) always, also without the tick –
/// the business keeps every document mail sent from a personal mailbox.
pub(super) fn document_bcc(cfg: &mail::Config, want: bool, own_mail: Option<String>) -> Result<Vec<lettre::message::Mailbox>> {
    if cfg.bcc_archive {
        return Ok(cfg.bcc.iter().cloned().collect());
    }
    if !want {
        return Ok(Vec::new());
    }
    match &cfg.bcc {
        Some(m) => Ok(vec![m.clone()]),
        None => {
            let e = own_mail.ok_or_else(|| invalid("BCC an mich: unter Einstellungen → Betrieb ist keine E-Mail-Adresse eingetragen"))?;
            mail::mailboxes(&e).map_err(|e| invalid(format!("E-Mail des Betriebs: {e}")))
        }
    }
}

/// Sends invoice `id` (or its payment reminder) by e-mail with the stored PDF.
/// `cfg`: the mail settings (an error when mail is not set up).
pub async fn send(db: &Db, store: &invoice::Store, cfg: Result<mail::Config>, actor: &Actor, id: i64, req: &SendRequest) -> Result<Sent> {
    // a draft is checked later, in the mail app, before it is sent
    if !req.confirm && !req.entwurf {
        return Err(invalid("Versand braucht die ausdrückliche Bestätigung (confirm: true): Empfänger und Text vorher prüfen"));
    }
    if !available(&*db.schema().await) {
        return Err(invalid("Rechnungsversand braucht die ElageR-Erweiterung v25 (ElageR einmal mit beschreibbarer Datenbank starten)"));
    }
    let kind = req.art;
    let inv = invoice::get(db, id).await?;
    if let Some(why) = refusal(&inv, kind, super::today()) {
        return Err(invalid(why));
    }
    let mut cfg = cfg.map_err(|e| invalid(e.to_string()))?;
    let _guard = SendingGuard::take(db, id)?;
    let before = log(db, id).await?;
    if is_unlogged(db, id, kind) && !req.erneut && !req.entwurf {
        return Err(conflict(format!(
            "{} {} wurde in dieser Sitzung schon versendet (ohne Protokollzeile): erneut senden nur nach Rückfrage (erneut: true)",
            kind.label(),
            inv.nummer.clone().unwrap_or_default()
        )));
    }
    if let Some(prev) = before.iter().find(|e| e.ok && e.art == kind.as_str()) {
        if !req.erneut && !req.entwurf {
            return Err(conflict(format!(
                "{} {} wurde schon am {} an {} versendet: erneut senden nur nach Rückfrage (erneut: true)",
                kind.label(),
                inv.nummer.clone().unwrap_or_default(),
                prev.zeit.clone().unwrap_or_default(),
                prev.an
            )));
        }
    }
    // recipients; {{anrede}} from the contact of the first one
    let resolved = recipients(db, inv.adr_id, kind).await?;
    let given = req.an.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let an_text = match given {
        Some(a) => a.to_string(),
        None => resolved.emails.join(", "),
    };
    let to = mail::mailboxes(&an_text).map_err(|e| invalid(format!("Empfänger: {e}")))?;
    if to.is_empty() {
        return Err(invalid("Kein Empfänger: E-Mail-Adresse eintragen (bei der Adresse unter E-Mail-Adressen oder im Dialog)"));
    }
    let anrede = match given {
        None => salutation_of(resolved.rows.first()),
        Some(_) => salutation_of(resolved.first_contact(&to[0].email.to_string())),
    };
    let an_text = to.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", ");
    let (firma, own_mail, tpl) = company_now(db).await?;
    let bcc = document_bcc(&cfg, req.bcc.unwrap_or(true), own_mail)?;
    let bcc_text = (!bcc.is_empty()).then(|| bcc.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", "));
    // the clerk stored when the invoice was issued (its PDF and XML name
    // them); an invoice without one (issued before v45 or by a user without a
    // profile) names the sender in this mail only, nothing is stored
    let clerk = super::clerk::current(db, actor.person(), "rechnung", id).await?;
    // the clerk's address only if it passes the profile rule (else a note)
    let (reply, reply_note) = super::clerk::checked_reply_to(db, clerk.as_ref(), &cfg.sender).await?;
    if reply.is_some() {
        cfg.reply_to = reply;
    }
    let mut vals = values(&inv, &firma, &anrede);
    vals.extend(super::clerk::values(clerk.as_ref()));
    let (st, tt) = tpl.pick(kind, inv.art == "Storno");
    let tt = super::clerk::drop_empty_lines(&tt, clerk.as_ref());
    let footer = super::mail_footer::rendered(db, clerk.as_ref()).await?;
    // not given: from the template; given but empty: refused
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
    // the stored PDF, hash checked; a missing hash or a changed file is logged
    let pdf = match inv.sha256.as_deref().filter(|s| !s.trim().is_empty()) {
        None => Err(conflict("Für diese Rechnung ist kein SHA-256 gespeichert: das PDF lässt sich nicht prüfen und wird nicht versendet")),
        Some(_) => invoice::pdf(db, store, id).await,
    };
    let (name, bytes) = match pdf {
        Ok(p) => p,
        Err(e) if req.entwurf => return Err(e),
        Err(e) => {
            let msg = e.to_string();
            let a = Attempt { kind, an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: None, fehler: Some(&msg), konto: cfg.konto.as_deref() };
            if let Err(le) = write_log(db, actor, id, &a).await {
                tracing::error!("Versandprotokoll zu Rechnung #{id} nicht geschrieben: {le}");
            }
            return Err(e);
        }
    };
    let out = mail::Outgoing {
        to,
        bcc,
        subject: betreff.clone(),
        body: text,
        attachments: vec![mail::Attachment { name: name.clone(), content_type: "application/pdf".into(), bytes }],
    };
    if req.entwurf {
        let info = super::doc_drafts::Info { an: an_text.clone(), bcc: bcc_text.clone(), absender, betreff, ..Default::default() };
        let d = super::doc_drafts::store(db, &cfg, actor, "rechnung", id, Some(kind.as_str()), &out, &info).await?;
        return Ok(Sent { ok: true, art: kind, message_id: d.message_id, an: an_text, bcc: bcc_text, anhang: name, protokoll_id: 0, warnung: reply_note, entwurf_ordner: Some(d.ordner) });
    }
    match mail::send_message(&cfg, &out).await {
        Ok((mid, copy)) => {
            // logged before the database row: the server log keeps the send even if the row fails
            tracing::info!("{} {} per E-Mail an {} versendet von {} ({mid})", kind.label(), inv.nummer.clone().unwrap_or_default(), an_text, actor.user);
            let a = Attempt { kind, an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: Some(&mid), fehler: None, konto: cfg.konto.as_deref() };
            let (log_id, warnung) = match write_log(db, actor, id, &a).await {
                Ok(l) => (l, None),
                Err(e) => {
                    tracing::error!("Versandprotokoll zu Rechnung #{id} ({mid}) nicht geschrieben: {e}");
                    mark_unlogged(db, id, kind);
                    (0, Some(format!("Die E-Mail wurde versendet (Message-ID {mid}), das Versandprotokoll ließ sich aber nicht schreiben: {e}")))
                }
            };
            // the copy into the account's IMAP folder Gesendet: after the log, in the background
            // and into the project's mail folder (`crate::projectmail`)
            if let Some(c) = copy {
                c.spawn_for(inv.projekt_id.into_iter().collect(), "rechnung", id);
            }
            Ok(Sent { ok: true, art: kind, message_id: mid, an: an_text, bcc: bcc_text, anhang: name, protokoll_id: log_id, warnung: join_notes(warnung, reply_note), entwurf_ordner: None })
        }
        Err(e) => {
            let msg = e.to_string();
            let a = Attempt { kind, an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: None, fehler: Some(&msg), konto: cfg.konto.as_deref() };
            if let Err(le) = write_log(db, actor, id, &a).await {
                tracing::error!("Versandprotokoll zu Rechnung #{id} nicht geschrieben: {le}");
            }
            Err(conflict(msg))
        }
    }
}

/// The mail app sent the stored draft `r` of an invoice: its send log gets
/// the row the dialog would have written. Returns the project (for the copy
/// into its mail folder) and warnings.
pub async fn log_from_draft(db: &Db, actor: &Actor, r: &super::doc_drafts::Row, sent: &super::doc_drafts::SentInfo) -> Result<(Vec<i64>, Vec<String>)> {
    let kind = Kind::parse(r.art.as_deref().unwrap_or(""))?;
    let inv = invoice::get(db, r.beleg_id).await?;
    let a = Attempt { kind, an: &sent.an, bcc: sent.bcc.as_deref(), absender: &sent.absender, betreff: &sent.betreff, message_id: Some(&sent.message_id), fehler: None, konto: sent.konto.as_deref() };
    tracing::info!("{} {} aus der Mail-App versendet ({}) von {}", kind.label(), inv.nummer.clone().unwrap_or_default(), sent.message_id, actor.user);
    let mut warn = Vec::new();
    if let Err(e) = write_log(db, actor, r.beleg_id, &a).await {
        tracing::error!("Versandprotokoll zu Rechnung #{} ({}) nicht geschrieben: {e}", r.beleg_id, sent.message_id);
        mark_unlogged(db, r.beleg_id, kind);
        warn.push(format!("Versendet, das Versandprotokoll der Rechnung ließ sich aber nicht schreiben: {e}"));
    }
    Ok((inv.projekt_id.into_iter().collect(), warn))
}

/// Per invoice: successful sends and the time of the last one (list view).
pub async fn summary(db: &Db) -> Result<std::collections::HashMap<i64, (i64, Option<String>)>> {
    let mut m = std::collections::HashMap::new();
    if !available(&*db.schema().await) {
        return Ok(m);
    }
    for r in db.query(&format!("SELECT Rechnung_ID AS id, COUNT(*) AS n, MAX(Zeit) AS zuletzt FROM {TABLE} WHERE Ok = 1 GROUP BY Rechnung_ID"), &[]).await? {
        if let Some(id) = r.int("id") {
            m.insert(id, (r.int("n").unwrap_or(0), r.text("zuletzt")));
        }
    }
    Ok(m)
}

#[cfg(test)]
#[path = "invoice_mail_tests.rs"]
mod tests;
