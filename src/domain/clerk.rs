// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The clerk (Sachbearbeiter) of a document: the logged-in user who
//! finalizes or sends an invoice, offer or purchase order (extension v45,
//! `db::ddl_sender`).
//!
//! * The clerk data live in the user account (`elager_benutzer.Anzeigename`,
//!   `.Email`, `.Telefon`, `.Funktion`; own profile or user administration).
//!   A user without a display name is no clerk: the document then names
//!   nobody (the login name is not printed).
//! * When the final PDF of a document is made (invoice issued, offer
//!   finalized: [`ensure_tx`]; purchase order: once its final PDF went out
//!   or was kept with a draft, never after a failed send: [`keep`]) the
//!   clerk is stored as a snapshot in `elager_beleg_bearbeiter`. A document
//!   finalized before v45 gets none stored: its PDF names nobody (its mails
//!   name the sender, see [`current`]). The snapshot is written once
//!   (append-only by trigger): a later change of the profile never changes
//!   what the document says.
//! * The clerk is the acting person (`Actor::person`): the logged-in user,
//!   for access without a login only the user of `[Mail] KiBenutzer`.
//! * The snapshot is printed in the PDF header ([`line`]: „Ihr
//!   Ansprechpartner: …“), goes into the seller contact of the e-invoice
//!   (BT-41/42/43, [`contact`]), is the Reply-To of the document mails when
//!   its e-mail differs from the sending address ([`reply_to`]) and fills
//!   the placeholders [`PLACEHOLDERS`] of mail templates and the mail footer.

use super::invalid;
use crate::db::{crud, Db, Row, RowExt, Tx, Value};
use anyhow::Result;
use lettre::message::Mailbox;
use serde::Serialize;

pub use crate::db::ddl_sender::{CLERKS as TABLE, KINDS};

/// Placeholders of the clerk in mail templates and the footer (empty when unknown).
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("sachbearbeiter", "Name des Sachbearbeiters (angemeldeter Benutzer, Anzeigename)"),
    ("sachbearbeiter_funktion", "Funktion des Sachbearbeiters, z. B. Inhaber"),
    ("sachbearbeiter_telefon", "Telefon des Sachbearbeiters"),
    ("sachbearbeiter_email", "E-Mail des Sachbearbeiters"),
];

/// The clerk of a document or the profile of a user.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Clerk {
    pub benutzer_id: Option<i64>,
    /// the login name
    pub benutzer: Option<String>,
    /// the display name (Anzeigename)
    pub name: String,
    pub funktion: Option<String>,
    pub telefon: Option<String>,
    pub email: Option<String>,
}

/// The snapshot table exists (v45).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE)
}

/// The user accounts have the clerk columns (v45).
pub fn has_profile(schema: &crate::db::Schema) -> bool {
    schema.has_col(crate::auth::USERS, "anzeigename")
}

