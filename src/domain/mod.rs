// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Fachlogik von ElagER. GUI (REST) und KI-Schnittstelle (MCP) rufen
//! ausschließlich diese Funktionen auf – es gibt nur eine Wahrheit.

pub mod ab_reservation;
pub mod address_emails;
pub mod bank;
pub mod bankimport;
pub mod bommatch;
pub mod boxoffers;
pub mod boxlabel;
pub mod cadfiles;
pub mod chart;
pub mod codes;
pub mod customer_ab;
pub mod delivery;
pub mod datasheet_text;
pub mod datasheets;
pub mod ecad;
pub mod fachraster;
pub mod disposal;
pub mod fixedassets;
pub mod firmware;
pub mod folderlocks;
pub mod kanban;
pub mod kicad;
pub mod kicadlib;
pub mod linebom;
pub mod lineview;
pub mod knowledge;
pub mod misc;
pub mod orders;
pub mod orderconf;
pub mod orderconf_parse;
pub mod parts;
pub mod photos;
pub mod printers;
pub mod render;
pub mod reserve;
pub mod sales;
pub mod sales_company;
pub mod signature;
pub mod clerk;
pub mod mail_footer;
pub mod doc_drafts;
pub mod einvoice;
pub mod einvoice_read;
pub mod incoming;
pub mod ownreceipt;
pub mod receiptproof;
pub mod invoice;
pub mod invoice_mail;
pub mod journal;
pub mod ledger;
pub mod euer;
pub mod datev;
pub mod periods;
pub mod mail_accounts;
pub mod mail_links;
pub mod invoicepdf;
pub mod offer;
pub mod projectlocation;
pub mod projects;
pub mod purchase_order;
pub mod projecttrash;
pub mod gerberzip;
pub mod projectmail;
pub mod projectorders;
pub mod projectresult;
pub mod projectzip;
pub mod revisions;
pub mod scan;
pub mod scancode;
pub mod search;
pub mod sheet;
pub mod stock;
pub mod storein;
pub mod inventurnachweis;
pub mod stockvalue;
pub mod validate;
pub mod variants;
pub mod we_re;
pub mod prepayment;
pub mod wiki;

use crate::db::{Row, Value};
use serde::Serialize;

/// Wer eine Änderung auslöst – landet in `bauteilbewegung.UserName` und im Audit.
#[derive(Debug, Clone)]
pub struct Actor {
    pub user: String,
    pub computer: String,
    /// The ElagER user in whose name mail goes out (personal mailbox, clerk
    /// of documents, v45). `Actor::new` acts as `user` itself; the server
    /// sets it per request: a session the logged-in user, any other access
    /// only the user of `[Mail] KiBenutzer`, never a name the client sends
    /// (None: company mail accounts only, no clerk).
    pub person: Option<String>,
}

impl Actor {
    pub fn new(user: impl Into<String>) -> Actor {
        let user = user.into();
        Actor {
            person: Some(user.clone()),
            user,
            computer: hostname(),
        }
    }

    /// The same actor acting in the name of `person` (see [`Actor::person`]).
    pub fn acting_as(mut self, person: Option<String>) -> Actor {
        self.person = person.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
        self
    }

    /// The login name of [`Actor::person`] ("" without one: matches no user).
    pub fn person(&self) -> &str {
        self.person.as_deref().unwrap_or("")
    }
}

pub fn hostname() -> String {
    // EleLa stores the short computer name, not the FQDN.
    whoami::fallible::hostname()
        .map(|h| h.split('.').next().unwrap_or(&h).to_string())
        .unwrap_or_else(|_| "ElageR".into())
}

pub fn os_user() -> String {
    whoami::username()
}

/// Fachlicher Fehler mit verständlicher Meldung (wird an GUI/KI durchgereicht).
#[derive(Debug, thiserror::Error)]
pub enum DomainError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Conflict(String),
    /// the logged-in user lacks the right (403)
    #[error("{0}")]
    Forbidden(String),
    /// the project folder is locked by another user (423)
    #[error("{0}")]
    Locked(String),
    /// a limited resource is in use right now, try again shortly (429)
    #[error("{0}")]
    Busy(String),
}

pub fn not_found(msg: impl Into<String>) -> anyhow::Error {
    DomainError::NotFound(msg.into()).into()
}
pub fn invalid(msg: impl Into<String>) -> anyhow::Error {
    DomainError::Invalid(msg.into()).into()
}
pub fn conflict(msg: impl Into<String>) -> anyhow::Error {
    DomainError::Conflict(msg.into()).into()
}

/// Suchbegriff in LIKE-Muster für case-insensitive Suche (alle Datenbanken).
pub fn like(term: &str) -> Value {
    let t = term.trim().to_lowercase().replace('*', "%");
    Value::Text(format!("%{t}%"))
}

/// Liste mit Gesamtanzahl für Paginierung.
#[derive(Debug, Serialize)]
pub struct Page {
    pub total: i64,
    pub rows: Vec<Row>,
}

pub fn today() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}
