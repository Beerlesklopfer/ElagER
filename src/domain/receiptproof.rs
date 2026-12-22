// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Late proofs (Nachweise) on incoming documents (v53, `docs/BUCHHALTUNG.md`,
//! Verfahrensdokumentation 2.6.4): a file that documents a receipt after the
//! fact – the original invoice delivered after an own receipt, a signed
//! scan, a delivery note – added to a document that is `neu` **or already
//! `freigegeben`**. Booking, amount, status and the document's own file
//! (the rendered PDF of an own receipt) stay as they are; nothing is booked.
//!
//! * Each proof gets its own running number per document (`Nachweis_Nr`, shown
//!   as N1, N2 …) besides the attachment number `Nr` (download through
//!   `incoming::attachment`), the SHA-256, file name, MIME type, size, time,
//!   user and an optional note. Stored as BLOB in `elager_eingangsbeleg_anhang`
//!   like the attachments of v37; the INSERT is in the audit trail
//!   (`elager_audit`, op I, row of the immutable proof with its hash) and in
//!   the server log with the hash.
//! * Append-only: no proof and no attachment is ever replaced, changed or
//!   deleted – there is no such call in REST, MCP or the GUI, and the lock
//!   triggers of `db::ddl_incoming` refuse it on all three databases. A wrong
//!   proof is only **marked invalid** ([`mark_invalid`]): once, with a reason,
//!   time and user (audit op U); the file stays and is listed struck through.
//! * Refused on a cancelled (`storniert`) or discarded (`verworfen`) document.
//!
//! Rights: the routes lie under `/api/sales`, i.e. the accounting right
//! `einstellungen` – the same as releasing a document.

use super::incoming::{self, IncomingDoc, NewFile, ATTACHMENTS, MAX_FILE};
use super::{conflict, invalid, not_found, Actor};
use crate::db::{Db, RowExt, Schema, Tx, Value};
use anyhow::Result;
use serde::Serialize;

/// Most proofs of one document.
pub const MAX_PROOFS: usize = 20;
/// Longest note and reason (characters, as the columns).
pub const MAX_NOTE: usize = 500;
/// Most bytes of all proofs of one document together (as the attachments).
pub const MAX_TOTAL: usize = super::ownreceipt::MAX_TOTAL;

/// Whether the database has the proof columns (v53).
pub fn available(schema: &Schema) -> bool {
    schema.has_col(ATTACHMENTS, "Nachweis_Nr") && schema.has_col(ATTACHMENTS, "Ungueltig_Grund")
}

const NEEDS_V53: &str = "Nachweise an Eingangsbelegen gibt es erst mit der ElagER-Erweiterung v53: ElagER einmal mit beschreibbarer Datenbank starten (Upgrade)";

/// A late proof (without its bytes).
#[derive(Debug, Clone, Serialize, Default)]
pub struct Proof {
    /// attachment number (download `/api/sales/incoming/{id}/attachments/{nr}`)
    pub nr: i64,
    /// running number of the proof on its document: N1, N2 …
    pub nachweis_nr: i64,
    pub datei_name: Option<String>,
    pub datei_typ: Option<String>,
    pub datei_sha256: String,
    pub datei_groesse: Option<i64>,
    pub erfasst_am: Option<String>,
    pub erfasst_von: Option<String>,
    pub bemerkung: Option<String>,
    /// false once marked invalid (the file stays)
    pub gueltig: bool,
    pub ungueltig_am: Option<String>,
    pub ungueltig_von: Option<String>,
    pub ungueltig_grund: Option<String>,
}