fn opt(r: &Row, k: &str) -> Option<String> {
    r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The clerk of a profile row (None without display name).
fn of_row(r: &Row, id_col: &str, login_col: &str) -> Option<Clerk> {
    let name = opt(r, if id_col == "id" { "anzeigename" } else { "name" })?;
    Some(Clerk { benutzer_id: r.int(id_col), benutzer: opt(r, login_col), name, funktion: opt(r, "funktion"), telefon: opt(r, "telefon"), email: opt(r, "email") })
}

const PROFILE_SQL: &str = "SELECT ID, Name, Anzeigename, Email, Telefon, Funktion FROM elager_benutzer WHERE LOWER(Name) = LOWER(?) AND Aktiv <> 0";

/// The clerk data of user `user` (login name, case-insensitive); None: no
/// such active user, no display name, or a database before v45.
pub async fn of_user(db: &Db, user: &str) -> Result<Option<Clerk>> {
    if !has_profile(&*db.schema().await) || user.trim().is_empty() {
        return Ok(None);
    }
    let r = db.query_one(PROFILE_SQL, &[Value::Text(user.trim().to_string())]).await?;
    Ok(r.as_ref().and_then(|r| of_row(r, "id", "name")))
}

/// [`of_user`] inside a transaction.
pub(crate) async fn of_user_tx(tx: &mut Tx, user: &str) -> Result<Option<Clerk>> {
    if !has_profile(&tx.schema) || user.trim().is_empty() {
        return Ok(None);
    }
    let r = tx.query_one(PROFILE_SQL, &[Value::Text(user.trim().to_string())]).await?;
    Ok(r.as_ref().and_then(|r| of_row(r, "id", "name")))
}

const SNAPSHOT_SQL: &str = "SELECT Benutzer_ID, Benutzer, Name, Funktion, Telefon, Email FROM elager_beleg_bearbeiter WHERE Beleg = ? AND Beleg_ID = ?";

fn check_kind(beleg: &str) -> Result<()> {
    match KINDS.contains(&beleg) {
        true => Ok(()),
        false => Err(invalid(format!("Unbekannte Belegart {beleg}"))),
    }
}

/// The stored clerk of document `beleg` #`id` (None: none stored, or before v45).
pub async fn get(db: &Db, beleg: &str, id: i64) -> Result<Option<Clerk>> {
    check_kind(beleg)?;
    if !available(&*db.schema().await) {
        return Ok(None);
    }
    let r = db.query_one(SNAPSHOT_SQL, &[Value::Text(beleg.into()), Value::Int(id)]).await?;
    Ok(r.as_ref().and_then(|r| of_row(r, "benutzer_id", "benutzer")))
}

async fn get_tx(tx: &mut Tx, beleg: &str, id: i64) -> Result<Option<Clerk>> {
    let r = tx.query_one(SNAPSHOT_SQL, &[Value::Text(beleg.into()), Value::Int(id)]).await?;
    Ok(r.as_ref().and_then(|r| of_row(r, "benutzer_id", "benutzer")))
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

async fn insert(tx: &mut Tx, beleg: &str, id: i64, c: &Clerk) -> Result<()> {
    let t = |o: &Option<String>, n: usize| o.as_deref().map(|s| Value::Text(cut(s, n))).unwrap_or(Value::Null);
    let d = crate::data! {
        "beleg" => beleg, "beleg_id" => id,
        "benutzer_id" => c.benutzer_id.map(Value::Int).unwrap_or(Value::Null), "benutzer" => t(&c.benutzer, 50),
        "name" => cut(&c.name, 100), "funktion" => t(&c.funktion, 100), "telefon" => t(&c.telefon, 50), "email" => t(&c.email, 250),
        "zeit" => Value::DateTime(crate::db::value::now()),
    };
    crud::insert(tx, TABLE, &d).await?;
    Ok(())
}

/// Inside the transaction that finalizes document `beleg` #`id` (which holds
/// its row lock): the stored clerk, else a new snapshot of user `user`'s
/// profile. None: nobody to name (no profile, or before v45).
pub async fn ensure_tx(tx: &mut Tx, beleg: &str, id: i64, user: &str) -> Result<Option<Clerk>> {
    check_kind(beleg)?;
    if !available(&tx.schema) {
        return Ok(None);
    }
    if let Some(c) = get_tx(tx, beleg, id).await? {
        return Ok(Some(c));
    }
    let Some(c) = of_user_tx(tx, user).await? else { return Ok(None) };
    insert(tx, beleg, id, &c).await?;
    Ok(Some(c))
}

/// Stores clerk `c` (from [`current`]) for document `beleg` #`id` unless one
/// is stored already: once the document with their name went out (or its
/// final PDF was kept). Returns the clerk in force; a concurrent one stored
/// first wins. Read-only database or before v45: nothing stored.
pub async fn keep(db: &Db, beleg: &str, id: i64, c: &Clerk) -> Result<Clerk> {
    check_kind(beleg)?;
    if db.readonly || !available(&*db.schema().await) {
        return Ok(c.clone());
    }
    if let Some(stored) = get(db, beleg, id).await? {
        return Ok(stored);
    }
    let mut tx = db.begin(c.benutzer.as_deref().unwrap_or("ElageR")).await?;
    match insert(&mut tx, beleg, id, c).await {
        Ok(()) => {
            tx.commit().await?;
            Ok(c.clone())
        }
        Err(e) => {
            drop(tx);
            // another send stored its clerk in between: that one stays
            match get(db, beleg, id).await? {
                Some(other) => Ok(other),
                None => Err(e),
            }
        }
    }
}

/// What a document would name now, without storing anything (send dialog,
/// preview): the stored clerk, else the profile of `user`.
pub async fn current(db: &Db, user: &str, beleg: &str, id: i64) -> Result<Option<Clerk>> {
    match get(db, beleg, id).await? {
        Some(c) => Ok(Some(c)),
        None => of_user(db, user).await,
    }
}

/// The text after „Ihr Ansprechpartner:“: name, function, phone, e-mail
/// (empty parts left out).
pub fn line(c: &Clerk) -> String {
    let mut v = vec![c.name.trim().to_string()];
    if let Some(f) = c.funktion.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        v.push(f.to_string());
    }
    if let Some(t) = c.telefon.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        v.push(format!("Tel. {t}"));
    }
    if let Some(e) = c.email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        v.push(format!("E-Mail {e}"));
    }
    v.join(", ")
}

/// The seller contact of the e-invoice (BT-41 name, BT-42 phone, BT-43 e-mail).
pub fn contact(c: &Clerk) -> super::einvoice::Contact {
    super::einvoice::Contact {
        name: c.name.trim().to_string(),
        telefon: c.telefon.clone().unwrap_or_default().trim().to_string(),
        email: c.email.clone().unwrap_or_default().trim().to_string(),
    }
}

