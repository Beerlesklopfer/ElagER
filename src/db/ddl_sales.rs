// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the sales tables (extension v23, see `docs/ANGEBOT-RECHNUNG.md`):
//! own company, VAT rates, number ranges, invoices and delivery notes with
//! their lines, plus the triggers that lock issued documents.
//!
//! * `elager_firma` – master data of the own company, versioned by `Gueltig_Ab`
//!   (one company per database; a new version is a new row)
//! * `elager_ust_satz` – VAT rates per category (UNCL 5305, e.g. `S`) and level
//!   (`Stufe`: `normal`, `ermaessigt`), valid from/to; periods of the same
//!   category and level never overlap; a rate used by an invoice line keeps
//!   category, level, rate and start (only `Gueltig_Bis` and `Bezeichnung` may
//!   change); seeded once with 19 % and 7 % (category `S`)
//! * `elager_nummernkreis` – number ranges per kind and year (`domain::sales`)
//! * `elager_rechnung`, `elager_rechnungpos` – invoices, credit notes, cancellations
//! * `elager_lieferschein`, `elager_lieferscheinpos` – delivery notes
//! * (v24) `elager_firma.Kontenrahmen` – chart of accounts of the version, a
//!   `Kontenrahmen` value of `elager_konto_zuordnung` (default `SKR03`)
//! * (v24) `elager_firma.Einleitung`, `Einleitung_Gutschrift` – introduction
//!   sentences (empty: the code's default); `Festschreibung_Art`,
//!   `Festschreibung_Frist_Tage` – period lock of the journal, chosen once
//!   (trigger, [`firma_rules`])
//! * (v24) `elager_rechnung.Projekt_ID` (projekt.ID, no foreign key),
//!   `Kunde_Nr`, `Einleitung` (snapshots when issued); protected after issuing
//!   like every other column
//! * (v24) `elager_konto_zuordnung` – the only table of the charts: account
//!   number per chart (`Kontenrahmen`, free text: `SKR03`, `SKR04`; a further
//!   chart is just rows with a new value) and booking case (`Buchungsfall`, see
//!   `domain::sales_company::booking_cases`), unique per pair, editable;
//!   each built-in chart (`data/kontenrahmen/*.csv`) seeded once (marker
//!   [`ACCOUNTS_SEEDED`]`:<chart>`, only while the chart has no row), never
//!   overwritten by an upgrade
//! * (v24) `elager_bankkonto` – bank accounts, one table for the own company
//!   (`Adr_ID` NULL; not bound to a version of `elager_firma`) and for
//!   addresses (`Adr_ID`, several per address): `Auf_Rechnung` (shown on
//!   invoices, by `Reihenfolge`) and `Standard` (one default) only for the own
//!   company, `Aktiv`, optional `Gueltig_Ab`/`Gueltig_Bis`. The v24 upgrade
//!   takes over the IBANs of `elager_firma` once (marker [`BANK_MIGRATED`]);
//!   its columns `Bank`, `Kontoinhaber`, `IBAN`, `BIC` stay for compatibility
//!   but are no longer used. On EleLa databases the bank details of `adr`
//!   (`Bank`, `SWIFT`, `IBAN`) are copied once (marker [`ADR_BANK_MIGRATED`],
//!   [`adr_bank_statements`]); `adr` stays untouched and is not kept in sync:
//!   ElagER reads and writes only its own table from then on
//! * (v25) `elager_firma.Mail_Betreff_Rechnung`, `Mail_Text_Rechnung`,
//!   `Mail_Betreff_Erinnerung`, `Mail_Text_Erinnerung` – e-mail templates for
//!   sending invoices and payment reminders (empty: the code's default)
//! * (v25) `elager_adr_email` – e-mail addresses of an EleLa address per
//!   purpose (`Zweck`: rechnung, mahnung, bestellung … see
//!   `domain::address_emails::PURPOSES`), several rows per purpose, with
//!   `Bemerkung` and `Sortierung`; `adr` stays untouched; deleted with its
//!   address (trigger [`ADR_EMAIL_TRIGGER`] on `adr`)
//! * (v26) `elager_adr_email.Anrede` (frau | herr | neutral), `Vorname`,
//!   `Nachname`, `Du` – contact person of an e-mail address for the
//!   salutation `{{anrede}}` of invoice and reminder e-mails
//! * (v25) `elager_rechnung_versand` – send log of invoices and reminders
//!   (`Art` Rechnung | Erinnerung, time, recipients, BCC, sender, subject,
//!   Message-ID, user, `Ok`, error text); append-only (trigger: no UPDATE of
//!   its data, no DELETE), `elager_rechnung` itself is never touched
//! * (v27) purchase orders to suppliers (`domain::purchase_order`):
//!   `elager_bestellung` – the document (number `BE{Jahr}-{NNNN}` from
//!   `elager_nummernkreis` kind `Bestellung`, supplier `Adr_ID`, status
//!   Entwurf | versendet | storniert, PDF file and SHA-256 once sent);
//!   `elager_bestellungpos` – its lines, each naming an EleLa order line
//!   (`Bestellen_ID` = `bestellen.ID`, no foreign key) with a snapshot of what
//!   was ordered; `elager_bestellung_versand` – send log (append-only like
//!   `elager_rechnung_versand`); `elager_firma.Mail_Betreff_Bestellung`,
//!   `Mail_Text_Bestellung` – the e-mail templates. EleLa's `bestellen` is
//!   only written through its own columns (status, `Auftrag`, `SDatum`).
//! * (v29) `elager_mailkonto` – mail accounts (Einstellungen → Mail,
//!   `domain::mail_accounts`): short name (`Kurzname`, unique, names the ini
//!   section `[Mail.<Kurzname>]` that holds the password), sender, SMTP and
//!   IMAP connection, folders, purposes (`Zwecke`, comma separated), default
//!   and active flags. Passwords are never stored here: only in the server's
//!   elager.ini.
//!
//! All tables follow EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum) and get
//! the stamp/audit triggers of the EleLa tables (named as
//! `schema::stamp_trigger` expects, so `crud` does not stamp twice). Amounts are
//! `DECIMAL(15,2)`, quantities and unit prices `DECIMAL(15,4)`, rates
//! `DECIMAL(5,2)`; in Rust they are `rust_decimal::Decimal`, never `f64`.
//!
//! Lock triggers (hold against direct SQL, not only through ElagER):
//! * `elager_rechnung`: once `Status` ≠ `Entwurf` no DELETE; an UPDATE may only
//!   change `Status` (ausgestellt → bezahlt | storniert, bezahlt → storniert,
//!   bezahlt → ausgestellt when a payment is reversed, since v32) and,
//!   while ausgestellt or bezahlt, the payment (`Bezahlt_Am`, `Bezahlt_Betrag`);
//!   the stamp columns follow automatically.
//! * `elager_lieferschein`: once `Status` ≠ `Entwurf` no DELETE; an UPDATE may
//!   only change `Status` ausgeliefert → berechnet (with a `Rechnung_ID` of an
//!   existing invoice that is a draft or issued), ausgeliefert → storniert, and
//!   berechnet → ausgeliefert (`Rechnung_ID` cleared) while that invoice is
//!   storniert, a draft or gone (plan step 6).
//! * both headers: a new document is a draft; a draft with lines is not deleted
//!   (delete its lines first); no INSERT/UPDATE takes the ID or number of a
//!   locked document. The latter closes SQLite's `INSERT OR REPLACE` /
//!   `UPDATE OR REPLACE`, which delete the conflicting row without DELETE
//!   trigger (likewise for lines, VAT rates and number ranges).
//! * the lines (`…pos`): no INSERT, UPDATE or DELETE while their document is
//!   not a draft (also no moving a line into or out of such a document). The
//!   document row is share-locked first (PostgreSQL `FOR SHARE`, MySQL/MariaDB
//!   `LOCK IN SHARE MODE`), so a line cannot slip into a document being issued
//!   by another transaction; issuing (R1) must lock the document FOR UPDATE.
//! * `elager_bestellung` (v27): a new document is a draft; once versendet or
//!   storniert nothing changes; the number never changes; no row is ever
//!   deleted (the numbers stay gap-free). Its lines are locked like invoice
//!   lines once the document is no draft.
//! * `elager_nummernkreis`: a range in use (`Letzte_Nr` > 0) never decreases,
//!   keeps kind, year and ID and is not deleted; Rechnung and Gutschrift never
//!   share a prefix in the same year.
//! * MySQL/MariaDB: the triggers compare the bytes (`CAST(… AS BINARY)`), so a
//!   change of case, accents or trailing spaces counts as a change.
//!   Needs MySQL ≥ 8.0.16 or MariaDB ≥ 10.2.3 (CHECK constraints, several
//!   triggers per event).
//! * SQLite: validity dates must be real dates (`CHECK (x = date(x))`).
//!
//! On `db uninstall` (also `--purge`) the stamp/audit triggers go, the tables and
//! the lock triggers stay: issued documents remain locked without ElagER.

use super::ddl::{mysql_stamp_triggers, pg_audit_fn, pg_stamp_fn, sqlite_stamp_triggers, CHECK, TRY};
use super::Backend;

/// The sales tables (stamp/audit triggers, removed again by uninstall).
pub const SALES_TABLES: &[&str] = &[
    "elager_firma",
    "elager_ust_satz",
    "elager_nummernkreis",
    "elager_rechnung",
    "elager_rechnungpos",
    "elager_lieferschein",
    "elager_lieferscheinpos",
    "elager_konto_zuordnung",
    "elager_bankkonto",
    "elager_adr_email",
    "elager_rechnung_versand",
    "elager_bestellung",
    "elager_bestellungpos",
    "elager_bestellung_versand",
    "elager_mailkonto",
];

/// PostgreSQL stamp/audit functions of the sales tables (dropped with CASCADE on uninstall).
pub const PG_STAMP_FN: &str = "elager_sales_stamp";
pub const PG_AUDIT_FN: &str = "elager_sales_audit";