fn opt(r: &crate::db::Row, k: &str) -> Option<String> {
    r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The proofs of document `id` in `tx`, in order (none before v53).
pub(crate) async fn of_doc_tx(tx: &mut Tx, id: i64) -> Result<Vec<Proof>> {
    if !available(&tx.schema) {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT Nr, Nachweis_Nr, Datei_Name, Datei_Typ, Datei_SHA256, Groesse, {} AS laenge, Erfasst_Am, Erfasst_Von, Bemerkung, \
         Ungueltig_Am, Ungueltig_Von, Ungueltig_Grund FROM {ATTACHMENTS} WHERE Eingangsbeleg_ID = ? AND Nachweis_Nr IS NOT NULL ORDER BY Nachweis_Nr",
        incoming::length_of(tx.backend, "Datei")
    );
    Ok(tx
        .query(&sql, &[Value::Int(id)])
        .await?
        .iter()
        .map(|r| {
            let ungueltig_am = opt(r, "ungueltig_am");
            Proof {
                nr: r.int("nr").unwrap_or_default(),
                nachweis_nr: r.int("nachweis_nr").unwrap_or_default(),
                datei_name: opt(r, "datei_name"),
                datei_typ: opt(r, "datei_typ"),
                datei_sha256: r.text("datei_sha256").unwrap_or_default(),
                datei_groesse: r.int("groesse").or_else(|| r.int("laenge")),
                erfasst_am: opt(r, "erfasst_am"),
                erfasst_von: opt(r, "erfasst_von"),
                bemerkung: opt(r, "bemerkung"),
                gueltig: ungueltig_am.is_none(),
                ungueltig_am,
                ungueltig_von: opt(r, "ungueltig_von"),
                ungueltig_grund: opt(r, "ungueltig_grund"),
            }
        })
        .collect())
}

/// What adding a proof would store (also the preview of MCP without `confirm`).
#[derive(Debug, Clone, Serialize)]
pub struct AddPlan {
    pub eingangsbeleg_id: i64,
    pub belegnr: String,
    pub status: String,
    /// the proof's number on the document (N…)
    pub nachweis_nr: i64,
    /// its attachment number
    pub nr: i64,
    pub datei_name: String,
    pub datei_typ: String,
    pub datei_groesse: usize,
    pub datei_sha256: String,
    pub bemerkung: Option<String>,
    /// booking, amount, status and the document's file stay unchanged
    pub hinweis: &'static str,
}

const UNCHANGED: &str = "Buchung, Betrag, Status und Datei des Belegs bleiben unverändert; der Nachweis lässt sich danach weder ersetzen noch löschen, nur als ungültig markieren.";

/// A note or reason: line breaks as `\n` (a browser form sends CRLF), trimmed,
/// empty is None, at most [`MAX_NOTE`] characters.
fn text_in(t: Option<&str>, what: &str) -> Result<Option<String>> {
    let t = t.map(|t| t.replace("\r\n", "\n").replace('\r', "\n"));
    let t = t.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if let Some(t) = t {
        if t.chars().count() > MAX_NOTE {
            return Err(invalid(format!("{what} ist zu lang (höchstens {MAX_NOTE} Zeichen)")));
        }
        if t.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
            return Err(invalid(format!("{what} enthält Steuerzeichen")));
        }
    }
    Ok(t.map(str::to_string))
}