/// The placeholder values of clerk `c` (all empty without one).
pub fn values(c: Option<&Clerk>) -> Vec<(&'static str, String)> {
    let t = |o: Option<&Option<String>>| o.and_then(|x| x.as_deref()).map(str::trim).unwrap_or("").to_string();
    vec![
        ("sachbearbeiter", c.map(|c| c.name.trim().to_string()).unwrap_or_default()),
        ("sachbearbeiter_funktion", t(c.map(|c| &c.funktion))),
        ("sachbearbeiter_telefon", t(c.map(|c| &c.telefon))),
        ("sachbearbeiter_email", t(c.map(|c| &c.email))),
    ]
}

/// `template` without the lines whose placeholders are all clerk
/// placeholders that stay empty („Tel. {{sachbearbeiter_telefon}}“ without a
/// phone); every other line stays as written.
pub fn drop_empty_lines(template: &str, c: Option<&Clerk>) -> String {
    let vals = values(c);
    let empty = |n: &str| vals.iter().any(|(k, v)| *k == n && v.is_empty());
    let is_clerk = |n: &str| PLACEHOLDERS.iter().any(|(k, _)| *k == n);
    template
        .replace("\r\n", "\n")
        .split('\n')
        .filter(|l| {
            let names = super::signature::placeholders_in(l);
            !(!names.is_empty() && names.iter().all(|n| is_clerk(n) && empty(n)))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The Reply-To of a document mail: the clerk's e-mail when it differs from
/// the sending address (None: keep what the configuration says).
pub fn reply_to(c: Option<&Clerk>, sender: &Mailbox) -> Option<Mailbox> {
    let c = c?;
    let e = c.email.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
    let m = crate::mail::mailbox(e).ok()?;
    let (mine, theirs): (&str, &str) = (m.email.as_ref(), sender.email.as_ref());
    if mine.eq_ignore_ascii_case(theirs) {
        return None;
    }
    Some(Mailbox::new(Some(c.name.trim().to_string()).filter(|n| !n.is_empty()), m.email))
}

/// The domain of an e-mail address, lower case ("" without one).
fn domain_of(email: &str) -> String {
    email.trim().rsplit_once('@').map(|(_, d)| d.trim().trim_end_matches('>').to_ascii_lowercase()).unwrap_or_default()
}

/// The domains of the business: of the company e-mail (Einstellungen →
/// Betrieb) and of the company mailboxes (not the personal ones).
async fn company_domains(db: &Db) -> Result<Vec<String>> {
    let mut out = Vec::new();
    if let Some(e) = super::sales_company::valid_on(db, super::today()).await?.and_then(|c| c.email) {
        out.push(domain_of(&e));
    }
    if super::mail_accounts::available(&*db.schema().await) {
        out.extend(super::mail_accounts::list(db).await?.iter().filter(|a| !a.is_personal()).map(|a| domain_of(&a.absender_email)));
    }
    out.retain(|d| !d.is_empty());
    out.sort();
    out.dedup();
    Ok(out)
}

/// May user `user_id` give `email` as their own e-mail without an
/// administrator? Only the sender address of their own personal mailbox or an
/// address of a domain of the business ([`company_domains`]): the address
/// becomes the Reply-To of their document mails and is printed as contact,
/// so nobody redirects answers to a foreign address on their own.
pub async fn email_allowed(db: &Db, user_id: Option<i64>, email: &str) -> Result<bool> {
    let email = email.trim();
    if email.is_empty() {
        return Ok(true);
    }
    if let Some(uid) = user_id {
        if super::mail_accounts::available(&*db.schema().await)
            && super::mail_accounts::list(db).await?.iter().any(|a| a.benutzer_id == Some(uid) && a.absender_email.trim().eq_ignore_ascii_case(email))
        {
            return Ok(true);
        }
    }
    let d = domain_of(email);
    Ok(!d.is_empty() && company_domains(db).await?.contains(&d))
}

/// Refusal of a foreign e-mail in the own profile.
pub const EMAIL_FOREIGN: &str = "Als eigene E-Mail geht nur die Absenderadresse des eigenen Postfachs oder eine Adresse des Betriebs \
     (Domain der E-Mail unter Einstellungen → Betrieb bzw. der Postfächer des Betriebs); eine andere Adresse trägt ein Administrator \
     (Recht „Benutzer“) unter Einstellungen → Benutzer ein";

/// [`reply_to`], but only for an address the clerk may use ([`email_allowed`]
/// – set by an administrator before the rule, or the business domain changed
/// since): otherwise no Reply-To and a note for the sender.
pub async fn checked_reply_to(db: &Db, c: Option<&Clerk>, sender: &Mailbox) -> Result<(Option<Mailbox>, Option<String>)> {
    let Some(r) = reply_to(c, sender) else { return Ok((None, None)) };
    if email_allowed(db, c.and_then(|c| c.benutzer_id), r.email.as_ref()).await? {
        return Ok((Some(r), None));
    }
    let note = format!(
        "Ohne Antwortadresse versendet: die E-Mail des Sachbearbeiters ({}) ist weder die Adresse seines Postfachs noch eine Adresse des Betriebs.",
        r.email
    );
    tracing::warn!("{note}");
    Ok((None, Some(note)))
}

#[cfg(test)]
#[path = "clerk_tests.rs"]
mod tests;
