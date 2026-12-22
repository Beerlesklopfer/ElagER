// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the incoming documents (extension v35, phase J2 of
//! `docs/BUCHHALTUNG.md`, domain: `domain::incoming`).
//!
//! * `elager_eingangsbeleg` – a supplier invoice or receipt (an expense): its
//!   number `EB<Jahr>-<NNNN>` from `elager_nummernkreis` (kind
//!   `Eingangsbeleg`, gap-free, allocated on capture), the supplier
//!   (`Adr_ID` with a snapshot of name, address, VAT id and IBAN), the
//!   supplier's invoice number and dates, the amounts (gross, net and VAT per
//!   rate 19 %/7 %, net 0 %), the booking case of the expense, how it was
//!   paid when already paid (`Zahlungsart` bank | kasse | paypal,
//!   `Bezahlt_Am`, own bank account), the purchase order and project it
//!   belongs to, the file (PDF, ZUGFeRD PDF or XRechnung XML as BLOB with its
//!   SHA-256 and the format recognised), where it came from (`Quelle`
//!   manuell | imap with `Message_ID`, attachment number, mail account and
//!   folder) and its `Status`: `neu` (editable) → `freigegeben` (booked,
//!   locked) → `storniert` (reversed), or `neu` → `verworfen`.
//! * `elager_kreditor` – the creditor number of an address (supplier),
//!   70000–99999, given once by ElagER with the first incoming document of
//!   the supplier; never changed or deleted (DATEV master data). EleLa's
//!   `adr` stays untouched.
//! * `elager_eingang_mail` – the mails the IMAP poll took incoming documents
//!   from: Message-ID with the SHA-256 of the content (unique together),
//!   account, folder, how many documents, where
//!   the mail was moved and the state of the move (`offen`, `kopiert`, `ok`,
//!   `fehler`). The two-step move (copy, then \Deleted) is resumed from here
//!   after a crash; the documents themselves are unique per (SHA-256 of the
//!   Message-ID, attachment number, SHA-256 of the file): fixed-length keys,
//!   so the unique indexes fit every database (MariaDB too).
//!
//! Lock triggers (GoBD, against direct SQL as well):
//! * `elager_eingangsbeleg`: a new row is `neu`; the number never changes; no
//!   row is deleted (gap-free numbers: discard instead); the file, once
//!   stored, and the source never change; once `freigegeben`, `verworfen` or
//!   `storniert` no column changes except the status `freigegeben` →
//!   `storniert` (and the stamp columns); `neu` → `freigegeben` only when a
//!   booking of the document exists, `neu` → `storniert` never. No INSERT takes an existing ID,
//!   number or (Message-ID, attachment) – SQLite's `INSERT OR REPLACE` would
//!   delete that row without DELETE trigger; MySQL's `REPLACE` fires the
//!   DELETE trigger, PostgreSQL's `ON CONFLICT DO UPDATE` the UPDATE trigger.
//! * `elager_kreditor`: frozen once written (no UPDATE of its data, no
//!   DELETE, no INSERT on an existing ID, address or number), numbers only in
//!   70000–99999.
//! * PostgreSQL: `TRUNCATE` of both tables is refused.
//!
//! Both tables follow EleLa's conventions and get the stamp/audit triggers
//! of the sales tables; `elager_eingang_mail` is bookkeeping of the poll
//! (no triggers, like `elager_mail_ablage`). All three stay on `db
//! uninstall` (also `--purge`): documents are kept for the retention periods.
//!
//! v37 adds `elager_eingangsbeleg.Zahlung_Privat` (1: the owner paid
//! privately, booked expense to `privateinlage`; `Zahlungsart` stays NULL –
//! its CHECK of v35 cannot be changed on SQLite), `Art` (`eigenbeleg`: own
//! receipt for a missing original, `einlagebeleg`: contribution in kind of
//! the owner; NULL: a supplier's document) with `Positionen` (JSON of the
//! lines on its PDF) – both fixed from the capture like the file –, the
//! table `elager_eingangsbeleg_anhang` (further files of a document, e.g. the
//! private receipts of a contribution: only added while the document is
//! `neu`, never changed or deleted) and the booking case
//! `privateinlage` to the built-in charts already seeded (marker
//! [`CASES_V37`]).
//!
//! v53 adds the late proofs (Nachweise) to `elager_eingangsbeleg_anhang`:
//! `Nachweis_Nr` (N1, N2 … per document; NULL: an ordinary attachment),
//! `Groesse`, `Erfasst_Am`, `Bemerkung` and the invalid mark
//! `Ungueltig_Am`/`Ungueltig_Von`/`Ungueltig_Grund`. A proof may be added
//! to a document that is `neu` or `freigegeben` (never `storniert` or
//! `verworfen`); ordinary attachments still only while `neu`. Append-only:
//! no attachment is ever changed or deleted (trigger); the only change is
//! marking a proof invalid, once, with a reason – the file stays.
//!
//! v39 adds `elager_eingangsbeleg.Bezug_ID`: the original document a
//! supplier's credit note (`Belegtyp` 381) refers to (optional; fixed once
//! released like every column).
//!
//! v35 also adds the booking cases of the expenses, the payables, PayPal and
//! the input tax (prepared) to the built-in charts already seeded, once
//! (marker [`CASES_V35`]); `elager_buchung.Eingangsbeleg_ID` comes with
//! `db::ddl_journal`.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers, CHECK, TRY};
use super::ddl_journal::add_cases;
use super::ddl_sales::{create_table, index, lock_triggers, protected_changed, Col, Rule, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

/// The tables with stamp/audit and lock triggers (removed again by uninstall).
pub const INCOMING_TABLES: &[&str] = &["elager_eingangsbeleg", "elager_kreditor", ATTACHMENTS];

/// Further files of a document (v37).
pub const ATTACHMENTS: &str = "elager_eingangsbeleg_anhang";

/// Values of `elager_eingangsbeleg.Art` (v37); NULL is a supplier's document.
pub const KINDS: &[&str] = &["eigenbeleg", "einlagebeleg"];

/// The table of the mails the poll took documents from.
pub const MAIL_TABLE: &str = "elager_eingang_mail";

/// Marker in `elager_meta`: the booking cases new in v35 were added.
pub const CASES_V35: &str = "konto_cases_v35";

/// Booking cases added to the built-in charts by v35.
pub const NEW_CASES_V35: &[&str] = &[
    "paypal",
    "verbindlichkeiten",
    "wareneingang",
    "werkzeug",
    "gwg",
    "buerobedarf",
    "porto",
    "software",
    "fremdleistung",
    "vorsteuer_19",
    "vorsteuer_7",
];

/// Marker in `elager_meta`: the booking case of v37 (private deposit) was added.
pub const CASES_V37: &str = "konto_cases_v37";

/// Booking cases added to the built-in charts by v37.
pub const NEW_CASES_V37: &[&str] = &["privateinlage"];

/// Values of `elager_eingangsbeleg.Status`.
pub const STATES: &[&str] = &["neu", "freigegeben", "verworfen", "storniert"];

/// Lowest and highest creditor number.
pub const CREDITOR_MIN: i64 = 70000;
pub const CREDITOR_MAX: i64 = 99999;

pub(super) const EINGANGSBELEG: &[Col] = &[
    // EB2026-0001: gap-free, unique, given on capture
    ("Belegnr", Ty::Str(20), "NOT NULL"),
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'neu'"),
    // supplier (adr.ID, no foreign key) and a snapshot of it
    ("Adr_ID", Ty::Int, ""),
    ("Lieferant_Name", Ty::Str(150), ""),
    ("Lieferant_Anschrift", Ty::Str(250), ""),
    ("Lieferant_UStIdNr", Ty::Str(30), ""),
    ("Lieferant_IBAN", Ty::Str(34), ""),
    // the supplier's invoice number
    ("Fremd_Belegnr", Ty::Str(60), ""),
    ("Belegdatum", Ty::Date, ""),
    ("Eingang_Am", Ty::Date, "NOT NULL"),
    ("Faellig", Ty::Date, ""),
    ("Waehrung", Ty::Str(3), "NOT NULL DEFAULT 'EUR'"),
    // small business: the gross amount is the expense (no input tax)
    ("Brutto", Ty::Money, ""),
    ("Netto_19", Ty::Money, ""),
    ("USt_19", Ty::Money, ""),
    ("Netto_7", Ty::Money, ""),
    ("USt_7", Ty::Money, ""),
    ("Netto_0", Ty::Money, ""),
    // expense account: booking case of the account mapping (wareneingang …)
    ("Buchungsfall", Ty::Str(40), ""),
    ("Text", Ty::Str(250), ""),
    // already paid: bank | kasse | paypal, date, own bank account
    ("Zahlungsart", Ty::Str(10), ""),
    ("Bezahlt_Am", Ty::Date, ""),
    ("Zahlungskonto_ID", Ty::Int, ""),
    // v37: 1 = paid privately by the owner (private deposit), Zahlungsart NULL
    ("Zahlung_Privat", Ty::Int, ""),
    // purchase order (elager_bestellung.ID) and project (projekt.ID)
    ("Bestellung_ID", Ty::Int, ""),
    ("Projekt_ID", Ty::Int, ""),
    // the document as received, fixed once stored
    ("Datei", Ty::Blob, ""),
    ("Datei_Name", Ty::Str(250), ""),
    ("Datei_Typ", Ty::Str(100), ""),
    ("Datei_SHA256", Ty::Str(64), ""),
    // pdf | zugferd | xrechnung_cii | xrechnung_ubl | xml | bild | andere
    ("Format", Ty::Str(20), ""),
    // manuell | imap
    ("Quelle", Ty::Str(10), "NOT NULL DEFAULT 'manuell'"),
    ("Message_ID", Ty::Str(255), ""),
    // SHA-256 (hex) of the Message-ID: short key of the unique index
    // (Mail_Key, Anhang_Nr, Datei_SHA256) on every database
    ("Mail_Key", Ty::Str(64), ""),
    ("Anhang_Nr", Ty::Int, ""),
    ("Mailkonto_ID", Ty::Int, ""),
    ("Postfach", Ty::Str(500), ""),
    ("Bemerkung", Ty::Text, ""),
    ("Erfasst_Von", Ty::Str(100), ""),
    ("Freigegeben_Am", Ty::Ts, ""),
    ("Freigegeben_Von", Ty::Str(100), ""),
    // UNTDID 1001 of the e-invoice (380 invoice, 381 credit note …)
    ("Belegtyp", Ty::Str(3), ""),
    // how the supplier was assigned: ustid | iban | name | manuell
    ("Zuordnung", Ty::Str(10), ""),
    // v37: eigenbeleg | einlagebeleg (NULL: supplier's document) and its lines (JSON)
    ("Art", Ty::Str(12), ""),
    ("Positionen", Ty::Text, ""),
    // v39: the original document of a credit note (elager_eingangsbeleg.ID, no foreign key)
    ("Bezug_ID", Ty::Int, ""),
    // v43: the supplier's order number the document names (Reichelt I-189846,
    // BuyerOrderReference): matches `bestellen.Auftrag` for the WE/RE clearing
    ("Lieferant_Auftrag", Ty::Str(60), ""),
    // v43: released as the supplier's final invoice of its goods (open WE/RE
    // of the order cleared against the expense; receipts afterwards too)
    ("Schlussrechnung", Ty::Flag, ""),
];

/// v37: further files of a document (the private receipts of a contribution …).
const ANHANG: &[Col] = &[
    ("Eingangsbeleg_ID", Ty::Int, "NOT NULL"),
    ("Nr", Ty::Int, "NOT NULL"),
    ("Datei", Ty::Blob, "NOT NULL"),
    ("Datei_Name", Ty::Str(250), ""),
    ("Datei_Typ", Ty::Str(100), ""),
    ("Datei_SHA256", Ty::Str(64), "NOT NULL"),
    ("Erfasst_Von", Ty::Str(100), ""),
    // v53: a late proof (N1, N2 … per document; NULL: an ordinary attachment)
    ("Nachweis_Nr", Ty::Int, ""),
    ("Groesse", Ty::Int, ""),
    ("Erfasst_Am", Ty::Ts, ""),
    ("Bemerkung", Ty::Str(500), ""),
    // v53: a proof marked invalid (once, with a reason; the file stays)
    ("Ungueltig_Am", Ty::Ts, ""),
    ("Ungueltig_Von", Ty::Str(100), ""),
    ("Ungueltig_Grund", Ty::Str(500), ""),
];

/// The columns of a proof's invalid mark (v53): the only ones ever set after the insert.
const INVALID_COLS: &[&str] = &["Ungueltig_Am", "Ungueltig_Von", "Ungueltig_Grund"];

const KREDITOR: &[Col] = &[("Adr_ID", Ty::Int, "NOT NULL"), ("Kreditor_Nr", Ty::Int, "NOT NULL"), ("Vergeben_Am", Ty::Ts, ""), ("Vergeben_Von", Ty::Str(100), "")];

const EINGANG_MAIL: &[Col] = &[
    ("Message_ID", Ty::Str(255), "NOT NULL"),
    // SHA-256 of the Message-ID and of the content (the attachments taken):
    // a mail is the same mail only when both match (unique)
    ("Mail_Key", Ty::Str(64), "NOT NULL"),
    ("Inhalt_SHA256", Ty::Str(64), "NOT NULL"),
    ("Konto_ID", Ty::Int, ""),
    ("Konto", Ty::Str(32), ""),
    ("Ordner", Ty::Str(500), ""),
    ("Betreff", Ty::Str(255), ""),
    ("Von", Ty::Str(255), ""),
    ("Belege", Ty::Int, ""),
    // where the mail was moved (as the server names it) and the project, if any
    ("Ziel", Ty::Str(500), ""),
    ("Projekt_ID", Ty::Int, ""),
    // offen | kopiert | ok | fehler | uebersprungen (J3: only own documents, no incoming document)
    ("Status", Ty::Str(16), ""),
    ("Fehler", Ty::Str(500), ""),
    ("Zeit", Ty::Ts, ""),
];

fn eb_checks(b: Backend) -> Vec<String> {
    let st = STATES.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ");
    let mut v = vec![
        format!("CHECK (Status IN ({st}))"),
        "CHECK (Quelle IN ('manuell', 'imap'))".to_string(),
        "CHECK (Zahlungsart IS NULL OR Zahlungsart IN ('bank', 'kasse', 'paypal'))".to_string(),
        format!("CHECK {}", V37_CHECKS[0].1),
        format!("CHECK {}", kinds_check()),
        "CHECK (Datei IS NULL OR Datei_SHA256 IS NOT NULL)".to_string(),
        // a booked document has what its booking needs
        "CHECK (Status IN ('neu', 'verworfen') OR (Adr_ID IS NOT NULL AND Belegdatum IS NOT NULL AND Brutto > 0 AND Buchungsfall IS NOT NULL))".to_string(),
    ];
    if b == Backend::Sqlite {
        for c in ["Belegdatum", "Faellig", "Bezahlt_Am"] {
            v.push(format!("CHECK ({c} IS NULL OR {c} = date({c}))"));
        }
        v.push("CHECK (Eingang_Am = date(Eingang_Am))".into());
    }
    v
}

const MSG_EB: &str = "Eingangsbeleg ist freigegeben (gebucht) bzw. abgeschlossen und gesperrt (GoBD): Korrektur nur per Storno";
const MSG_EB_NEW: &str = "Ein neuer Eingangsbeleg beginnt mit Status neu";
const MSG_EB_NR: &str = "Belegnummer, ID oder Mail-Anhang des Eingangsbelegs ist schon vergeben; die Belegnummer ist fest";
const MSG_EB_DEL: &str = "Eingangsbelege werden nicht gelöscht (lückenlose Nummern): verwerfen";
const MSG_EB_FILE: &str = "Datei und Herkunft eines Eingangsbelegs sind nach der Erfassung unveränderbar";
const MSG_EB_REL: &str = "Eingangsbeleg wird nur zusammen mit seiner Buchung freigegeben (Freigabe in ElagER)";
const MSG_EB_NEWCANCEL: &str = "Ein neuer Eingangsbeleg wird verworfen, nicht storniert";
const MSG_AN: &str = "Anhänge und Nachweise eines Eingangsbelegs sind unveränderbar und werden nicht gelöscht (nur als ungültig markierbar)";
const MSG_AN_NEW: &str = "Anhänge nur an einen neuen Eingangsbeleg, Nachweise auch an einen freigegebenen, je mit neuer Nummer und ohne Ungültig-Vermerk";
const MSG_AN_INV: &str = "Nur ein Nachweis wird als ungültig markiert, nur einmal und nur mit Zeitpunkt und Grund; der Vermerk bleibt";
const MSG_KR: &str = "Kreditorennummern sind fest: weder änderbar noch löschbar";
const MSG_KR_NEW: &str = "Kreditorennummer schon vergeben, Adresse hat schon eine, oder Nummer nicht in 70000–99999";

fn eb_rules(b: Backend) -> Vec<Rule> {
    let changed = protected_changed(b, EINGANGSBELEG, &["Status"]);
    let differs = |c: &str| super::ddl_sales::differs(b, c);
    let taken = |not_self: &str| {
        format!(
            "EXISTS (SELECT 1 FROM elager_eingangsbeleg o WHERE (o.ID = NEW.ID OR o.Belegnr = NEW.Belegnr \
             OR (NEW.Mail_Key IS NOT NULL AND o.Mail_Key = NEW.Mail_Key AND o.Anhang_Nr = NEW.Anhang_Nr AND o.Datei_SHA256 = NEW.Datei_SHA256)){not_self})"
        )
    };
    let source = ["Quelle", "Message_ID", "Mail_Key", "Anhang_Nr", "Mailkonto_ID", "Postfach", "Art", "Positionen"].iter().map(|c| differs(c)).collect::<Vec<_>>().join(" OR ");
    let file = ["Datei", "Datei_Name", "Datei_Typ", "Datei_SHA256", "Format"].iter().map(|c| differs(c)).collect::<Vec<_>>().join(" OR ");
    vec![
        Rule::new("INSERT", "NEW.Status <> 'neu'", MSG_EB_NEW),
        Rule::new("INSERT", taken(""), MSG_EB_NR),
        Rule::new("UPDATE", format!("{} OR {}", differs("Belegnr"), taken(" AND o.ID <> OLD.ID")), MSG_EB_NR),
        Rule::new("UPDATE", format!("({source}) OR (OLD.Datei_SHA256 IS NOT NULL AND ({file}))"), MSG_EB_FILE),
        Rule::new(
            "UPDATE",
            format!(
                "OLD.Status <> 'neu' AND ({changed} OR NOT (NEW.Status = OLD.Status OR (OLD.Status = 'freigegeben' AND NEW.Status = 'storniert')))"
            ),
            MSG_EB,
        ),
        // released only together with its booking; a new one is discarded, never cancelled
        Rule::new(
            "UPDATE",
            "OLD.Status = 'neu' AND NEW.Status = 'freigegeben' AND NOT EXISTS (SELECT 1 FROM elager_buchung b WHERE b.Eingangsbeleg_ID = NEW.ID)",
            MSG_EB_REL,
        ),
        Rule::new("UPDATE", "OLD.Status = 'neu' AND NEW.Status = 'storniert'", MSG_EB_NEWCANCEL),
        Rule::new("DELETE", "1 = 1", MSG_EB_DEL),
    ]
}

fn kreditor_rules(b: Backend) -> Vec<Rule> {
    vec![
        Rule::new("UPDATE", protected_changed(b, KREDITOR, &[]), MSG_KR),
        Rule::new("DELETE", "1 = 1", MSG_KR),
        Rule::new(
            "INSERT",
            format!(
                "NEW.Kreditor_Nr IS NULL OR NEW.Kreditor_Nr < {CREDITOR_MIN} OR NEW.Kreditor_Nr > {CREDITOR_MAX} \
                 OR EXISTS (SELECT 1 FROM elager_kreditor o WHERE o.ID = NEW.ID OR o.Adr_ID = NEW.Adr_ID OR o.Kreditor_Nr = NEW.Kreditor_Nr)"
            ),
            MSG_KR_NEW,
        ),
    ]
}

/// Append-only (v37, v53): an ordinary attachment only to a document that is
/// `neu`, a late proof (`Nachweis_Nr`) also to a released one; nothing is
/// changed or deleted, except that a proof gets its invalid mark once (time,
/// reason not empty; the user may be NULL like `Erfasst_Von`).
fn anhang_rules(b: Backend) -> Vec<Rule> {
    let mark = INVALID_COLS.iter().map(|c| super::ddl_sales::differs(b, c)).collect::<Vec<_>>().join(" OR ");
    let blank = "NEW.Ungueltig_Grund IS NULL OR TRIM(NEW.Ungueltig_Grund) = '' OR NEW.Ungueltig_Am IS NULL";
    vec![
        Rule::new("UPDATE", protected_changed(b, ANHANG, INVALID_COLS), MSG_AN),
        Rule::new(
            "UPDATE",
            format!("({mark}) AND (OLD.Nachweis_Nr IS NULL OR OLD.Ungueltig_Am IS NOT NULL OR OLD.Ungueltig_Grund IS NOT NULL OR OLD.Ungueltig_Von IS NOT NULL OR {blank})"),
            MSG_AN_INV,
        ),
        Rule::new("DELETE", "1 = 1", MSG_AN),
        Rule::new(
            "INSERT",
            format!(
                "NOT EXISTS (SELECT 1 FROM elager_eingangsbeleg e WHERE e.ID = NEW.Eingangsbeleg_ID \
                 AND (e.Status = 'neu' OR (e.Status = 'freigegeben' AND NEW.Nachweis_Nr IS NOT NULL))) \
                 OR NEW.Ungueltig_Am IS NOT NULL OR NEW.Ungueltig_Von IS NOT NULL OR NEW.Ungueltig_Grund IS NOT NULL OR NEW.Nachweis_Nr < 1 \
                 OR EXISTS (SELECT 1 FROM {ATTACHMENTS} o WHERE o.ID = NEW.ID OR (o.Eingangsbeleg_ID = NEW.Eingangsbeleg_ID \
                 AND (o.Nr = NEW.Nr OR o.Nachweis_Nr = NEW.Nachweis_Nr)))"
            ),
            MSG_AN_NEW,
        ),
    ]
}

/// PostgreSQL: `TRUNCATE` bypasses the row triggers.
fn pg_truncate_guard() -> Vec<String> {
    let mut v = vec![format!(
        "CREATE OR REPLACE FUNCTION elager_incoming_no_truncate() RETURNS trigger LANGUAGE plpgsql AS $f$\n\
         BEGIN\n  RAISE EXCEPTION '{MSG_EB_DEL}' USING ERRCODE = 'check_violation';\nEND\n$f$"
    )];
    for t in INCOMING_TABLES {
        v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_no_truncate ON {t}"));
        v.push(format!("CREATE TRIGGER elager_{t}_no_truncate BEFORE TRUNCATE ON {t} FOR EACH STATEMENT EXECUTE FUNCTION elager_incoming_no_truncate()"));
    }
    v
}

fn stamp_triggers(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for t in INCOMING_TABLES {
        match b {
            Backend::Sqlite => {
                for s in ["ai", "au", "ad"] {
                    v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"));
                }
                v.extend(sqlite_stamp_triggers(t));
            }
            Backend::Postgres => {
                v.push(format!("DROP TRIGGER IF EXISTS elager_stamp_{t} ON {t}"));
                v.push(format!("CREATE TRIGGER elager_stamp_{t} BEFORE INSERT OR UPDATE ON {t} FOR EACH ROW EXECUTE FUNCTION {PG_STAMP_FN}()"));
                v.push(format!("DROP TRIGGER IF EXISTS elager_audit_{t} ON {t}"));
                v.push(format!("CREATE TRIGGER elager_audit_{t} AFTER INSERT OR UPDATE OR DELETE ON {t} FOR EACH ROW EXECUTE FUNCTION {PG_AUDIT_FN}()"));
            }
            Backend::MySql => {
                for s in ["bi", "bu", "ai", "au", "ad"] {
                    v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"));
                }
                v.extend(mysql_stamp_triggers(t));
            }
        }
    }
    v
}

/// Removes the stamp/audit triggers of the incoming tables (uninstall); the
/// tables and their lock triggers stay.
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => INCOMING_TABLES.iter().flat_map(|t| ["ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => INCOMING_TABLES.iter().flat_map(|t| ["bi", "bu", "ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
    }
}

/// All statements of v35 (each idempotent; needs the sales tables, their
/// PostgreSQL functions and the journal, i.e. `ddl_sales::statements` and
/// `ddl_journal::statements` first).
pub fn statements(b: Backend) -> Vec<String> {
    let eb = eb_checks(b);
    let mut v = vec![
        create_table(b, "elager_eingangsbeleg", EINGANGSBELEG, &eb.iter().map(String::as_str).collect::<Vec<_>>()),
        index(b, true, "elager_eingangsbeleg_nr_ux", "elager_eingangsbeleg", "Belegnr"),
        index(b, true, "elager_eingangsbeleg_mailkey_ux", "elager_eingangsbeleg", "Mail_Key, Anhang_Nr, Datei_SHA256"),
        index(b, false, "elager_eingangsbeleg_adr_ix", "elager_eingangsbeleg", "Adr_ID"),
        index(b, false, "elager_eingangsbeleg_status_ix", "elager_eingangsbeleg", "Status"),
    ];
    // v37: the column on a table created by v35/v36, before the lock triggers (they name it) are created again
    v.extend(columns_v37(b));
    v.extend(columns_v39(b));
    v.extend(columns_v43(b));
    v.extend([
        create_table(b, "elager_kreditor", KREDITOR, &[&format!("CHECK (Kreditor_Nr BETWEEN {CREDITOR_MIN} AND {CREDITOR_MAX})")]),
        index(b, true, "elager_kreditor_adr_ux", "elager_kreditor", "Adr_ID"),
        index(b, true, "elager_kreditor_nr_ux", "elager_kreditor", "Kreditor_Nr"),
        create_table(b, MAIL_TABLE, EINGANG_MAIL, &[]),
        create_table(b, ATTACHMENTS, ANHANG, &[]),
    ]);
    // v53: the proof columns on a table created by v37…v52, before the lock triggers name them
    v.extend(columns_v53(b));
    v.extend([
        index(b, true, "elager_eingangsbeleg_anhang_ux", ATTACHMENTS, "Eingangsbeleg_ID, Nr"),
        index(b, true, "elager_eingangsbeleg_nachweis_ux", ATTACHMENTS, "Eingangsbeleg_ID, Nachweis_Nr"),
        index(b, true, "elager_eingang_mail_key_ux", MAIL_TABLE, "Mail_Key, Inhalt_SHA256"),
        index(b, false, "elager_eingang_mail_mid_ix", MAIL_TABLE, "Mail_Key"),
    ]);
    if b == Backend::MySql {
        // MariaDB/MySQL create indexes as TRY steps: a unique index that failed
        // would leave the keys unguarded – the version is not raised then
        for (t, i) in [
            ("elager_eingangsbeleg", "elager_eingangsbeleg_nr_ux"),
            ("elager_eingangsbeleg", "elager_eingangsbeleg_mailkey_ux"),
            ("elager_kreditor", "elager_kreditor_adr_ux"),
            ("elager_kreditor", "elager_kreditor_nr_ux"),
            (MAIL_TABLE, "elager_eingang_mail_key_ux"),
            (ATTACHMENTS, "elager_eingangsbeleg_anhang_ux"),
            (ATTACHMENTS, "elager_eingangsbeleg_nachweis_ux"),
        ] {
            v.push(format!("{CHECK}Eindeutiger Index {i} fehlt nach dem Upgrade (CREATE INDEX fehlgeschlagen?), Version nicht erhöht\nSELECT 1 FROM {t} FORCE INDEX ({i}) WHERE 1 = 0"));
        }
    }
    v.extend(stamp_triggers(b));
    v.extend(lock_triggers(b, "elager_eingangsbeleg", &eb_rules(b)));
    v.extend(lock_triggers(b, "elager_kreditor", &kreditor_rules(b)));
    v.extend(lock_triggers(b, ATTACHMENTS, &anhang_rules(b)));
    if b == Backend::Postgres {
        v.extend(pg_truncate_guard());
    }
    v.extend(add_cases(b, CASES_V35, NEW_CASES_V35, "Buchungsfälle v35 (Eingangsbelege) ergänzt"));
    v.extend(add_cases(b, CASES_V37, NEW_CASES_V37, "Buchungsfall v37 (Privateinlage) ergänzt"));
    v
}

/// v39: `Bezug_ID` on a table created before (idempotent; the version is not
/// raised when it is missing afterwards), ahead of the lock triggers that name it.
fn columns_v39(b: Backend) -> Vec<String> {
    match b {
        Backend::Postgres => vec!["ALTER TABLE elager_eingangsbeleg ADD COLUMN IF NOT EXISTS Bezug_ID INTEGER".to_string()],
        _ => vec![
            format!("{TRY}ALTER TABLE elager_eingangsbeleg ADD COLUMN Bezug_ID INTEGER"),
            format!("{CHECK}Spalte Bezug_ID von elager_eingangsbeleg fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT Bezug_ID FROM elager_eingangsbeleg WHERE 1 = 0"),
        ],
    }
}

/// v53: the proof columns of `elager_eingangsbeleg_anhang` on a table created
/// before (idempotent; the version is not raised when one is missing afterwards).
fn columns_v53(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for (c, ty) in ANHANG.iter().skip_while(|c| c.0 != "Nachweis_Nr").map(|c| (c.0, c.1.sql(b))) {
        match b {
            Backend::Postgres => v.push(format!("ALTER TABLE {ATTACHMENTS} ADD COLUMN IF NOT EXISTS {c} {ty}")),
            _ => {
                v.push(format!("{TRY}ALTER TABLE {ATTACHMENTS} ADD COLUMN {c} {ty}"));
                v.push(format!("{CHECK}Spalte {c} von {ATTACHMENTS} fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT {c} FROM {ATTACHMENTS} WHERE 1 = 0"));
            }
        }
    }
    v
}

/// v43: `Lieferant_Auftrag` and `Schlussrechnung` on a table created before (idempotent).
fn columns_v43(b: Backend) -> Vec<String> {
    match b {
        Backend::Postgres => vec![
            "ALTER TABLE elager_eingangsbeleg ADD COLUMN IF NOT EXISTS Lieferant_Auftrag VARCHAR(60)".to_string(),
            "ALTER TABLE elager_eingangsbeleg ADD COLUMN IF NOT EXISTS Schlussrechnung SMALLINT".to_string(),
        ],
        _ => vec![
            format!("{TRY}ALTER TABLE elager_eingangsbeleg ADD COLUMN Lieferant_Auftrag VARCHAR(60)"),
            format!("{CHECK}Spalte Lieferant_Auftrag von elager_eingangsbeleg fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT Lieferant_Auftrag FROM elager_eingangsbeleg WHERE 1 = 0"),
            format!("{TRY}ALTER TABLE elager_eingangsbeleg ADD COLUMN Schlussrechnung SMALLINT"),
            format!("{CHECK}Spalte Schlussrechnung von elager_eingangsbeleg fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT Schlussrechnung FROM elager_eingangsbeleg WHERE 1 = 0"),
        ],
    }
}

/// v37: `Zahlung_Privat` (idempotent; the version is not raised when it is missing afterwards).
/// The CHECKs of the v37 columns (name, condition; `Art` see [`kinds_check`]).
const V37_CHECKS: &[(&str, &str)] = &[("elager_eingangsbeleg_privat_ck", "(Zahlung_Privat IS NULL OR (Zahlung_Privat = 1 AND Zahlungsart IS NULL))")];

fn kinds_check() -> String {
    format!("(Art IS NULL OR Art IN ({}))", KINDS.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", "))
}

