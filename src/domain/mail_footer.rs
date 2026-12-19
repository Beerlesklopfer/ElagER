// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The mail footer of the organisation (extension v45, `elager_mail_vorlage`
//! row `fusszeile`; Einstellungen → Mail, changed only with the right
//! „Benutzer“). It replaces the signature per mail account (v36).
//!
//! * One template for every outgoing mail, whichever account sends it:
//!   document mails (invoice, reminder, offer, purchase order), the drafts
//!   of the send dialogs and the mails of the mail app (new, reply,
//!   forward). It stands below the separator line `-- `.
//! * Placeholders ([`placeholders`]): the company valid today (Einstellungen
//!   → Betrieb, `signature::PLACEHOLDERS`), `{{kleinunternehmer}}` (the
//!   § 19 UStG note when the company is a small business) and the clerk
//!   (`clerk::PLACEHOLDERS`: the document's clerk, in the mail app the
//!   logged-in user). A line whose placeholders all stay empty is left out;
//!   blank lines do not pile up.
//! * No stored text: the default [`DEFAULT`] (clerk block and company part).
//!   `Aktiv` = 0 switches the footer off.
//! * The dialogs and the mail app show it in the text (visible, editable);
//!   when a mail is sent or stored as draft without it, [`ensure`] adds it –
//!   never twice (a text that already has it, or a separator line of its
//!   own, keeps what it has).

use super::clerk::Clerk;
use super::sales_company::Company;
use super::signature::{self, SEPARATOR};
use super::{conflict, invalid, Actor};
use crate::db::{crud, Db, RowExt, Value};
use anyhow::Result;
use serde::Serialize;

pub use crate::db::ddl_sender::{FOOTER as NAME, TEXTS as TABLE};

/// Longest footer template (characters).
pub const MAX: usize = 4000;

/// The footer without a stored template: the clerk, then the company.
pub const DEFAULT: &str = "{{sachbearbeiter}}\n{{sachbearbeiter_funktion}}\nTel. {{sachbearbeiter_telefon}}\n{{sachbearbeiter_email}}\n\n\
{{firma}}\n{{zusatz}}\n{{anschrift}}\nTel. {{telefon}}\n{{web}}\nSteuernummer {{steuernummer}}\nUSt-IdNr. {{ust_id}}\n{{kleinunternehmer}}";

/// The placeholder of the small business note.
const KLEINUNTERNEHMER: (&str, &str) = ("kleinunternehmer", "Hinweis „Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.“, nur als Kleinunternehmer");

/// All placeholders of the footer, with what they stand for.
pub fn placeholders() -> Vec<(&'static str, &'static str)> {
    let mut v: Vec<(&str, &str)> = super::clerk::PLACEHOLDERS.to_vec();
    v.extend_from_slice(signature::PLACEHOLDERS);
    v.push(KLEINUNTERNEHMER);
    v
}

/// The stored footer.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Footer {
    /// the template; None: [`DEFAULT`]
    pub text: Option<String>,
    /// false: no footer at all
    pub aktiv: bool,
    pub geaendert_von: Option<String>,
    pub geaendert_am: Option<String>,
}

impl Default for Footer {
    fn default() -> Footer {
        Footer { text: None, aktiv: true, geaendert_von: None, geaendert_am: None }
    }
}

impl Footer {
    /// The template in effect (None: switched off).
    pub fn template(&self) -> Option<&str> {
        match self.aktiv {
            true => Some(self.text.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(DEFAULT)),
            false => None,
        }
    }
}

/// The table exists (v45).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE)
}

/// The footer (the default before v45 or without a row).
pub async fn get(db: &Db) -> Result<Footer> {
    if !available(&*db.schema().await) {
        return Ok(Footer::default());
    }
    let r = db.query_one(&format!("SELECT Text, Aktiv, Geaendert_Von, AendDatum FROM {TABLE} WHERE Name = ?"), &[Value::Text(NAME.into())]).await?;
    Ok(match r {
        None => Footer::default(),
        Some(r) => Footer {
            text: r.text("text").map(|s| s.trim_end().replace("\r\n", "\n")).filter(|s| !s.trim().is_empty()),
            aktiv: r.int("aktiv").unwrap_or(1) != 0,
            geaendert_von: r.text("geaendert_von"),
            geaendert_am: r.text("aenddatum"),
        },
    })
}