/// Marker in `elager_meta`: the VAT rates were seeded once (never again, so a
/// user's change or deletion survives later upgrades).
pub const VAT_SEEDED: &str = "ust_satz_seeded";

/// Marker prefix in `elager_meta` (`konto_seeded:SKR03`): that built-in chart
/// of accounts was seeded once (v24).
pub const ACCOUNTS_SEEDED: &str = "konto_seeded";

/// Marker in `elager_meta`: the bank details of `elager_firma` were taken over
/// into `elager_bankkonto` (v24).
pub const BANK_MIGRATED: &str = "bankkonto_migrated";

/// Marker in `elager_meta`: the bank details of EleLa's `adr` were copied into
/// `elager_bankkonto` (v24).
pub const ADR_BANK_MIGRATED: &str = "bankkonto_adr_migrated";

/// Column types, mapped per backend.
#[derive(Clone, Copy)]
pub(super) enum Ty {
    Id,
    Guid,
    GuidT,
    Ts,
    Int,
    Flag,
    Str(u16),
    Date,
    /// amount: DECIMAL(15,2)
    Money,
    /// quantity, unit price: DECIMAL(15,4)
    Qty,
    /// percentage (VAT rate, discount): DECIMAL(5,2)
    Pct,
    /// long text (TEXT on all three)
    Text,
    /// binary file: BLOB, BYTEA, LONGBLOB
    Blob,
}

impl Ty {
    pub(super) fn sql(self, b: Backend) -> String {
        match (self, b) {
            (Ty::Id, Backend::Sqlite) => "INTEGER PRIMARY KEY AUTOINCREMENT".into(),
            (Ty::Id, Backend::Postgres) => "BIGSERIAL PRIMARY KEY".into(),
            (Ty::Id, Backend::MySql) => "BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY".into(),
            (Ty::Guid, _) => "VARCHAR(38)".into(),
            (Ty::GuidT, Backend::Sqlite) => "REAL".into(),
            (Ty::GuidT, Backend::Postgres) => "DOUBLE PRECISION".into(),
            (Ty::GuidT, Backend::MySql) => "DOUBLE".into(),
            (Ty::Ts, Backend::Sqlite) => "DATETIME".into(),
            (Ty::Ts, Backend::Postgres) => "TIMESTAMP(3)".into(),
            (Ty::Ts, Backend::MySql) => "DATETIME(3)".into(),
            (Ty::Int, _) => "INTEGER".into(),
            (Ty::Flag, _) => "SMALLINT".into(),
            (Ty::Str(n), _) => format!("VARCHAR({n})"),
            (Ty::Date, _) => "DATE".into(),
            (Ty::Money, _) => "DECIMAL(15,2)".into(),
            (Ty::Qty, _) => "DECIMAL(15,4)".into(),
            (Ty::Pct, _) => "DECIMAL(5,2)".into(),
            (Ty::Text, _) => "TEXT".into(),
            (Ty::Blob, Backend::Sqlite) => "BLOB".into(),
            (Ty::Blob, Backend::Postgres) => "BYTEA".into(),
            (Ty::Blob, Backend::MySql) => "LONGBLOB".into(),
        }
    }
}

/// (name, type, constraint suffix)
pub(super) type Col = (&'static str, Ty, &'static str);

const STAMP: [Col; 4] = [("ID", Ty::Id, ""), ("IDGUID", Ty::Guid, ""), ("IDGUIDT", Ty::GuidT, ""), ("AendDatum", Ty::Ts, "")];