/// v35/v36 → v37: the new columns, and on PostgreSQL and MariaDB/MySQL their
/// CHECKs as named constraints (a new table has them in `CREATE TABLE`; an
/// upgraded one gets them here, once). SQLite cannot add a CHECK to an
/// existing table: there the columns stay unchecked after an upgrade – the
/// application writes only valid values, the lock triggers keep them fixed.
fn columns_v37(b: Backend) -> Vec<String> {
    let text = Ty::Text.sql(b);
    let mut v = Vec::new();
    for (c, ty) in [("Zahlung_Privat", "INTEGER".to_string()), ("Art", "VARCHAR(12)".to_string()), ("Positionen", text)] {
        match b {
            Backend::Postgres => v.push(format!("ALTER TABLE elager_eingangsbeleg ADD COLUMN IF NOT EXISTS {c} {ty}")),
            _ => {
                v.push(format!("{TRY}ALTER TABLE elager_eingangsbeleg ADD COLUMN {c} {ty}"));
                v.push(format!(
                    "{CHECK}Spalte {c} von elager_eingangsbeleg fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT {c} FROM elager_eingangsbeleg WHERE 1 = 0"
                ));
            }
        }
    }
    let kinds = kinds_check();
    for (name, cond) in [V37_CHECKS[0], ("elager_eingangsbeleg_art_ck", kinds.as_str())] {
        match b {
            Backend::Postgres => v.push(format!(
                "DO $f$ BEGIN\n  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '{name}') THEN\n    \
                 ALTER TABLE elager_eingangsbeleg ADD CONSTRAINT {name} CHECK {cond};\n  END IF;\nEND $f$"
            )),
            // fails when it exists already (MySQL has no ADD CONSTRAINT IF NOT EXISTS)
            Backend::MySql => v.push(format!("{TRY}ALTER TABLE elager_eingangsbeleg ADD CONSTRAINT {name} CHECK {cond}")),
            Backend::Sqlite => {}
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The v37 CHECKs come to upgraded tables on PostgreSQL (once, by name) and MariaDB (TRY), not on SQLite.
    #[test]
    fn v37_checks_on_upgrade() {
        let pg = columns_v37(Backend::Postgres).join("\n");
        assert!(pg.contains("conname = 'elager_eingangsbeleg_privat_ck'") && pg.contains("ADD CONSTRAINT elager_eingangsbeleg_art_ck CHECK (Art IS NULL OR Art IN ('eigenbeleg', 'einlagebeleg'))"), "{pg}");
        let my = columns_v37(Backend::MySql);
        assert_eq!(my.iter().filter(|s| s.starts_with(TRY) && s.contains("ADD CONSTRAINT")).count(), 2, "{my:?}");
        assert!(!columns_v37(Backend::Sqlite).join("\n").contains("CONSTRAINT"));
    }

    #[test]
    fn statements_name_all_tables() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for t in INCOMING_TABLES.iter().chain([&MAIL_TABLE]) {
                assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {t} (")), "{t} on {b:?}");
            }
            assert!(s.contains("elager_eingangsbeleg_lock_bu"), "{b:?}");
            assert!(s.contains("elager_eingangsbeleg_lock_bd"), "{b:?}");
            assert!(s.contains("elager_kreditor_lock_bi"), "{b:?}");
            assert!(s.contains(CASES_V35));
            assert_eq!(s.contains("BEFORE TRUNCATE ON elager_eingangsbeleg"), b == Backend::Postgres, "{b:?}");
        }
    }

    #[test]
    fn builtin_charts_have_the_new_cases() {
        let rows = crate::domain::sales_company::builtin_accounts();
        for chart in ["SKR03", "SKR04"] {
            for case in NEW_CASES_V35.iter().chain(NEW_CASES_V37) {
                assert!(rows.iter().any(|r| r.kontenrahmen == chart && r.buchungsfall == *case && r.konto.is_some()), "{chart} {case}");
            }
        }
    }
}