/// Stores the footer (`text` None or empty: the default). The caller checks
/// the right (only „Benutzer“, see `api::mail_footer_save`).
pub async fn save(db: &Db, actor: &Actor, text: Option<&str>, aktiv: bool) -> Result<Footer> {
    if !available(&*db.schema().await) {
        return Err(invalid("Die Mail-Fußzeile braucht die ElageR-Erweiterung v45 (ElageR einmal mit beschreibbarer Datenbank starten)"));
    }
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet: die Fußzeile lässt sich nicht ändern"));
    }
    let text = text.map(|t| t.trim_end().replace("\r\n", "\n")).filter(|t| !t.trim().is_empty());
    if let Some(t) = &text {
        if t.chars().count() > MAX {
            return Err(invalid(format!("Fußzeile: höchstens {MAX} Zeichen")));
        }
        if t.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
            return Err(invalid("Fußzeile: keine Steuerzeichen"));
        }
    }
    let mut tx = db.begin(&actor.user).await?;
    let lock = tx.for_update();
    let row = tx.query_one(&format!("SELECT ID FROM {TABLE} WHERE Name = ?{lock}"), &[Value::Text(NAME.into())]).await?;
    let d = crate::data! {
        "name" => NAME, "text" => text.clone().map(Value::Text).unwrap_or(Value::Null), "aktiv" => aktiv as i64,
        "geaendert_von" => actor.user.chars().take(100).collect::<String>(),
    };
    match row.and_then(|r| r.int("id")) {
        Some(id) => {
            crud::update(&mut tx, TABLE, id, &d).await?;
        }
        None => {
            crud::insert(&mut tx, TABLE, &d).await?;
        }
    }
    tx.commit().await?;
    tracing::info!("Mail-Fußzeile geändert von {}", actor.user);
    get(db).await
}

/// The values of all placeholders: company `c`, clerk `k`.
pub fn values(c: Option<&Company>, k: Option<&Clerk>) -> Vec<(&'static str, String)> {
    let mut v = signature::values(c);
    let small = c.is_some_and(|c| c.kleinunternehmer);
    v.push(("kleinunternehmer", if small { super::sales_company::KLEINUNTERNEHMER_HINWEIS.to_string() } else { String::new() }));
    v.extend(super::clerk::values(k));
    v
}

/// Template `t` filled: lines whose placeholders all stay empty are left
/// out, runs of blank lines become one, none at the start or end. None:
/// nothing left.
pub fn render(t: &str, c: Option<&Company>, k: Option<&Clerk>) -> Option<String> {
    let vals = values(c, k);
    let mut out: Vec<String> = Vec::new();
    for l in t.replace("\r\n", "\n").split('\n') {
        let names = signature::placeholders_in(l);
        let empty = |n: &String| vals.iter().any(|(key, v)| key == n && v.is_empty());
        if !names.is_empty() && names.iter().all(empty) {
            continue;
        }
        let line = super::invoice_mail::render(l, &vals).trim_end().to_string();
        if line.trim().is_empty() && out.last().is_none_or(|p: &String| p.trim().is_empty()) {
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    let s = out.join("\n");
    (!s.trim().is_empty()).then_some(s)
}

/// The footer for a mail of clerk `k` today (company valid today); None:
/// switched off or empty.
pub async fn rendered(db: &Db, k: Option<&Clerk>) -> Result<Option<String>> {
    let f = get(db).await?;
    let Some(t) = f.template() else { return Ok(None) };
    let c = super::sales_company::valid_on(db, super::today()).await.ok().flatten();
    Ok(render(t, c.as_ref(), k))
}

/// `text` with the footer below the separator line (see `signature::append`).
pub fn append(text: &str, footer: Option<&str>) -> String {
    signature::append(text, footer)
}

/// Where the quoted original of a reply or forward starts (byte offset in
/// `norm`, `\n` line ends): a line `-------- … --------` (forward), a line
/// ending in `:` followed by a quoted line (`Am … schrieb …:`), or the first
/// quoted line (`>`). None: no quote.
fn quote_start(norm: &str) -> Option<usize> {
    let lines: Vec<&str> = norm.split('\n').collect();
    let mut pos = 0;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_end();
        let next_quoted = lines.get(i + 1).is_some_and(|n| n.starts_with('>'));
        if (t.starts_with("-------- ") && t.ends_with(" --------")) || t.starts_with('>') || (t.ends_with(':') && next_quoted) {
            return Some(pos);
        }
        pos += l.len() + 1;
    }
    None
}

/// The text as it is sent: unchanged when the own part (above a quoted
/// original) carries the footer already or a separator line of its own
/// (`-- ` or `--`: the user edited the footer in the dialog), else with the
/// footer added – at the end, or above the quoted original of a reply or
/// forward (a separator in the quote is someone else's and does not count).
pub fn ensure(text: &str, footer: Option<&str>) -> String {
    let Some(f) = footer.filter(|f| !f.trim().is_empty()) else { return text.to_string() };
    let norm = text.replace("\r\n", "\n");
    let (own, quote) = match quote_start(&norm) {
        Some(i) => norm.split_at(i),
        None => (norm.as_str(), ""),
    };
    if own.contains(&format!("{SEPARATOR}\n{f}")) || own.split('\n').any(|l| l.trim_end() == "--") {
        return text.to_string();
    }
    match quote.is_empty() {
        true => append(text, Some(f)),
        false => format!("{}\n\n{SEPARATOR}\n{f}\n\n{quote}", own.trim_end()),
    }
}

#[cfg(test)]
#[path = "mail_footer_tests.rs"]
mod tests;