const FIRMA: &[Col] = &[
    ("Gueltig_Ab", Ty::Date, "NOT NULL"),
    ("Name", Ty::Str(100), "NOT NULL"),
    ("Zusatz", Ty::Str(100), ""),
    ("Strasse", Ty::Str(100), ""),
    ("PLZ", Ty::Str(20), ""),
    ("Ort", Ty::Str(100), ""),
    // ISO 3166-1 alpha-2
    ("Land", Ty::Str(2), "NOT NULL DEFAULT 'DE'"),
    ("Telefon", Ty::Str(50), ""),
    ("Email", Ty::Str(100), ""),
    ("Web", Ty::Str(100), ""),
    ("Steuernummer", Ty::Str(30), ""),
    ("UStIdNr", Ty::Str(20), ""),
    ("Bank", Ty::Str(100), ""),
    ("Kontoinhaber", Ty::Str(100), ""),
    ("IBAN", Ty::Str(34), ""),
    ("BIC", Ty::Str(11), ""),
    // 1 = small business (§19 UStG): never VAT on invoices
    ("Kleinunternehmer", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Zahlungsziel_Tage", Ty::Int, ""),
    // hourly rate (labour lines) and mark-up in percent on the purchase price
    ("Stundensatz", Ty::Money, ""),
    ("Aufschlag", Ty::Pct, ""),
    ("Logo", Ty::Str(500), ""),
    // chart of accounts (v24): a Kontenrahmen value of elager_konto_zuordnung (SKR03, SKR04 …)
    ("Kontenrahmen", Ty::Str(20), "NOT NULL DEFAULT 'SKR03'"),
    // period lock of the journal (v24): 'manuell' or 'automatisch' (after
    // Festschreibung_Frist_Tage days). Chosen once for the company (same value
    // in every version), then fixed by trigger.
    ("Festschreibung_Art", Ty::Str(20), ""),
    ("Festschreibung_Frist_Tage", Ty::Int, ""),
    // v24: introduction sentence of invoices and of cancellations/credit notes;
    // empty: the default text of the code
    ("Einleitung", Ty::Text, ""),
    ("Einleitung_Gutschrift", Ty::Text, ""),
    // v25: e-mail templates (subject, text) for invoices and payment
    // reminders; empty: the default text of the code (domain::invoice_mail)
    ("Mail_Betreff_Rechnung", Ty::Str(255), ""),
    ("Mail_Text_Rechnung", Ty::Text, ""),
    ("Mail_Betreff_Erinnerung", Ty::Str(255), ""),
    ("Mail_Text_Erinnerung", Ty::Text, ""),
    // v27: e-mail template of purchase orders (empty: domain::purchase_order's default)
    ("Mail_Betreff_Bestellung", Ty::Str(255), ""),
    ("Mail_Text_Bestellung", Ty::Text, ""),
];

/// v25: e-mail addresses of an address (EleLa's `adr`) per purpose; the
/// purposes are a list in the code (`domain::address_emails::PURPOSES`), no
/// CHECK, so a later purpose needs no DDL change.
const ADR_EMAIL: &[Col] = &[
    ("Adr_ID", Ty::Int, "NOT NULL"),
    // rechnung | mahnung | bestellung | angebot | lieferschein | allgemein …
    ("Zweck", Ty::Str(20), "NOT NULL DEFAULT 'allgemein'"),
    ("Email", Ty::Str(250), "NOT NULL"),
    // e.g. "Buchhaltung Frau X"
    ("Bemerkung", Ty::Str(100), ""),
    ("Sortierung", Ty::Int, ""),
    // v26: contact person for the salutation of e-mails ({{anrede}});
    // Anrede: frau | herr | neutral (NULL: none), Du: 1 = informal
    ("Anrede", Ty::Str(10), ""),
    ("Vorname", Ty::Str(50), ""),
    ("Nachname", Ty::Str(50), ""),
    ("Du", Ty::Flag, "NOT NULL DEFAULT 0"),
];

/// v25: what was sent when to whom (invoice or payment reminder by e-mail).
const VERSAND: &[Col] = &[
    ("Rechnung_ID", Ty::Int, "NOT NULL"),
    // Rechnung | Erinnerung
    ("Art", Ty::Str(12), "NOT NULL DEFAULT 'Rechnung'"),
    ("Zeit", Ty::Ts, "NOT NULL"),
    ("An", Ty::Str(500), "NOT NULL"),
    ("Bcc", Ty::Str(250), ""),
    ("Absender", Ty::Str(250), ""),
    ("Betreff", Ty::Str(255), ""),
    ("Message_ID", Ty::Str(255), ""),
    ("Benutzer", Ty::Str(100), ""),
    // 1: handed to the SMTP server; 0: failed (Fehler says why)
    ("Ok", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Fehler", Ty::Text, ""),
];
const VERSAND_CHECKS: &[&str] = &["CHECK (Art IN ('Rechnung', 'Erinnerung'))"];

/// v27: a purchase order to one supplier (EleLa's order lines of `bestellen`
/// grouped into one document with its own number).
const BESTELLUNG: &[Col] = &[
    ("Nummer", Ty::Str(30), "NOT NULL"),
    // Entwurf | versendet | storniert
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'Entwurf'"),
    // created; set to the day it was sent (the date on the PDF)
    ("Datum", Ty::Date, ""),
    // supplier (adr.ID, no foreign key) and its name as sent
    ("Adr_ID", Ty::Int, "NOT NULL"),
    ("Lieferant_Name", Ty::Str(100), ""),
    // our customer number at the supplier as printed (adr.KundNr)
    ("Kunde_Nr", Ty::Str(30), ""),
    ("Bemerkung", Ty::Text, ""),
    // total of the lines with a price
    ("Summe", Ty::Money, ""),
    ("Datei", Ty::Str(500), ""),
    ("Sha256", Ty::Str(64), ""),
    ("Erstellt_Von", Ty::Str(100), ""),
    ("Versendet_Von", Ty::Str(100), ""),
    ("Versendet_Am", Ty::Ts, ""),
];
const BESTELLUNG_CHECKS: &[&str] = &[
    "CHECK (Status IN ('Entwurf', 'versendet', 'storniert'))",
    // a sent document has its stored PDF
    "CHECK (Status <> 'versendet' OR (Datei IS NOT NULL AND Sha256 IS NOT NULL))",
];

/// v27: the lines of a purchase order; the snapshot is refreshed while the
/// document is a draft and fixed once it is sent.
const BESTELLUNGPOS: &[Col] = &[
    ("Bestellung_ID", Ty::Int, "NOT NULL"),
    ("Nr", Ty::Int, "NOT NULL"),
    // EleLa's order line (bestellen.ID, no foreign key)
    ("Bestellen_ID", Ty::Int, "NOT NULL"),
    ("Bezeichnung", Ty::Str(255), ""),
    // small print under the name as sent (manufacturer number, discount)
    ("Beschreibung", Ty::Str(255), ""),
    // the supplier's order number of the article
    ("ArtikelNr", Ty::Str(100), ""),
    // packs (VPE) as ordered, pieces per pack, unit text
    ("Menge", Ty::Qty, ""),
    ("VPE", Ty::Qty, ""),
    ("Einheit", Ty::Str(30), ""),
    // price per pack as offered, discount, line total (None: no price)
    ("Einzelpreis", Ty::Qty, ""),
    ("Rabatt", Ty::Pct, ""),
    ("Gesamt", Ty::Money, ""),
];

/// v27: what was sent when to whom (purchase orders by e-mail).
const BESTELLUNG_VERSAND: &[Col] = &[
    ("Bestellung_ID", Ty::Int, "NOT NULL"),
    ("Zeit", Ty::Ts, "NOT NULL"),
    ("An", Ty::Str(500), "NOT NULL"),
    ("Bcc", Ty::Str(250), ""),
    ("Absender", Ty::Str(250), ""),
    ("Betreff", Ty::Str(255), ""),
    ("Message_ID", Ty::Str(255), ""),
    ("Benutzer", Ty::Str(100), ""),
    ("Ok", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Fehler", Ty::Text, ""),
];

/// v29: mail accounts (`domain::mail_accounts`); no password column on purpose.
const MAILKONTO: &[Col] = &[
    // letters, digits, - and _: the ini section [Mail.<Kurzname>] of the password
    ("Kurzname", Ty::Str(32), "NOT NULL"),
    ("Bezeichnung", Ty::Str(100), ""),
    ("Absender_Email", Ty::Str(250), "NOT NULL"),
    ("Absender_Name", Ty::Str(100), ""),
    // empty: the local relay (localhost:25)
    ("Smtp_Server", Ty::Str(250), ""),
    ("Smtp_Port", Ty::Int, ""),
    // starttls | tls | none
    ("Smtp_Sicherheit", Ty::Str(10), "NOT NULL DEFAULT 'starttls'"),
    ("Smtp_Benutzer", Ty::Str(250), ""),
    ("Imap_Server", Ty::Str(250), ""),
    ("Imap_Port", Ty::Int, ""),
    ("Imap_Sicherheit", Ty::Str(10), "NOT NULL DEFAULT 'tls'"),
    ("Imap_Benutzer", Ty::Str(250), ""),
    ("Ordner_Gesendet", Ty::Str(250), ""),
    ("Ordner_Eingang", Ty::Str(250), ""),
    // comma separated purposes (domain::mail_accounts::PURPOSES), no CHECK
    ("Zwecke", Ty::Str(250), ""),
    // the default account (at most one, kept by the application)
    ("Standard", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Aktiv", Ty::Flag, "NOT NULL DEFAULT 1"),
];

const BANKKONTO: &[Col] = &[
    // NULL: the own company; else the address (customer) the account belongs to
    ("Adr_ID", Ty::Int, ""),
    ("Bezeichnung", Ty::Str(100), ""),
    // name of the bank
    ("Bank", Ty::Str(100), ""),
    ("Kontoinhaber", Ty::Str(100), ""),
    ("IBAN", Ty::Str(34), "NOT NULL"),
    ("BIC", Ty::Str(11), ""),
    // shown on invoices (ordered by Reihenfolge)
    ("Auf_Rechnung", Ty::Flag, "NOT NULL DEFAULT 1"),
    // the default account (at most one, kept by the application)
    ("Standard", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Aktiv", Ty::Flag, "NOT NULL DEFAULT 1"),
    ("Reihenfolge", Ty::Int, ""),
    ("Gueltig_Ab", Ty::Date, ""),
    ("Gueltig_Bis", Ty::Date, ""),
];

const KONTO_ZUORDNUNG: &[Col] = &[
    // free text: SKR03, SKR04; further charts are just rows with a new value
    ("Kontenrahmen", Ty::Str(20), "NOT NULL"),
    // booking case, e.g. erloese_19 (domain::sales_company::BOOKING_CASES)
    ("Buchungsfall", Ty::Str(40), "NOT NULL"),
    // account number; empty = not set
    ("Konto", Ty::Str(10), ""),
    ("Bezeichnung", Ty::Str(150), ""),
];

const UST_SATZ: &[Col] = &[
    // UNCL 5305: S, E, AE, K, G, Z …
    ("Kategorie", Ty::Str(4), "NOT NULL"),
    // normal | ermaessigt: two rates of one category valid at the same time
    ("Stufe", Ty::Str(20), "NOT NULL DEFAULT 'normal'"),
    ("Satz", Ty::Pct, "NOT NULL"),
    ("Gueltig_Ab", Ty::Date, "NOT NULL"),
    ("Gueltig_Bis", Ty::Date, ""),
    ("Bezeichnung", Ty::Str(100), ""),
];

const NUMMERNKREIS: &[Col] = &[
    // Rechnung | Gutschrift | Lieferschein
    ("Art", Ty::Str(20), "NOT NULL"),
    ("Jahr", Ty::Int, "NOT NULL"),
    ("Praefix", Ty::Str(10), "NOT NULL"),
    ("Letzte_Nr", Ty::Int, "NOT NULL DEFAULT 0"),
];

const RECHNUNG: &[Col] = &[
    ("Nummer", Ty::Str(30), ""),
    ("Art", Ty::Str(12), "NOT NULL DEFAULT 'Rechnung'"),
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'Entwurf'"),
    ("Datum", Ty::Date, ""),
    ("Leistung_Von", Ty::Date, ""),
    ("Leistung_Bis", Ty::Date, ""),
    ("Faellig", Ty::Date, ""),
    ("Waehrung", Ty::Str(3), "NOT NULL DEFAULT 'EUR'"),
    // customer: reference plus snapshot
    ("Adr_ID", Ty::Int, ""),
    ("Kunde_Name", Ty::Str(100), ""),
    ("Kunde_Zusatz", Ty::Str(100), ""),
    ("Kunde_Strasse", Ty::Str(100), ""),
    ("Kunde_PLZ", Ty::Str(20), ""),
    ("Kunde_Ort", Ty::Str(100), ""),
    ("Kunde_Land", Ty::Str(2), ""),
    ("Kunde_UStIdNr", Ty::Str(20), ""),
    // own company: the version used plus snapshot of the mandatory fields
    ("Firma_ID", Ty::Int, ""),
    ("Firma_Name", Ty::Str(100), ""),
    ("Firma_Strasse", Ty::Str(100), ""),
    ("Firma_PLZ", Ty::Str(20), ""),
    ("Firma_Ort", Ty::Str(100), ""),
    ("Firma_Land", Ty::Str(2), ""),
    ("Firma_Steuernummer", Ty::Str(30), ""),
    ("Firma_UStIdNr", Ty::Str(20), ""),
    ("Kleinunternehmer", Ty::Flag, "NOT NULL DEFAULT 0"),
    // origin offer (`kosten`), cancelled original (Storno → Rechnung)
    ("Kosten_ID", Ty::Int, ""),
    ("Bezug_ID", Ty::Int, ""),
    ("Summe_Netto", Ty::Money, ""),
    ("Summe_USt", Ty::Money, ""),
    ("Summe_Brutto", Ty::Money, ""),
    ("Datei", Ty::Str(500), ""),
    ("Sha256", Ty::Str(64), ""),
    ("Ausgestellt_Von", Ty::Str(100), ""),
    ("Ausgestellt_Am", Ty::Ts, ""),
    ("Bezahlt_Am", Ty::Date, ""),
    ("Bezahlt_Betrag", Ty::Money, ""),
    // v24: project (projekt.ID, no foreign key, as in EleLa), snapshots of the
    // customer number (adr.KundNr) and of the introduction text when issued
    ("Projekt_ID", Ty::Int, ""),
    ("Kunde_Nr", Ty::Str(30), ""),
    ("Einleitung", Ty::Text, ""),
];

const RECHNUNGPOS: &[Col] = &[
    ("Rechnung_ID", Ty::Int, "NOT NULL"),
    ("Nr", Ty::Int, "NOT NULL"),
    ("LieferscheinPos_ID", Ty::Int, ""),
    ("Bezeichnung", Ty::Str(255), "NOT NULL"),
    ("Beschreibung", Ty::Str(2000), ""),
    ("Menge", Ty::Qty, "NOT NULL"),
    // UN/ECE Rec 20: C62 piece, HUR hour …
    ("Einheit", Ty::Str(3), "NOT NULL DEFAULT 'C62'"),
    ("Einzelpreis", Ty::Qty, "NOT NULL"),
    // discount in percent
    ("Rabatt", Ty::Pct, ""),
    // snapshot of the rate applied (later rate changes never touch the line)
    ("USt_Satz", Ty::Pct, "NOT NULL"),
    ("USt_Kategorie", Ty::Str(4), "NOT NULL DEFAULT 'S'"),
    // the elager_ust_satz row the rate came from (informative; protects the row)
    ("UstSatz_ID", Ty::Int, ""),
    ("Netto", Ty::Money, "NOT NULL"),
    ("BauteilVariante_ID", Ty::Int, ""),
    ("ProjektPos_ID", Ty::Int, ""),
];

const LIEFERSCHEIN: &[Col] = &[
    ("Nummer", Ty::Str(30), ""),
    // Lieferung | Ruecklieferung (return, phase R2)
    ("Art", Ty::Str(20), "NOT NULL DEFAULT 'Lieferung'"),
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'Entwurf'"),
    // delivery date = date of supply
    ("Datum", Ty::Date, ""),
    ("Adr_ID", Ty::Int, ""),
    ("Kunde_Name", Ty::Str(100), ""),
    ("Kunde_Zusatz", Ty::Str(100), ""),
    ("Kunde_Strasse", Ty::Str(100), ""),
    ("Kunde_PLZ", Ty::Str(20), ""),
    ("Kunde_Ort", Ty::Str(100), ""),
    ("Kunde_Land", Ty::Str(2), ""),
    ("Liefer_Name", Ty::Str(100), ""),
    ("Liefer_Zusatz", Ty::Str(100), ""),
    ("Liefer_Strasse", Ty::Str(100), ""),
    ("Liefer_PLZ", Ty::Str(20), ""),
    ("Liefer_Ort", Ty::Str(100), ""),
    ("Liefer_Land", Ty::Str(2), ""),
    ("Kosten_ID", Ty::Int, ""),
    ("Rechnung_ID", Ty::Int, ""),
    ("Datei", Ty::Str(500), ""),
    ("Sha256", Ty::Str(64), ""),
    ("Ausgeliefert_Von", Ty::Str(100), ""),
    ("Ausgeliefert_Am", Ty::Ts, ""),
];

const LIEFERSCHEINPOS: &[Col] = &[
    ("Lieferschein_ID", Ty::Int, "NOT NULL"),
    ("Nr", Ty::Int, "NOT NULL"),
    // Geraet | Bauteil | Arbeitszeit | Freitext
    ("Art", Ty::Str(12), "NOT NULL DEFAULT 'Freitext'"),
    ("Bezeichnung", Ty::Str(255), "NOT NULL"),
    ("Menge", Ty::Qty, "NOT NULL"),
    ("Einheit", Ty::Str(3), "NOT NULL DEFAULT 'C62'"),
    ("BauteilVariante_ID", Ty::Int, ""),
    ("BauteilKiste_ID", Ty::Int, ""),
    ("ProjektEinzel_ID", Ty::Int, ""),
    // the bauteilbewegung row written on delivery
    ("Bewegung_GUID", Ty::Str(38), ""),
    // price suggestion for the invoice
    ("Preis", Ty::Qty, ""),
];

const RECHNUNG_CHECKS: &[&str] = &[
    "CHECK (Art IN ('Rechnung', 'Gutschrift', 'Storno'))",
    "CHECK (Status IN ('Entwurf', 'ausgestellt', 'bezahlt', 'storniert'))",
    // an issued document has its number
    "CHECK (Status = 'Entwurf' OR Nummer IS NOT NULL)",
];
const LIEFERSCHEIN_CHECKS: &[&str] = &[
    "CHECK (Art IN ('Lieferung', 'Ruecklieferung'))",
    "CHECK (Status IN ('Entwurf', 'ausgeliefert', 'berechnet', 'storniert'))",
    "CHECK (Status = 'Entwurf' OR Nummer IS NOT NULL)",
    // invoiced exactly while it names its invoice
    "CHECK ((Status = 'berechnet' AND Rechnung_ID IS NOT NULL) OR (Status <> 'berechnet' AND Rechnung_ID IS NULL))",
];
const LIEFERSCHEINPOS_CHECKS: &[&str] = &["CHECK (Art IN ('Geraet', 'Bauteil', 'Arbeitszeit', 'Freitext'))"];
const UST_SATZ_CHECKS: &[&str] = &["CHECK (Satz >= 0)", "CHECK (Gueltig_Bis IS NULL OR Gueltig_Bis >= Gueltig_Ab)"];

/// SQLite keeps any text in a DATE column; the validity dates are compared as
/// text, so they must be real dates in `YYYY-MM-DD`.
fn sqlite_dates(b: Backend, cols: &[&str]) -> Vec<&'static str> {
    if b != Backend::Sqlite {
        return Vec::new();
    }
    cols.iter()
        .map(|c| match *c {
            "Gueltig_Ab" => "CHECK (Gueltig_Ab = date(Gueltig_Ab))",
            "Gueltig_Bis" => "CHECK (Gueltig_Bis IS NULL OR Gueltig_Bis = date(Gueltig_Bis))",
            _ => unreachable!("no date check for {c}"),
        })
        .collect()
}

pub(super) fn create_table(b: Backend, name: &str, cols: &[Col], checks: &[&str]) -> String {
    let mut parts: Vec<String> = STAMP
        .iter()
        .chain(cols)
        .map(|(n, t, extra)| format!("{n} {}{}{extra}", t.sql(b), if extra.is_empty() { "" } else { " " }))
        .collect();
    parts.extend(checks.iter().map(|c| c.to_string()));
    // default collation on purpose: with utf8mb4_bin the driver reports the
    // columns as binary and ElagER's row decoder reads them as BLOBs. `differs`
    // compares the bytes instead (case, accents, trailing spaces).
    let cs = if b == Backend::MySql { " DEFAULT CHARSET=utf8mb4" } else { "" };
    format!("CREATE TABLE IF NOT EXISTS {name} ({}){cs}", parts.join(", "))
}

pub(super) fn index(b: Backend, unique: bool, name: &str, table: &str, cols: &str) -> String {
    let u = if unique { "UNIQUE " } else { "" };
    match b {
        Backend::MySql => format!("{TRY}CREATE {u}INDEX {name} ON {table} ({cols})"),
        _ => format!("CREATE {u}INDEX IF NOT EXISTS {name} ON {table} ({cols})"),
    }
}

/// NULL-safe "column differs between OLD and NEW". MySQL/MariaDB compare the
/// bytes: the column collation would take a change of case, accents or
/// trailing spaces for "equal".
pub(super) fn differs(b: Backend, c: &str) -> String {
    match b {
        Backend::Sqlite => format!("NEW.{c} IS NOT OLD.{c}"),
        Backend::Postgres => format!("NEW.{c} IS DISTINCT FROM OLD.{c}"),
        Backend::MySql => format!("NOT (CAST(NEW.{c} AS BINARY) <=> CAST(OLD.{c} AS BINARY))"),
    }
}

/// True if any column of `cols` other than `free` (and the stamp columns
/// AendDatum, IDGUIDT, and IDGUID while it is still NULL) differs.
pub(super) fn protected_changed(b: Backend, cols: &[Col], free: &[&str]) -> String {
    let mut terms = vec![differs(b, "ID"), format!("(OLD.IDGUID IS NOT NULL AND {})", differs(b, "IDGUID"))];
    terms.extend(cols.iter().map(|c| c.0).filter(|c| !free.contains(c)).map(|c| differs(b, c)));
    format!("({})", terms.join(" OR "))
}

/// One lock rule: condition under which `event` is refused, and the message.
/// `lock`: rows (table, ID expression) read with a share lock before the
/// condition is evaluated (PostgreSQL, MySQL/MariaDB; SQLite holds the
/// database write lock anyway), so a concurrent change of those rows is waited
/// for and seen.
pub(super) struct Rule {
    event: &'static str,
    when: String,
    msg: &'static str,
    lock: Vec<(String, String)>,
}

impl Rule {
    pub(super) fn new(event: &'static str, when: impl Into<String>, msg: &'static str) -> Rule {
        Rule { event, when: when.into(), msg, lock: Vec::new() }
    }
}

const MSG_RE: &str = "Rechnung ist ausgestellt und gesperrt (GoBD): nur bezahlt, storniert und Zahlung sind änderbar";
const MSG_REPOS: &str = "Position einer ausgestellten Rechnung ist gesperrt (GoBD)";
const MSG_LS: &str = "Lieferschein ist ausgeliefert und gesperrt: nur berechnet und storniert sind möglich";
const MSG_LSPOS: &str = "Position eines ausgelieferten Lieferscheins ist gesperrt";
pub(super) const MSG_NEW_DRAFT: &str = "Ein neuer Beleg beginnt als Entwurf (Status Entwurf)";
const MSG_DRAFT_LINES: &str = "Entwurf hat noch Positionen: erst die Positionen löschen";
const MSG_LS_INVOICE: &str = "Lieferschein: berechnet nur mit gültiger Rechnung, zurück nur nach Storno der Rechnung";
const MSG_UST_OVERLAP: &str = "USt-Satz überschneidet sich mit einem Zeitraum derselben Kategorie und Stufe";
const MSG_UST_USED: &str = "USt-Satz ist schon in Rechnungen verwendet: nur Gültig bis und Bezeichnung sind änderbar";
const MSG_UST_ID: &str = "USt-Satz mit dieser ID besteht bereits";
const MSG_NK: &str = "Nummernkreis ist in Gebrauch: Nummer nicht verringerbar, Art/Jahr fest, Löschen nicht möglich";
const MSG_STD: &str = "Es gibt schon ein Standardkonto: höchstens eines je Inhaber";
const MSG_FS: &str = "Festschreibung ist schon gewählt und nicht mehr änderbar";
const MSG_FS_VAL: &str = "Festschreibung: manuell (ohne Frist) oder automatisch mit Frist von 1 bis 3650 Tagen";
pub(super) const MSG_VERSAND: &str = "Versandprotokoll ist unveränderlich: Einträge werden weder geändert noch gelöscht";
const MSG_BE: &str = "Bestellung ist versendet oder storniert und gesperrt: keine Änderung mehr möglich";
const MSG_BE_NR: &str = "Die Nummer einer Bestellung ist fest";
const MSG_BE_DEL: &str = "Bestellungen werden nicht gelöscht (lückenlose Nummern): stornieren";
const MSG_BEPOS: &str = "Position einer versendeten oder stornierten Bestellung ist gesperrt";
const MSG_NK_PREFIX: &str = "Präfix wird im selben Jahr schon von Rechnungen oder Gutschriften benutzt";

/// Rules shared by both document headers (`table` with its lines `lines`/`fk`):
/// a new document is a draft; a draft with lines cannot be deleted; no INSERT
/// or UPDATE may take the ID or number of a locked document. The last rule
/// matters on SQLite: `INSERT OR REPLACE`/`UPDATE OR REPLACE` delete the
/// conflicting row without firing DELETE triggers.
pub(super) fn header_rules(table: &str, lines: &str, fk: &str, msg: &'static str) -> Vec<Rule> {
    let taken = |not_self: &str| {
        format!(
            "EXISTS (SELECT 1 FROM {table} o WHERE (o.ID = NEW.ID OR o.Nummer = NEW.Nummer) AND o.Status <> 'Entwurf'{not_self})"
        )
    };
    vec![
        Rule::new("INSERT", "NEW.Status <> 'Entwurf'", MSG_NEW_DRAFT),
        Rule::new("INSERT", taken(""), msg),
        Rule::new("UPDATE", taken(" AND o.ID <> OLD.ID"), msg),
        Rule::new("DELETE", format!("OLD.Status = 'Entwurf' AND EXISTS (SELECT 1 FROM {lines} x WHERE x.{fk} = OLD.ID)"), MSG_DRAFT_LINES),
    ]
}

fn rechnung_rules(b: Backend) -> Vec<Rule> {
    let changed = protected_changed(b, RECHNUNG, &["Status", "Bezahlt_Am", "Bezahlt_Betrag"]);
    let pay_changed = format!("({} OR {})", differs(b, "Bezahlt_Am"), differs(b, "Bezahlt_Betrag"));
    let upd = format!(
        "OLD.Status <> 'Entwurf' AND ({changed} \
         OR NOT (NEW.Status = OLD.Status \
                 OR (OLD.Status = 'ausgestellt' AND NEW.Status IN ('bezahlt', 'storniert')) \
                 OR (OLD.Status = 'bezahlt' AND NEW.Status IN ('storniert', 'ausgestellt'))) \
         OR (OLD.Status NOT IN ('ausgestellt', 'bezahlt') AND {pay_changed}))"
    );
    let mut v = vec![Rule::new("UPDATE", upd, MSG_RE), Rule::new("DELETE", "OLD.Status <> 'Entwurf'", MSG_RE)];
    v.extend(header_rules("elager_rechnung", "elager_rechnungpos", "Rechnung_ID", MSG_RE));
    v
}

/// Delivery note: the status rules, and the link to the invoice. → berechnet
/// needs an existing invoice that is a draft or issued (R1 issues the invoice
/// and marks its delivery notes in one transaction, in either order); back to
/// ausgeliefert only while that invoice is no longer valid (storniert, a
/// draft, or gone – a discarded draft must not keep the note invoiced).
fn lieferschein_rules(b: Backend) -> Vec<Rule> {
    let changed = protected_changed(b, LIEFERSCHEIN, &["Status", "Rechnung_ID"]);
    let inv_changed = differs(b, "Rechnung_ID");
    let upd = format!(
        "OLD.Status <> 'Entwurf' AND ({changed} \
         OR NOT ((NEW.Status = OLD.Status AND NOT {inv_changed}) \
                 OR (OLD.Status = 'ausgeliefert' AND NEW.Status = 'berechnet') \
                 OR (OLD.Status = 'ausgeliefert' AND NEW.Status = 'storniert' AND NOT {inv_changed}) \
                 OR (OLD.Status = 'berechnet' AND NEW.Status = 'ausgeliefert')))"
    );
    let invoice = |cond: &str| {
        format!("EXISTS (SELECT 1 FROM elager_rechnung r WHERE r.ID = {cond})")
    };
    let to_invoiced = format!(
        "NEW.Status = 'berechnet' AND OLD.Status <> 'berechnet' AND NOT {}",
        invoice("NEW.Rechnung_ID AND r.Status IN ('Entwurf', 'ausgestellt')")
    );
    let back = format!(
        "OLD.Status = 'berechnet' AND NEW.Status = 'ausgeliefert' AND {}",
        invoice("OLD.Rechnung_ID AND r.Status IN ('ausgestellt', 'bezahlt')")
    );
    let mut link = Rule::new("UPDATE", format!("({to_invoiced}) OR ({back})"), MSG_LS_INVOICE);
    link.lock = ["NEW", "OLD"].iter().map(|r| ("elager_rechnung".to_string(), format!("{r}.Rechnung_ID"))).collect();
    let mut v = vec![Rule::new("UPDATE", upd, MSG_LS), Rule::new("DELETE", "OLD.Status <> 'Entwurf'", MSG_LS), link];
    v.extend(header_rules("elager_lieferschein", "elager_lieferscheinpos", "Lieferschein_ID", MSG_LS));
    v
}

/// Lines (`table`) of a document `parent` (foreign key `fk`) that is no draft
/// are locked. The parent row is share-locked first, so a line cannot slip into
/// a document being issued concurrently (R1 must lock the document FOR UPDATE
/// while issuing). On SQLite `INSERT OR REPLACE`/`UPDATE OR REPLACE` must not
/// take over the ID of a locked line (no DELETE trigger fires there).
pub(super) fn line_rules(table: &str, parent: &str, fk: &str, msg: &'static str) -> Vec<Rule> {
    let locked = |rec: &str| format!("EXISTS (SELECT 1 FROM {parent} p WHERE p.ID = {rec}.{fk} AND p.Status <> 'Entwurf')");
    let taken = |not_self: &str| {
        format!(
            "EXISTS (SELECT 1 FROM {table} x JOIN {parent} p ON p.ID = x.{fk} WHERE x.ID = NEW.ID AND p.Status <> 'Entwurf'{not_self})"
        )
    };
    let lock = |recs: &[&str]| recs.iter().map(|r| (parent.to_string(), format!("{r}.{fk}"))).collect::<Vec<_>>();
    let mut ins = Rule::new("INSERT", format!("{} OR {}", locked("NEW"), taken("")), msg);
    ins.lock = lock(&["NEW"]);
    let mut upd = Rule::new("UPDATE", format!("{} OR {} OR {}", locked("OLD"), locked("NEW"), taken(" AND x.ID <> OLD.ID")), msg);
    upd.lock = lock(&["OLD", "NEW"]);
    let mut del = Rule::new("DELETE", locked("OLD"), msg);
    del.lock = lock(&["OLD"]);
    vec![ins, upd, del]
}

fn ust_satz_rules(b: Backend) -> Vec<Rule> {
    let other = match b {
        Backend::Sqlite => "r.ID IS NOT NEW.ID",
        Backend::Postgres => "r.ID IS DISTINCT FROM NEW.ID",
        Backend::MySql => "NOT (r.ID <=> NEW.ID)",
    };
    // open end: a typed date where the database has one
    let end = if b == Backend::Sqlite { "'9999-12-31'" } else { "DATE '9999-12-31'" };
    let overlap = format!(
        "EXISTS (SELECT 1 FROM elager_ust_satz r WHERE r.Kategorie = NEW.Kategorie AND r.Stufe = NEW.Stufe AND {other} \
         AND r.Gueltig_Ab <= COALESCE(NEW.Gueltig_Bis, {end}) AND COALESCE(r.Gueltig_Bis, {end}) >= NEW.Gueltig_Ab)"
    );
    let used = "EXISTS (SELECT 1 FROM elager_rechnungpos p WHERE p.UstSatz_ID = OLD.ID)";
    let key_changed = ["ID", "Kategorie", "Stufe", "Satz", "Gueltig_Ab"].iter().map(|c| differs(b, c)).collect::<Vec<_>>().join(" OR ");
    vec![
        // an INSERT OR REPLACE (SQLite) would replace the row without DELETE trigger
        Rule::new("INSERT", "EXISTS (SELECT 1 FROM elager_ust_satz r WHERE r.ID = NEW.ID)", MSG_UST_ID),
        Rule::new("UPDATE", "EXISTS (SELECT 1 FROM elager_ust_satz r WHERE r.ID = NEW.ID AND r.ID <> OLD.ID)", MSG_UST_ID),
        Rule::new("INSERT", overlap.clone(), MSG_UST_OVERLAP),
        Rule::new("UPDATE", overlap, MSG_UST_OVERLAP),
        Rule::new("UPDATE", format!("{used} AND ({key_changed})"), MSG_UST_USED),
        Rule::new("DELETE", used, MSG_UST_USED),
    ]
}

/// `elager_nummernkreis`: a range in use (Letzte_Nr > 0) never goes back, keeps
/// kind, year and ID and is not deleted; invoices and credit notes of one year
/// never share a prefix (both write `elager_rechnung.Nummer`). On SQLite an
/// INSERT may not take the ID or (Art, Jahr) of an existing range (`INSERT OR
/// REPLACE` would reset it); elsewhere `next_number`'s `ON CONFLICT DO NOTHING`
/// / `ON DUPLICATE KEY UPDATE` must reach the conflict handling, and REPLACE
/// fires DELETE triggers.
fn nummernkreis_rules(b: Backend) -> Vec<Rule> {
    let keys = ["ID", "Art", "Jahr"].iter().map(|c| differs(b, c)).collect::<Vec<_>>().join(" OR ");
    let prefix = |not_self: &str| {
        format!(
            "NEW.Art IN ('Rechnung', 'Gutschrift') AND EXISTS (SELECT 1 FROM elager_nummernkreis k WHERE k.Jahr = NEW.Jahr \
             AND k.Art IN ('Rechnung', 'Gutschrift') AND k.Art <> NEW.Art AND k.Praefix = NEW.Praefix{not_self})"
        )
    };
    let mut v = vec![
        Rule::new("UPDATE", format!("OLD.Letzte_Nr > 0 AND (NEW.Letzte_Nr < OLD.Letzte_Nr OR {keys})"), MSG_NK),
        Rule::new("DELETE", "OLD.Letzte_Nr > 0", MSG_NK),
        Rule::new("INSERT", prefix(""), MSG_NK_PREFIX),
        Rule::new("UPDATE", prefix(" AND k.ID <> OLD.ID"), MSG_NK_PREFIX),
    ];
    if b == Backend::Sqlite {
        v.push(Rule::new(
            "INSERT",
            "EXISTS (SELECT 1 FROM elager_nummernkreis k WHERE k.ID = NEW.ID OR (k.Art = NEW.Art AND k.Jahr = NEW.Jahr))",
            MSG_NK,
        ));
        v.push(Rule::new(
            "UPDATE",
            "EXISTS (SELECT 1 FROM elager_nummernkreis k WHERE k.ID <> OLD.ID AND (k.ID = NEW.ID OR (k.Art = NEW.Art AND k.Jahr = NEW.Jahr)))",
            MSG_NK,
        ));
    }
    v
}

/// `elager_firma`: the period-lock mode (`Festschreibung_Art`,
/// `Festschreibung_Frist_Tage`) is chosen exactly once. While NULL it may be
/// set; once set no row may change or clear it, a new version must carry the
/// same value, and the last row holding it cannot be deleted.
fn firma_rules(b: Backend) -> Vec<Rule> {
    let ne = |a: &str, c: &str| match b {
        Backend::Sqlite => format!("{a}.{c} IS NOT NEW.{c}"),
        Backend::Postgres => format!("{a}.{c} IS DISTINCT FROM NEW.{c}"),
        Backend::MySql => format!("NOT (CAST({a}.{c} AS BINARY) <=> CAST(NEW.{c} AS BINARY))"),
    };
    let fixed = format!("OLD.Festschreibung_Art IS NOT NULL AND ({} OR {})", ne("OLD", "Festschreibung_Art"), ne("OLD", "Festschreibung_Frist_Tage"));
    let other = |not_self: &str| {
        format!(
            "EXISTS (SELECT 1 FROM elager_firma f WHERE f.Festschreibung_Art IS NOT NULL{not_self} AND ({} OR {}))",
            ne("f", "Festschreibung_Art"),
            ne("f", "Festschreibung_Frist_Tage")
        )
    };
    let bad = "NEW.Festschreibung_Art IS NOT NULL AND NOT ((NEW.Festschreibung_Art = 'manuell' AND NEW.Festschreibung_Frist_Tage IS NULL) \
               OR (NEW.Festschreibung_Art = 'automatisch' AND COALESCE(NEW.Festschreibung_Frist_Tage, 0) BETWEEN 1 AND 3650)) \
               OR (NEW.Festschreibung_Art IS NULL AND NEW.Festschreibung_Frist_Tage IS NOT NULL)";
    vec![
        Rule::new("INSERT", bad, MSG_FS_VAL),
        Rule::new("INSERT", other(""), MSG_FS),
        Rule::new("UPDATE", bad, MSG_FS_VAL),
        Rule::new("UPDATE", fixed, MSG_FS),
        Rule::new("UPDATE", other(" AND f.ID <> OLD.ID"), MSG_FS),
        Rule::new(
            "DELETE",
            "OLD.Festschreibung_Art IS NOT NULL AND NOT EXISTS (SELECT 1 FROM elager_firma f WHERE f.ID <> OLD.ID AND f.Festschreibung_Art IS NOT NULL)",
            MSG_FS,
        ),
    ]
}

/// `elager_bankkonto`: at most one default account per owner (own company:
/// `Adr_ID` NULL). SQLite and PostgreSQL also have a partial unique index.
fn bankkonto_rules() -> Vec<Rule> {
    let same = "COALESCE(k.Adr_ID, 0) = COALESCE(NEW.Adr_ID, 0)";
    vec![
        Rule::new("INSERT", format!("NEW.Standard = 1 AND EXISTS (SELECT 1 FROM elager_bankkonto k WHERE k.Standard = 1 AND {same})"), MSG_STD),
        Rule::new(
            "UPDATE",
            format!("NEW.Standard = 1 AND EXISTS (SELECT 1 FROM elager_bankkonto k WHERE k.Standard = 1 AND k.ID <> OLD.ID AND {same})"),
            MSG_STD,
        ),
    ]
}

/// A send log (`elager_rechnung_versand`, `elager_bestellung_versand`):
/// append-only (the stamp columns may follow).
pub(super) fn versand_rules(b: Backend, cols: &[Col]) -> Vec<Rule> {
    vec![Rule::new("UPDATE", protected_changed(b, cols, &[]), MSG_VERSAND), Rule::new("DELETE", "1 = 1", MSG_VERSAND)]
}

/// `elager_bestellung` (v27): a new document is a draft; once it is versendet
/// or storniert no column changes; the number never changes; no row is
/// deleted (numbers stay gap-free); no INSERT/UPDATE takes the ID or number
/// of another row (SQLite's `INSERT OR REPLACE` would delete it silently).
fn bestellung_rules(b: Backend) -> Vec<Rule> {
    let taken = |not_self: &str| format!("EXISTS (SELECT 1 FROM elager_bestellung o WHERE (o.ID = NEW.ID OR o.Nummer = NEW.Nummer){not_self})");
    vec![
        Rule::new("UPDATE", format!("OLD.Status <> 'Entwurf' AND {}", protected_changed(b, BESTELLUNG, &[])), MSG_BE),
        Rule::new("UPDATE", differs(b, "Nummer"), MSG_BE_NR),
        Rule::new("UPDATE", taken(" AND o.ID <> OLD.ID"), MSG_BE_NR),
        Rule::new("INSERT", "NEW.Status <> 'Entwurf'", MSG_NEW_DRAFT),
        Rule::new("INSERT", taken(""), MSG_BE_NR),
        Rule::new("DELETE", "1 = 1", MSG_BE_DEL),
    ]
}

/// Name of the lock trigger (and PostgreSQL function) of `table` for `event`.
fn lock_name(table: &str, event: &str, n: usize) -> String {
    let e = match event {
        "INSERT" => "bi",
        "UPDATE" => "bu",
        _ => "bd",
    };
    if n == 0 {
        format!("{table}_lock_{e}")
    } else {
        format!("{table}_lock_{e}{n}")
    }
}

/// BEFORE triggers raising `msg` when `when` holds.
pub(super) fn lock_triggers(b: Backend, table: &str, rules: &[Rule]) -> Vec<String> {
    let mut v = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for r in rules {
        let n = seen.iter().filter(|e| **e == r.event).count();
        seen.push(r.event);
        let name = lock_name(table, r.event, n);
        let Rule { event, when, msg, lock } = r;
        match b {
            Backend::Sqlite => {
                v.push(format!("DROP TRIGGER IF EXISTS {name}"));
                v.push(format!(
                    "CREATE TRIGGER {name} BEFORE {event} ON {table} FOR EACH ROW WHEN {when} BEGIN SELECT RAISE(ABORT, '{msg}'); END"
                ));
            }
            Backend::Postgres => {
                let ret = if *event == "DELETE" { "OLD" } else { "NEW" };
                let locks: String =
                    lock.iter().map(|(t, id)| format!("  PERFORM 1 FROM {t} WHERE ID = {id} FOR SHARE;\n")).collect();
                v.push(format!(
                    "CREATE OR REPLACE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $f$\n\
                     BEGIN\n{locks}  IF {when} THEN\n    RAISE EXCEPTION '{msg}' USING ERRCODE = 'check_violation';\n  END IF;\n  RETURN {ret};\nEND\n$f$"
                ));
                v.push(format!("DROP TRIGGER IF EXISTS {name} ON {table}"));
                v.push(format!("CREATE TRIGGER {name} BEFORE {event} ON {table} FOR EACH ROW EXECUTE FUNCTION {name}()"));
            }
            Backend::MySql => {
                let locks: String = if lock.is_empty() {
                    String::new()
                } else {
                    let mut s = "DECLARE elager_n INT; ".to_string();
                    for (t, id) in lock {
                        s.push_str(&format!("SELECT COUNT(*) INTO elager_n FROM {t} WHERE ID = {id} LOCK IN SHARE MODE; "));
                    }
                    s
                };
                v.push(format!("DROP TRIGGER IF EXISTS {name}"));
                v.push(format!(
                    "CREATE TRIGGER {name} BEFORE {event} ON {table} FOR EACH ROW BEGIN {locks}\
                     IF {when} THEN SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = '{msg}'; END IF; END"
                ));
            }
        }
    }
    v
}

/// Stamp/audit triggers of the sales tables (dropped first: idempotent).
fn stamp_triggers(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    match b {
        Backend::Sqlite => {
            for t in SALES_TABLES {
                for s in ["ai", "au", "ad"] {
                    v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"));
                }
                v.extend(sqlite_stamp_triggers(t));
            }
        }
        Backend::Postgres => {
            v.push(pg_stamp_fn(PG_STAMP_FN));
            v.push(pg_audit_fn(PG_AUDIT_FN));
            for t in SALES_TABLES {
                v.push(format!("DROP TRIGGER IF EXISTS elager_stamp_{t} ON {t}"));
                v.push(format!("CREATE TRIGGER elager_stamp_{t} BEFORE INSERT OR UPDATE ON {t} FOR EACH ROW EXECUTE FUNCTION {PG_STAMP_FN}()"));
                v.push(format!("DROP TRIGGER IF EXISTS elager_audit_{t} ON {t}"));
                v.push(format!(
                    "CREATE TRIGGER elager_audit_{t} AFTER INSERT OR UPDATE OR DELETE ON {t} FOR EACH ROW EXECUTE FUNCTION {PG_AUDIT_FN}()"
                ));
            }
        }
        Backend::MySql => {
            for t in SALES_TABLES {
                for s in ["bi", "bu", "ai", "au", "ad"] {
                    v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"));
                }
                v.extend(mysql_stamp_triggers(t));
            }
        }
    }
    v
}

/// Statements that remove the stamp/audit triggers of the sales tables
/// (uninstall); tables and lock triggers stay.
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    let mut v: Vec<String> = match b {
        Backend::Sqlite => SALES_TABLES
            .iter()
            .flat_map(|t| ["ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}")))
            .collect(),
        // CASCADE drops the triggers (works without the tables)
        Backend::Postgres => [PG_STAMP_FN, PG_AUDIT_FN].iter().map(|f| format!("DROP FUNCTION IF EXISTS {f}() CASCADE")).collect(),
        Backend::MySql => SALES_TABLES
            .iter()
            .flat_map(|t| ["bi", "bu", "ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}")))
            .collect(),
    };
    // the cleanup trigger on EleLa's adr
    for t in [ADR_BANK_TRIGGER, ADR_EMAIL_TRIGGER] {
        v.push(match b {
            Backend::Postgres => format!("DROP FUNCTION IF EXISTS {t}() CASCADE"),
            _ => format!("DROP TRIGGER IF EXISTS {t}"),
        });
    }
    v
}

/// The VAT rates seeded once (marker [`VAT_SEEDED`], and only into an empty
/// table): category `S`, 19 % since
/// 2007-01-01 and 7 % since 1983-07-01, open-ended. The only place these rates
/// exist; a later change (e.g. a temporary rate) is new rows in the table.
fn vat_seed(b: Backend) -> Vec<String> {
    let date = |d: &str| if b == Backend::Sqlite { format!("'{d}'") } else { format!("DATE '{d}'") };
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{VAT_SEEDED}')");
    let rows = [("normal", "19.00", "2007-01-01", "Regelsatz"), ("ermaessigt", "7.00", "1983-07-01", "ermäßigter Satz")]
        .iter()
        .map(|(stufe, satz, ab, bez)| format!("SELECT 'S' AS k, '{stufe}' AS st, {satz} AS sz, {} AS ab, '{bez}' AS bz{dual}", date(ab)))
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    vec![
        // one statement for all rows: `--purge` drops elager_meta with the marker
        // but keeps the rates, so never seed into a table that has rows
        format!(
            "INSERT INTO elager_ust_satz (Kategorie, Stufe, Satz, Gueltig_Ab, Bezeichnung) \
             SELECT k, st, sz, ab, bz FROM ({rows}) seed WHERE {todo} AND NOT EXISTS (SELECT 1 FROM elager_ust_satz)"
        ),
        format!("INSERT INTO elager_meta (name, val, txt) SELECT '{VAT_SEEDED}', 1, 'USt-Sätze angelegt'{dual} WHERE {todo}"),
    ]
}

/// Seeds the built-in charts of accounts (`data/kontenrahmen/*.csv`, see
/// `domain::sales_company::CHART_FILES`): each chart once (marker
/// `ACCOUNTS_SEEDED:<chart>` in `elager_meta`) and only while the table has no
/// row of that chart, so a user's change or deletion survives every upgrade and
/// a chart added to ElagER later is seeded by the next upgrade.
fn account_seed(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let q = |s: &str| s.replace('\'', "''");
    let rows = crate::domain::sales_company::builtin_accounts();
    let mut charts: Vec<String> = rows.iter().map(|r| r.kontenrahmen.clone()).collect();
    charts.dedup();
    let mut v = vec![];
    for chart in charts {
        let marker = q(&format!("{ACCOUNTS_SEEDED}:{chart}"));
        let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{marker}')");
        let sel = rows
            .iter()
            .filter(|r| r.kontenrahmen == chart)
            .map(|r| {
                let opt = |o: &Option<String>| o.as_deref().map(|s| format!("'{}'", q(s))).unwrap_or_else(|| "NULL".into());
                // MySQL casts to CHAR(n), not VARCHAR(n)
                let ty = if b == Backend::MySql { "CHAR" } else { "VARCHAR" };
                format!(
                    "SELECT '{}' AS kr, '{}' AS bf, CAST({} AS {ty}(10)) AS kt, CAST({} AS {ty}(150)) AS bz{dual}",
                    q(&r.kontenrahmen),
                    q(&r.buchungsfall),
                    opt(&r.konto),
                    opt(&r.bezeichnung)
                )
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        v.push(format!(
            "INSERT INTO elager_konto_zuordnung (Kontenrahmen, Buchungsfall, Konto, Bezeichnung) \
             SELECT kr, bf, kt, bz FROM ({sel}) seed WHERE {todo} AND NOT EXISTS (SELECT 1 FROM elager_konto_zuordnung WHERE Kontenrahmen = '{}')",
            q(&chart)
        ));
        v.push(format!("INSERT INTO elager_meta (name, val, txt) SELECT '{marker}', 1, 'Kontenrahmen angelegt'{dual} WHERE {todo}"));
    }
    v
}

/// Columns v24 to v27 add to tables created before (table, column, type).
const V24_COLUMNS: &[(&str, &str, &str)] = &[
    ("elager_firma", "Kontenrahmen", "VARCHAR(20) NOT NULL DEFAULT 'SKR03'"),
    ("elager_firma", "Festschreibung_Art", "VARCHAR(20)"),
    ("elager_firma", "Festschreibung_Frist_Tage", "INTEGER"),
    ("elager_firma", "Einleitung", "TEXT"),
    ("elager_firma", "Einleitung_Gutschrift", "TEXT"),
    ("elager_rechnung", "Projekt_ID", "INTEGER"),
    ("elager_rechnung", "Kunde_Nr", "VARCHAR(30)"),
    ("elager_rechnung", "Einleitung", "TEXT"),
    // v25
    ("elager_firma", "Mail_Betreff_Rechnung", "VARCHAR(255)"),
    ("elager_firma", "Mail_Text_Rechnung", "TEXT"),
    ("elager_firma", "Mail_Betreff_Erinnerung", "VARCHAR(255)"),
    ("elager_firma", "Mail_Text_Erinnerung", "TEXT"),
    // v26
    ("elager_adr_email", "Anrede", "VARCHAR(10)"),
    ("elager_adr_email", "Vorname", "VARCHAR(50)"),
    ("elager_adr_email", "Nachname", "VARCHAR(50)"),
    ("elager_adr_email", "Du", "SMALLINT NOT NULL DEFAULT 0"),
    // v27
    ("elager_firma", "Mail_Betreff_Bestellung", "VARCHAR(255)"),
    ("elager_firma", "Mail_Text_Bestellung", "TEXT"),
];

/// v24: the columns of [`V24_COLUMNS`] on tables created by v23 (before the
/// lock triggers, which name them, are created again).
fn columns_v24(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for (t, c, ty) in V24_COLUMNS {
        match b {
            Backend::Postgres => v.push(format!("ALTER TABLE {t} ADD COLUMN IF NOT EXISTS {c} {ty}")),
            _ => v.push(format!("{TRY}ALTER TABLE {t} ADD COLUMN {c} {ty}")),
        }
    }
    if b != Backend::Postgres {
        for t in ["elager_firma", "elager_rechnung", "elager_adr_email"] {
            let cols: Vec<&str> = V24_COLUMNS.iter().filter(|x| x.0 == t).map(|x| x.1).collect();
            v.push(format!(
                "{CHECK}Spalten von {t} fehlen nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT {} FROM {t} WHERE 1 = 0",
                cols.join(", ")
            ));
        }
    }
    v
}

/// All statements of v23 to v29 (each idempotent).
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![
        create_table(b, "elager_firma", FIRMA, &sqlite_dates(b, &["Gueltig_Ab"])),
        index(b, true, "elager_firma_ux", "elager_firma", "Gueltig_Ab"),
        create_table(b, "elager_ust_satz", UST_SATZ, &[UST_SATZ_CHECKS, &sqlite_dates(b, &["Gueltig_Ab", "Gueltig_Bis"])].concat()),
        index(b, false, "elager_ust_satz_ix", "elager_ust_satz", "Kategorie, Stufe, Gueltig_Ab"),
        create_table(b, "elager_nummernkreis", NUMMERNKREIS, &[]),
        index(b, true, "elager_nummernkreis_ux", "elager_nummernkreis", "Art, Jahr"),
        create_table(b, "elager_rechnung", RECHNUNG, RECHNUNG_CHECKS),
        index(b, true, "elager_rechnung_nr_ux", "elager_rechnung", "Nummer"),
        index(b, false, "elager_rechnung_adr_ix", "elager_rechnung", "Adr_ID"),
        create_table(b, "elager_rechnungpos", RECHNUNGPOS, &[]),
        index(b, false, "elager_rechnungpos_ix", "elager_rechnungpos", "Rechnung_ID"),
        index(b, false, "elager_rechnungpos_ust_ix", "elager_rechnungpos", "UstSatz_ID"),
        create_table(b, "elager_lieferschein", LIEFERSCHEIN, LIEFERSCHEIN_CHECKS),
        index(b, true, "elager_lieferschein_nr_ux", "elager_lieferschein", "Nummer"),
        index(b, false, "elager_lieferschein_re_ix", "elager_lieferschein", "Rechnung_ID"),
        create_table(b, "elager_lieferscheinpos", LIEFERSCHEINPOS, LIEFERSCHEINPOS_CHECKS),
        index(b, false, "elager_lieferscheinpos_ix", "elager_lieferscheinpos", "Lieferschein_ID"),
        create_table(b, "elager_konto_zuordnung", KONTO_ZUORDNUNG, &[]),
        index(b, true, "elager_konto_zuordnung_ux", "elager_konto_zuordnung", "Kontenrahmen, Buchungsfall"),
        create_table(b, "elager_bankkonto", BANKKONTO, &sqlite_opt_dates(b)),
        index(b, false, "elager_bankkonto_adr_ix", "elager_bankkonto", "Adr_ID"),
        index(b, false, "elager_bankkonto_iban_ix", "elager_bankkonto", "IBAN"),
        create_table(b, "elager_adr_email", ADR_EMAIL, &[]),
        index(b, false, "elager_adr_email_ix", "elager_adr_email", "Adr_ID, Zweck"),
        create_table(b, "elager_rechnung_versand", VERSAND, VERSAND_CHECKS),
        index(b, false, "elager_rechnung_versand_ix", "elager_rechnung_versand", "Rechnung_ID"),
        create_table(b, "elager_bestellung", BESTELLUNG, BESTELLUNG_CHECKS),
        index(b, true, "elager_bestellung_nr_ux", "elager_bestellung", "Nummer"),
        index(b, false, "elager_bestellung_adr_ix", "elager_bestellung", "Adr_ID"),
        create_table(b, "elager_bestellungpos", BESTELLUNGPOS, &[]),
        index(b, false, "elager_bestellungpos_ix", "elager_bestellungpos", "Bestellung_ID"),
        index(b, false, "elager_bestellungpos_be_ix", "elager_bestellungpos", "Bestellen_ID"),
        create_table(b, "elager_bestellung_versand", BESTELLUNG_VERSAND, &[]),
        index(b, false, "elager_bestellung_versand_ix", "elager_bestellung_versand", "Bestellung_ID"),
        create_table(b, "elager_mailkonto", MAILKONTO, &[]),
        // the short name names the ini section [Mail.<Kurzname>], which ignores case:
        // MySQL/MariaDB fold case in the collation, SQLite/PostgreSQL index LOWER()
        index(b, true, "elager_mailkonto_kurzname_ux", "elager_mailkonto", if b == Backend::MySql { "Kurzname" } else { "LOWER(Kurzname)" }),
    ];
    v.extend(columns_v24(b));
    v.extend(stamp_triggers(b));
    v.extend(lock_triggers(b, "elager_rechnung", &rechnung_rules(b)));
    v.extend(lock_triggers(b, "elager_rechnungpos", &line_rules("elager_rechnungpos", "elager_rechnung", "Rechnung_ID", MSG_REPOS)));
    v.extend(lock_triggers(b, "elager_lieferschein", &lieferschein_rules(b)));
    v.extend(lock_triggers(b, "elager_lieferscheinpos", &line_rules("elager_lieferscheinpos", "elager_lieferschein", "Lieferschein_ID", MSG_LSPOS)));
    v.extend(lock_triggers(b, "elager_nummernkreis", &nummernkreis_rules(b)));
    v.extend(lock_triggers(b, "elager_ust_satz", &ust_satz_rules(b)));
    v.extend(lock_triggers(b, "elager_firma", &firma_rules(b)));
    v.extend(lock_triggers(b, "elager_bankkonto", &bankkonto_rules()));
    v.extend(lock_triggers(b, "elager_rechnung_versand", &versand_rules(b, VERSAND)));
    v.extend(lock_triggers(b, "elager_bestellung", &bestellung_rules(b)));
    v.extend(lock_triggers(b, "elager_bestellungpos", &line_rules("elager_bestellungpos", "elager_bestellung", "Bestellung_ID", MSG_BEPOS)));
    v.extend(lock_triggers(b, "elager_bestellung_versand", &versand_rules(b, BESTELLUNG_VERSAND)));
    if b != Backend::MySql {
        v.push("CREATE UNIQUE INDEX IF NOT EXISTS elager_bankkonto_std_ux ON elager_bankkonto (COALESCE(Adr_ID, 0)) WHERE Standard = 1".into());
    }
    // seed after the overlap triggers exist
    v.extend(vat_seed(b));
    v.extend(account_seed(b));
    v.extend(bank_migration(b));
    v
}

/// SQLite: optional validity dates of a bank account must be real dates.
fn sqlite_opt_dates(b: Backend) -> Vec<&'static str> {
    match b {
        Backend::Sqlite => vec![
            "CHECK (Gueltig_Ab IS NULL OR Gueltig_Ab = date(Gueltig_Ab))",
            "CHECK (Gueltig_Bis IS NULL OR Gueltig_Bis = date(Gueltig_Bis))",
        ],
        _ => vec![],
    }
}

/// v24: takes over the bank details of `elager_firma` once (marker
/// [`BANK_MIGRATED`]): each distinct IBAN becomes an active account shown on
/// invoices; the one of the latest version is the default.
fn bank_migration(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{BANK_MIGRATED}')");
    vec![
        format!(
            "INSERT INTO elager_bankkonto (Bezeichnung, Bank, Kontoinhaber, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) \
             SELECT 'Geschäftskonto', f.Bank, f.Kontoinhaber, f.IBAN, f.BIC, 1, \
             CASE WHEN f.Gueltig_Ab = (SELECT MAX(h.Gueltig_Ab) FROM elager_firma h WHERE h.IBAN IS NOT NULL AND h.IBAN <> '') THEN 1 ELSE 0 END, 1, 1 \
             FROM elager_firma f WHERE f.IBAN IS NOT NULL AND f.IBAN <> '' \
             AND f.Gueltig_Ab = (SELECT MAX(g.Gueltig_Ab) FROM elager_firma g WHERE g.IBAN = f.IBAN) \
             AND {todo} AND NOT EXISTS (SELECT 1 FROM elager_bankkonto k WHERE k.IBAN = f.IBAN)"
        ),
        format!("INSERT INTO elager_meta (name, val, txt) SELECT '{BANK_MIGRATED}', 1, 'Bankdaten übernommen'{dual} WHERE {todo}"),
    ]
}

/// v24 on an EleLa database (needs `adr`; run by `ddl::upgrade_statements`
/// after [`statements`]): copies the bank details of the addresses once
/// (marker [`ADR_BANK_MIGRATED`]) into `elager_bankkonto` – an IBAN without
/// spaces, upper case, at most 34 characters; `SWIFT` as BIC only if it has 8
/// or 11 characters. `adr` itself stays unchanged for EleLa.
pub fn adr_bank_statements(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{ADR_BANK_MIGRATED}')");
    let iban = "UPPER(REPLACE(TRIM(a.IBAN), ' ', ''))";
    let bic = "UPPER(REPLACE(TRIM(a.SWIFT), ' ', ''))";
    // no comparison between adr and elager_bankkonto text columns: on MariaDB
    // they may have different collations ("Illegal mix of collations"); the
    // marker alone keeps the copy from running twice
    let mut v = vec![
        format!(
            "INSERT INTO elager_bankkonto (Adr_ID, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv) \
             SELECT a.ID, CASE WHEN LENGTH(TRIM(a.Bank)) BETWEEN 1 AND 100 THEN TRIM(a.Bank) END, {iban}, \
             CASE WHEN LENGTH({bic}) IN (8, 11) THEN {bic} END, 0, 0, 1 \
             FROM adr a WHERE a.IBAN IS NOT NULL AND LENGTH({iban}) BETWEEN 15 AND 34 \
             AND {todo} AND NOT EXISTS (SELECT 1 FROM elager_bankkonto k WHERE k.Adr_ID = a.ID)"
        ),
        format!("INSERT INTO elager_meta (name, val, txt) SELECT '{ADR_BANK_MIGRATED}', 1, 'Bankdaten der Adressen übernommen'{dual} WHERE {todo}"),
    ];
    v.extend(adr_cleanup_trigger(b));
    v.extend(adr_email_cleanup_trigger(b));
    v
}

/// Trigger on EleLa's `adr` (v25): deleting an address deletes its rows in
/// `elager_adr_email`.
pub const ADR_EMAIL_TRIGGER: &str = "elager_adr_email_adr_cleanup";

fn adr_email_cleanup_trigger(b: Backend) -> Vec<String> {
    let t = ADR_EMAIL_TRIGGER;
    match b {
        Backend::Sqlite => vec![
            format!("DROP TRIGGER IF EXISTS {t}"),
            format!("CREATE TRIGGER {t} AFTER DELETE ON adr BEGIN DELETE FROM elager_adr_email WHERE Adr_ID = OLD.ID; END"),
        ],
        Backend::Postgres => vec![
            format!(
                "CREATE OR REPLACE FUNCTION {t}() RETURNS trigger LANGUAGE plpgsql AS $f$\nBEGIN\n  DELETE FROM elager_adr_email WHERE adr_id = OLD.id;\n  RETURN NULL;\nEND\n$f$"
            ),
            format!(
                "DO $d$\nBEGIN\n  IF NOT EXISTS (SELECT 1 FROM pg_trigger WHERE tgname = '{t}' AND tgrelid = 'adr'::regclass) THEN\n    \
                 CREATE TRIGGER {t} AFTER DELETE ON adr FOR EACH ROW EXECUTE FUNCTION {t}();\n  END IF;\nEND\n$d$"
            ),
        ],
        Backend::MySql => vec![
            format!("DROP TRIGGER IF EXISTS {t}"),
            format!("CREATE TRIGGER {t} AFTER DELETE ON adr FOR EACH ROW DELETE FROM elager_adr_email WHERE Adr_ID = OLD.ID"),
        ],
    }
}

/// Trigger on EleLa's `adr`: deleting an address deletes its rows in
/// `elager_bankkonto` (like the datasheet cleanup on `bauteil`).
pub const ADR_BANK_TRIGGER: &str = "elager_bankkonto_adr_cleanup";

fn adr_cleanup_trigger(b: Backend) -> Vec<String> {
    let t = ADR_BANK_TRIGGER;
    match b {
        Backend::Sqlite => vec![
            format!("DROP TRIGGER IF EXISTS {t}"),
            format!("CREATE TRIGGER {t} AFTER DELETE ON adr BEGIN DELETE FROM elager_bankkonto WHERE Adr_ID = OLD.ID; END"),
        ],
        // created only where missing: no lock on EleLa's table on every upgrade
        Backend::Postgres => vec![
            format!(
                "CREATE OR REPLACE FUNCTION {t}() RETURNS trigger LANGUAGE plpgsql AS $f$\nBEGIN\n  DELETE FROM elager_bankkonto WHERE adr_id = OLD.id;\n  RETURN NULL;\nEND\n$f$"
            ),
            format!(
                "DO $d$\nBEGIN\n  IF NOT EXISTS (SELECT 1 FROM pg_trigger WHERE tgname = '{t}' AND tgrelid = 'adr'::regclass) THEN\n    \
                 CREATE TRIGGER {t} AFTER DELETE ON adr FOR EACH ROW EXECUTE FUNCTION {t}();\n  END IF;\nEND\n$d$"
            ),
        ],
        Backend::MySql => vec![
            format!("DROP TRIGGER IF EXISTS {t}"),
            format!("CREATE TRIGGER {t} AFTER DELETE ON adr FOR EACH ROW DELETE FROM elager_bankkonto WHERE Adr_ID = OLD.ID"),
        ],
    }
}