/// Checks a new proof for document `id` in `tx` (with `lock`: the document
/// row locked for the numbers). Refused: no such document, cancelled or
/// discarded, empty, too large, a .pdf that is none, the same content as the
/// document's file or one of its attachments or proofs, more than [`MAX_PROOFS`].
async fn plan_tx(tx: &mut Tx, id: i64, file: &NewFile, bemerkung: Option<&str>, lock: bool) -> Result<AddPlan> {
    if !(incoming::available(&tx.schema) && available(&tx.schema)) {
        return Err(conflict(NEEDS_V53));
    }
    let suffix = if lock { super::invoice::lock_suffix(tx.backend) } else { "" };
    let r = tx
        .query_one(&format!("SELECT Belegnr, Status, Datei_SHA256 FROM {} WHERE ID = ?{suffix}", incoming::TABLE), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Eingangsbeleg {id} nicht gefunden")))?;
    let nr = r.text("belegnr").unwrap_or_default();
    let status = r.text("status").unwrap_or_default();
    match status.as_str() {
        incoming::NEW | incoming::RELEASED => {}
        incoming::CANCELLED => return Err(conflict(format!("Eingangsbeleg {nr} ist storniert: Nachweise lassen sich nur an neue oder freigegebene Belege nachreichen"))),
        _ => return Err(conflict(format!("Eingangsbeleg {nr} ist {status}: Nachweise lassen sich nur an neue oder freigegebene Belege nachreichen"))),
    }
    let bemerkung = text_in(bemerkung, "Bemerkung")?;
    let name = incoming::clean_name(&file.name);
    if file.bytes.is_empty() {
        return Err(invalid(format!("Nachweis {name} ist leer")));
    }
    if file.bytes.len() > MAX_FILE {
        return Err(invalid(format!("Nachweis {name} ist zu groß (höchstens {} MB)", MAX_FILE >> 20)));
    }
    if name.to_ascii_lowercase().ends_with(".pdf") && !file.bytes.starts_with(b"%PDF") {
        return Err(invalid(format!("Nachweis {name} ist keine PDF-Datei (beginnt nicht mit %PDF)")));
    }
    let sha = incoming::sha256(&file.bytes);
    let rows = tx
        .query(&format!("SELECT Nr, Nachweis_Nr, Datei_SHA256, {} AS laenge FROM {ATTACHMENTS} WHERE Eingangsbeleg_ID = ?", incoming::length_of(tx.backend, "Datei")), &[Value::Int(id)])
        .await?;
    let same = |h: Option<String>| h.is_some_and(|h| h.eq_ignore_ascii_case(&sha));
    if same(r.text("datei_sha256")) || rows.iter().any(|x| same(x.text("datei_sha256"))) {
        return Err(conflict(format!("Datei {name} ist schon am Beleg {nr} (gleicher SHA-256 {sha})")));
    }
    let proofs = rows.iter().filter(|x| x.int("nachweis_nr").is_some()).count();
    if proofs >= MAX_PROOFS {
        return Err(invalid(format!("Höchstens {MAX_PROOFS} Nachweise je Beleg ({nr} hat schon {proofs})")));
    }
    let stored: usize = rows.iter().filter(|x| x.int("nachweis_nr").is_some()).filter_map(|x| x.int("laenge")).map(|n| n.max(0) as usize).sum();
    if stored + file.bytes.len() > MAX_TOTAL {
        return Err(invalid(format!("Nachweise zusammen höchstens {} MB je Beleg", MAX_TOTAL >> 20)));
    }
    let next = |k: &str| rows.iter().filter_map(|x| x.int(k)).max().unwrap_or(0) + 1;
    Ok(AddPlan {
        eingangsbeleg_id: id,
        belegnr: nr,
        status,
        nachweis_nr: next("nachweis_nr"),
        nr: next("nr"),
        datei_typ: incoming::mime_of(&name, &file.bytes).to_string(),
        datei_name: name,
        datei_groesse: file.bytes.len(),
        datei_sha256: sha,
        bemerkung,
        hinweis: UNCHANGED,
    })
}

/// What [`add`] would store, without writing (read transaction).
pub async fn preview(db: &Db, id: i64, file: &NewFile, bemerkung: Option<&str>) -> Result<AddPlan> {
    let mut tx = db.begin_read().await?;
    plan_tx(&mut tx, id, file, bemerkung, false).await
}

/// Adds `file` as the next proof of document `id` (neu or freigegeben) with
/// an optional note; returns the document with its proofs.
pub async fn add(db: &Db, actor: &Actor, id: i64, file: NewFile, bemerkung: Option<&str>) -> Result<IncomingDoc> {
    let mut tx = db.begin(&actor.user).await?;
    let p = plan_tx(&mut tx, id, &file, bemerkung, true).await?;
    tx.execute_owned(
        &format!(
            "INSERT INTO {ATTACHMENTS} (Eingangsbeleg_ID, Nr, Nachweis_Nr, Datei, Datei_Name, Datei_Typ, Datei_SHA256, Groesse, Erfasst_Am, Erfasst_Von, Bemerkung) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        ),
        vec![
            Value::Int(id),
            Value::Int(p.nr),
            Value::Int(p.nachweis_nr),
            Value::Blob(file.bytes),
            Value::Text(p.datei_name.clone()),
            Value::Text(p.datei_typ.clone()),
            Value::Text(p.datei_sha256.clone()),
            Value::Int(p.datei_groesse as i64),
            Value::DateTime(crate::db::value::now()),
            super::invoice::opt_text(&actor.user),
            p.bemerkung.clone().map(Value::Text).unwrap_or(Value::Null),
        ],
    )
    .await?;
    tx.commit().await?;
    tracing::info!("Eingangsbeleg {} ({}): Nachweis N{} nachgereicht – {}, {} Bytes, SHA-256 {} ({})", p.belegnr, p.status, p.nachweis_nr, p.datei_name, p.datei_groesse, p.datei_sha256, actor.user);
    incoming::get(db, id).await
}

/// The current proof `n` of document `id` (for the preview of [`mark_invalid`]).
pub async fn proof(db: &Db, id: i64, n: i64) -> Result<Proof> {
    let mut tx = db.begin_read().await?;
    if !available(&tx.schema) {
        return Err(conflict(NEEDS_V53));
    }
    of_doc_tx(&mut tx, id).await?.into_iter().find(|p| p.nachweis_nr == n).ok_or_else(|| not_found(format!("Nachweis N{n} des Eingangsbelegs {id} nicht gefunden")))
}

/// Marks proof `n` of document `id` invalid with `grund` (required): once,
/// the file stays. Allowed whatever the document's status.
pub async fn mark_invalid(db: &Db, actor: &Actor, id: i64, n: i64, grund: &str) -> Result<IncomingDoc> {
    let grund = text_in(Some(grund), "Grund")?.ok_or_else(|| invalid("Grund fehlt: warum ist der Nachweis ungültig?"))?;
    let mut tx = db.begin(&actor.user).await?;
    if !available(&tx.schema) {
        return Err(conflict(NEEDS_V53));
    }
    let lock = super::invoice::lock_suffix(tx.backend);
    let r = tx
        .query_one(&format!("SELECT ID, Datei_SHA256, Ungueltig_Am FROM {ATTACHMENTS} WHERE Eingangsbeleg_ID = ? AND Nachweis_Nr = ?{lock}"), &[Value::Int(id), Value::Int(n)])
        .await?
        .ok_or_else(|| not_found(format!("Nachweis N{n} des Eingangsbelegs {id} nicht gefunden")))?;
    if let Some(am) = opt(&r, "ungueltig_am") {
        return Err(conflict(format!("Nachweis N{n} ist schon seit {am} als ungültig markiert")));
    }
    let row = r.int("id").unwrap_or_default();
    let sha = r.text("datei_sha256").unwrap_or_default();
    tx.execute_owned(
        &format!("UPDATE {ATTACHMENTS} SET Ungueltig_Am = ?, Ungueltig_Von = ?, Ungueltig_Grund = ? WHERE ID = ? AND Ungueltig_Am IS NULL"),
        vec![Value::DateTime(crate::db::value::now()), super::invoice::opt_text(&actor.user), Value::Text(grund.clone()), Value::Int(row)],
    )
    .await?;
    tx.commit().await?;
    tracing::info!("Eingangsbeleg {id}: Nachweis N{n} (SHA-256 {sha}) als ungültig markiert – {grund} ({})", actor.user);
    incoming::get(db, id).await
}

#[cfg(test)]
#[path = "receiptproof_tests.rs"]
pub(crate) mod tests;
