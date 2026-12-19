// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Mail accounts (`elager_mailkonto`, extension v29; Einstellungen → Mail).
//!
//! * An account has a short name (`kurzname`: letters, digits, `-`, `_`,
//!   unique without regard to case), a sender (address and display name), an
//!   SMTP connection (empty server: the local relay, like `[Mail]` without
//!   `Server`), an IMAP connection with optional folders (sent, inbox), its
//!   purposes ([`PURPOSES`], several) and the flags `standard` (at most one
//!   account) and `aktiv`.
//! * **Passwords are never stored here** and never accepted through the API,
//!   MCP or the GUI: they live only in the server's elager.ini, section
//!   `[Mail.<kurzname>]`, key `Passwort` (or `PasswortDatei`); one password per
//!   account for SMTP and IMAP. `crate::mail` reads them on use.
//! * Which account sends: the personal mailbox of the user who sends
//!   ([`personal`], `Benutzer_ID`, v45: at most one account per user), else
//!   [`pick`] (purpose, else the default account); no account at all keeps
//!   the old behaviour (`[Mail]` of the elager.ini or the local relay).
//! * The signature per account (v36) is replaced by the footer of the
//!   organisation (`domain::mail_footer`, v45); the column stays, unused.
//! * A password in the ini is bound to the account's connection: changing
//!   server, port, security or user of such an account (or creating one whose
//!   short name already has a password) is checked by the caller (the API asks
//!   for the administration right, see `api::mail_account_save`), so a user who
//!   may edit settings cannot send the stored password to a server of their
//!   choice.

use super::{conflict, invalid, not_found, Actor};
use crate::db::{crud, Db, Row, RowExt, Value};
use anyhow::Result;
use serde::Serialize;
use serde_json::Value as J;

pub const TABLE: &str = "elager_mailkonto";

/// Sending invoices, credit notes and payment reminders.
pub const RECHNUNGSVERSAND: &str = "rechnungsversand";
/// Sending purchase orders to suppliers.
pub const BESTELLUNGEN: &str = "bestellungen";
/// Sending offers to customers (falls back to the invoice account, see [`fallbacks`]).
pub const ANGEBOTE: &str = "angebote";
/// Replies to sent mails (matched into project folders, `domain::projectmail`).
pub const ANTWORTEN: &str = "antworten";
/// General mail (last purpose asked for the project folders).
pub const ALLGEMEIN: &str = "allgemein";
/// The account that holds the project folders `Projekte/<Name>` (`domain::projectmail`).
pub const PROJEKTE: &str = "projekte";

/// The purposes of an account (key, German label). Only the first two choose a
/// sender today; incoming invoices and replies are read in a later version.
pub const PURPOSES: &[(&str, &str)] = &[
    (RECHNUNGSVERSAND, "Rechnungsversand"),
    (ANGEBOTE, "Angebote"),
    (BESTELLUNGEN, "Bestellungen"),
    ("eingangsrechnungen", "Eingangsrechnungen"),
    (ANTWORTEN, "Antworten"),
    (PROJEKTE, "Projektordner"),
    (ALLGEMEIN, "Allgemein"),
];

/// Longest short name (the column is VARCHAR(32)).
pub const KURZNAME_MAX: usize = 32;

/// A mail account (never with a password).
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct MailAccount {
    pub id: Option<i64>,
    pub kurzname: String,
    pub bezeichnung: Option<String>,
    pub absender_email: String,
    pub absender_name: Option<String>,
    /// None: the local relay (localhost)
    pub smtp_server: Option<String>,
    pub smtp_port: Option<i64>,
    /// starttls | tls | none
    pub smtp_sicherheit: String,
    pub smtp_benutzer: Option<String>,
    pub imap_server: Option<String>,
    pub imap_port: Option<i64>,
    /// tls | starttls | none
    pub imap_sicherheit: String,
    /// None: the SMTP user, else the sender address
    pub imap_benutzer: Option<String>,
    pub ordner_gesendet: Option<String>,
    pub ordner_eingang: Option<String>,
    pub zwecke: Vec<String>,
    pub standard: bool,
    pub aktiv: bool,
    /// the user whose personal mailbox this is (v45); None: an account of the company
    pub benutzer_id: Option<i64>,
}

impl MailAccount {
    /// The IMAP user: its own, else the SMTP user, else the sender address.
    pub fn imap_user(&self) -> &str {
        self.imap_benutzer.as_deref().or(self.smtp_benutzer.as_deref()).unwrap_or(&self.absender_email)
    }

    pub fn has_purpose(&self, p: &str) -> bool {
        self.zwecke.iter().any(|z| z == p)
    }

    /// A personal mailbox (v45): it serves only its owner and never a
    /// purpose, the default or the company-wide fetches.
    pub fn is_personal(&self) -> bool {
        self.benutzer_id.is_some()
    }
}

const COLS: &str = "ID, Kurzname, Bezeichnung, Absender_Email, Absender_Name, Smtp_Server, Smtp_Port, Smtp_Sicherheit, Smtp_Benutzer, \
                    Imap_Server, Imap_Port, Imap_Sicherheit, Imap_Benutzer, Ordner_Gesendet, Ordner_Eingang, Zwecke, Standard, Aktiv";

/// The column of the owner (v45).
pub const OWNER_COL: &str = "Benutzer_ID";

/// The table has the owner column (v45).
pub fn has_owner(schema: &crate::db::Schema) -> bool {
    schema.has_col(TABLE, OWNER_COL)
}

/// The columns read: with the owner where the column exists (v45).
fn cols(schema: &crate::db::Schema) -> String {
    match has_owner(schema) {
        true => format!("{COLS}, {OWNER_COL}"),
        false => COLS.to_string(),
    }
}

const SECURITY: &[&str] = &["starttls", "tls", "none"];

fn of(r: &Row) -> MailAccount {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    MailAccount {
        id: r.int("id"),
        kurzname: t("kurzname").unwrap_or_default(),
        bezeichnung: t("bezeichnung"),
        absender_email: t("absender_email").unwrap_or_default(),
        absender_name: t("absender_name"),
        smtp_server: t("smtp_server"),
        smtp_port: r.int("smtp_port"),
        smtp_sicherheit: t("smtp_sicherheit").unwrap_or_else(|| "starttls".into()),
        smtp_benutzer: t("smtp_benutzer"),
        imap_server: t("imap_server"),
        imap_port: r.int("imap_port"),
        imap_sicherheit: t("imap_sicherheit").unwrap_or_else(|| "tls".into()),
        imap_benutzer: t("imap_benutzer"),
        ordner_gesendet: t("ordner_gesendet"),
        ordner_eingang: t("ordner_eingang"),
        zwecke: parse_purposes(&t("zwecke").unwrap_or_default()),
        standard: r.int("standard").unwrap_or(0) != 0,
        aktiv: r.int("aktiv").unwrap_or(0) != 0,
        benutzer_id: r.int("benutzer_id"),
    }
}

/// Known purposes of a stored list (unknown ones are dropped), in the order of [`PURPOSES`].
fn parse_purposes(s: &str) -> Vec<String> {
    let given: Vec<String> = s.split([',', ';']).map(|x| x.trim().to_lowercase()).collect();
    PURPOSES.iter().map(|(k, _)| *k).filter(|k| given.iter().any(|g| g == k)).map(String::from).collect()
}

/// The table exists (extension v29).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE)
}

fn need_table(db: &Db, schema: &crate::db::Schema) -> Result<()> {
    if !available(schema) {
        return Err(invalid("Mailkonten brauchen die ElagER-Erweiterung v29 (ElagER einmal mit beschreibbarer Datenbank starten oder elager db install)"));
    }
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet: Mailkonten lassen sich nicht ändern"));
    }
    Ok(())
}

/// All accounts (inactive ones too), default first, then by short name.
/// Empty without the table (older extension): sending then uses `[Mail]`.
pub async fn list(db: &Db) -> Result<Vec<MailAccount>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let cols = cols(&*db.schema().await);
    Ok(db.query(&format!("SELECT {cols} FROM {TABLE} ORDER BY Standard DESC, Kurzname, ID"), &[]).await?.iter().map(of).collect())
}

pub async fn get(db: &Db, id: i64) -> Result<MailAccount> {
    if !available(&*db.schema().await) {
        return Err(not_found(format!("Mailkonto #{id} nicht gefunden")));
    }
    let cols = cols(&*db.schema().await);
    let r = db.query_one(&format!("SELECT {cols} FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)]).await?;
    r.map(|r| of(&r)).ok_or_else(|| not_found(format!("Mailkonto #{id} nicht gefunden")))
}

/// The purposes asked in turn for mail of `purpose`: offers go through an
/// account for offers, else the one for sending invoices; every other purpose
/// only through its own.
pub fn fallbacks(purpose: &str) -> Vec<&str> {
    match purpose {
        ANGEBOTE => vec![ANGEBOTE, RECHNUNGSVERSAND],
        p => vec![p],
    }
}

/// The account that sends mail of `purpose`: an active account with that
/// purpose (the default one first, then the lowest ID) – for offers then one
/// for sending invoices ([`fallbacks`]) –, else the active default account;
/// None: the elager.ini `[Mail]` (or the local relay).
pub fn pick<'a>(accounts: &'a [MailAccount], purpose: &str) -> Option<&'a MailAccount> {
    let active = || accounts.iter().filter(|a| a.aktiv && !a.is_personal());
    let with = |p: &str| active().filter(|a| a.has_purpose(p)).min_by_key(|a| (!a.standard, a.id.unwrap_or(i64::MAX)));
    fallbacks(purpose).into_iter().find_map(with).or_else(|| active().find(|a| a.standard))
}

/// The personal mailbox of user `user_id`: the active account linked to them.
pub fn personal(accounts: &[MailAccount], user_id: i64) -> Option<&MailAccount> {
    accounts.iter().find(|a| a.aktiv && a.benutzer_id == Some(user_id))
}

/// The purposes asked in turn for the account that holds the project
/// folders (then the default account, see [`pick_imap`]).
pub const PROJECT_FOLDER_PURPOSES: &[&str] = &[PROJEKTE, ANTWORTEN, ALLGEMEIN];

/// The active account with an IMAP server for the project folders: the first
/// of [`PROJECT_FOLDER_PURPOSES`] that an account has (the default account
/// first, then the lowest ID), else the active default account when it has
/// IMAP; None: no account can hold project folders.
pub fn pick_imap(accounts: &[MailAccount]) -> Option<&MailAccount> {
    let usable = || accounts.iter().filter(|a| a.aktiv && !a.is_personal() && a.imap_server.is_some());
    let with = |p: &str| usable().filter(|a| a.has_purpose(p)).min_by_key(|a| (!a.standard, a.id.unwrap_or(i64::MAX)));
    PROJECT_FOLDER_PURPOSES.iter().find_map(|p| with(p)).or_else(|| usable().find(|a| a.standard))
}

/// Whether replies are matched at all: an active account with IMAP has the
/// purpose `antworten` or `projekte`.
pub fn replies_enabled(accounts: &[MailAccount]) -> bool {
    accounts.iter().any(|a| a.aktiv && !a.is_personal() && a.imap_server.is_some() && (a.has_purpose(ANTWORTEN) || a.has_purpose(PROJEKTE)))
}

/// A valid short name (the ini section `[Mail.<kurzname>]`).
pub fn check_kurzname(s: &str) -> Result<String> {
    let k = s.trim();
    if k.is_empty() {
        return Err(invalid("Kurzname fehlt"));
    }
    if k.chars().count() > KURZNAME_MAX {
        return Err(invalid(format!("Kurzname: höchstens {KURZNAME_MAX} Zeichen")));
    }
    if !k.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(invalid(format!("Kurzname „{k}“: nur Buchstaben (ohne Umlaute), Ziffern, - und _, beginnend mit Buchstabe oder Ziffer")));
    }
    Ok(k.to_string())
}

/// A folder name: no line break, no `"` or `\`; umlauts are sent in
/// modified UTF-7 (`crate::imap::wire_name`).
fn check_folder(s: Option<String>, what: &str) -> Result<Option<String>> {
    match s {
        Some(f) if f.contains(['\r', '\n', '"', '\\']) || f.chars().any(char::is_control) => Err(invalid(format!("{what}: ungültiger Ordnername"))),
        other => Ok(other),
    }
}

/// Server name: host name or IP address, no spaces, no scheme, no port.
fn check_host(s: Option<String>, what: &str) -> Result<Option<String>> {
    match s {
        Some(h) if h.contains("://") || h.contains(char::is_whitespace) || h.contains(['/', '@']) || h.chars().any(char::is_control) => {
            Err(invalid(format!("{what} „{h}“: nur der Rechnername (z. B. mail.example.org), ohne Protokoll und Port")))
        }
        other => Ok(other),
    }
}

/// Applies `input` (keys like the struct; null or "" clears; `id` ignored)
/// to `a` and checks the result. A key `passwort` (or similar) is refused:
/// passwords belong into the elager.ini only.
pub fn apply(a: &mut MailAccount, input: &J) -> Result<()> {
    let obj = input.as_object().ok_or_else(|| invalid("JSON-Objekt erwartet"))?;
    let text = |v: &J, k: &str| -> Result<Option<String>> {
        match v {
            J::Null => Ok(None),
            J::String(s) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
            _ => Err(invalid(format!("{k}: Text erwartet"))),
        }
    };
    let port = |v: &J, k: &str| -> Result<Option<i64>> {
        match v {
            J::Null => Ok(None),
            J::String(s) if s.trim().is_empty() => Ok(None),
            J::String(s) => s.trim().parse::<i64>().map(Some).map_err(|_| invalid(format!("{k}: „{s}“ ist keine Portnummer"))),
            J::Number(n) => n.as_i64().map(Some).ok_or_else(|| invalid(format!("{k}: ganze Zahl erwartet"))),
            _ => Err(invalid(format!("{k}: Portnummer erwartet"))),
        }
    };
    let flag = |v: &J, k: &str| -> Result<bool> {
        match v {
            J::Bool(b) => Ok(*b),
            J::Number(n) => Ok(n.as_i64().unwrap_or(0) != 0),
            _ => Err(invalid(format!("{k}: true oder false erwartet"))),
        }
    };
    for (k, v) in obj {
        let key = k.to_lowercase();
        // the read-only fields of the view come back unchanged from the GUI
        // the signature (v36) gave way to the footer of the organisation (v45): ignored
        if matches!(key.as_str(), "id" | "passwort_in_ini" | "passwort_fehler" | "ini_abschnitt" | "ini_zeilen" | "verwendet_fuer" | "versand" | "benutzer" | "signatur") {
            continue;
        }
        if key.contains("pass") || key.contains("secret") || key.contains("kennwort") {
            return Err(invalid(
                "Passwörter nimmt ElagER hier nicht an: sie stehen nur in der elager.ini des Servers (Abschnitt [Mail.<Kurzname>], Passwort=…)",
            ));
        }
        match key.as_str() {
            "kurzname" => a.kurzname = text(v, k)?.unwrap_or_default(),
            "bezeichnung" => a.bezeichnung = text(v, k)?,
            "absender_email" => a.absender_email = text(v, k)?.unwrap_or_default(),
            "absender_name" => a.absender_name = text(v, k)?,
            "smtp_server" => a.smtp_server = text(v, k)?,
            "smtp_port" => a.smtp_port = port(v, "SMTP-Port")?,
            "smtp_sicherheit" => a.smtp_sicherheit = text(v, k)?.unwrap_or_else(|| "starttls".into()).to_lowercase(),
            "smtp_benutzer" => a.smtp_benutzer = text(v, k)?,
            "imap_server" => a.imap_server = text(v, k)?,
            "imap_port" => a.imap_port = port(v, "IMAP-Port")?,
            "imap_sicherheit" => a.imap_sicherheit = text(v, k)?.unwrap_or_else(|| "tls".into()).to_lowercase(),
            "imap_benutzer" => a.imap_benutzer = text(v, k)?,
            "ordner_gesendet" => a.ordner_gesendet = text(v, k)?,
            "ordner_eingang" => a.ordner_eingang = text(v, k)?,
            "zwecke" => {
                let list: Vec<String> = match v {
                    J::Null => vec![],
                    J::String(s) => s.split([',', ';']).map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect(),
                    J::Array(xs) => xs.iter().map(|x| x.as_str().map(|s| s.trim().to_lowercase()).ok_or_else(|| invalid("Zwecke: Liste von Texten erwartet"))).collect::<Result<_>>()?,
                    _ => return Err(invalid("Zwecke: Liste von Texten erwartet")),
                };
                if let Some(u) = list.iter().find(|z| !PURPOSES.iter().any(|(p, _)| p == z)) {
                    return Err(invalid(format!("Unbekannter Zweck „{u}“ (bekannt: {})", PURPOSES.iter().map(|p| p.0).collect::<Vec<_>>().join(", "))));
                }
                a.zwecke = parse_purposes(&list.join(","));
            }
            "standard" => a.standard = flag(v, "Standard")?,
            "aktiv" => a.aktiv = flag(v, "Aktiv")?,
            "benutzer_id" => {
                a.benutzer_id = match v {
                    J::Null => None,
                    J::String(s) if s.trim().is_empty() => None,
                    J::String(s) => Some(s.trim().parse::<i64>().map_err(|_| invalid(format!("Benutzer: „{s}“ ist keine Benutzer-ID")))?),
                    J::Number(n) => Some(n.as_i64().ok_or_else(|| invalid("Benutzer: ganze Zahl erwartet"))?),
                    _ => return Err(invalid("Benutzer: Benutzer-ID oder null erwartet")),
                }
            }
            _ => return Err(invalid(format!("Unbekanntes Feld {k} eines Mailkontos"))),
        }
    }
    let mut errs = vec![];
    match check_kurzname(&a.kurzname) {
        Ok(k) => a.kurzname = k,
        Err(e) => errs.push(e.to_string()),
    }
    if a.absender_email.is_empty() {
        errs.push("Absender-Adresse fehlt".into());
    } else if let Err(e) = crate::mail::mailbox(&a.absender_email) {
        errs.push(format!("Absender: {e}"));
    } else if a.absender_email.contains('<') {
        errs.push("Absender: nur die Adresse eintragen, den Namen im Feld Anzeigename".into());
    }
    if let Some(n) = &a.absender_name {
        if n.contains(['\r', '\n', '<', '>', '"']) {
            errs.push("Anzeigename: keine Zeilenumbrüche, <, > oder \"".into());
        }
    }
    for (sec, what) in [(&a.smtp_sicherheit, "SMTP-Verschlüsselung"), (&a.imap_sicherheit, "IMAP-Verschlüsselung")] {
        if !SECURITY.contains(&sec.as_str()) {
            errs.push(format!("{what} „{sec}“ unbekannt: starttls, tls oder none"));
        }
    }
    for (p, what) in [(a.smtp_port, "SMTP-Port"), (a.imap_port, "IMAP-Port")] {
        if p.is_some_and(|p| !(1..=65535).contains(&p)) {
            errs.push(format!("{what}: 1 bis 65535"));
        }
    }
    match check_host(a.smtp_server.take(), "SMTP-Server") {
        Ok(h) => a.smtp_server = h,
        Err(e) => errs.push(e.to_string()),
    }
    match check_host(a.imap_server.take(), "IMAP-Server") {
        Ok(h) => a.imap_server = h,
        Err(e) => errs.push(e.to_string()),
    }
    if a.smtp_server.is_none() && a.smtp_benutzer.is_some() {
        errs.push("SMTP-Benutzer ohne SMTP-Server: das lokale Relay (localhost) nimmt keine Anmeldung".into());
    }
    if a.smtp_server.is_some() && a.smtp_benutzer.is_some() && a.smtp_sicherheit == "none" {
        errs.push("SMTP-Anmeldung nur verschlüsselt: starttls oder tls wählen (sonst ginge das Passwort im Klartext)".into());
    }
    if a.imap_server.is_some() && a.imap_sicherheit == "none" {
        errs.push("IMAP nur verschlüsselt: tls oder starttls wählen (die Anmeldung schickt das Passwort)".into());
    }
    if a.imap_server.is_none() && (a.imap_benutzer.is_some() || a.ordner_gesendet.is_some() || a.ordner_eingang.is_some()) {
        errs.push("IMAP-Benutzer und Ordner brauchen einen IMAP-Server".into());
    }
    for (f, what) in [(&mut a.ordner_gesendet, "Ordner Gesendet"), (&mut a.ordner_eingang, "Ordner Eingang")] {
        if let Err(e) = check_folder(f.clone(), what) {
            errs.push(e.to_string());
        }
    }
    if a.standard && !a.aktiv {
        errs.push("Ein inaktives Konto kann nicht Standard sein".into());
    }
    if a.is_personal() && !a.zwecke.is_empty() {
        errs.push("Ein persönliches Postfach dient nur seinem Besitzer und hat keine Zwecke".into());
    }
    if a.is_personal() && a.standard {
        errs.push("Ein persönliches Postfach kann nicht Standardkonto sein".into());
    }
    match errs.is_empty() {
        true => Ok(()),
        false => Err(invalid(format!("Mailkonto ungültig: {}", errs.join("; ")))),
    }
}

/// Whether the connection of `new` differs from `old` (server, port,
/// security, user of SMTP or IMAP, or the short name that names the
/// password); a new account counts as changed.
pub fn connection_changed(old: Option<&MailAccount>, new: &MailAccount) -> bool {
    let Some(o) = old else { return true };
    !o.kurzname.eq_ignore_ascii_case(&new.kurzname)
        || o.smtp_server != new.smtp_server
        || o.smtp_port != new.smtp_port
        || o.smtp_sicherheit != new.smtp_sicherheit
        || o.smtp_benutzer != new.smtp_benutzer
        || o.imap_server != new.imap_server
        || o.imap_port != new.imap_port
        || o.imap_sicherheit != new.imap_sicherheit
        // the IMAP login (it falls back to the sender) counts only with an IMAP server
        || (new.imap_server.is_some() && o.imap_user() != new.imap_user())
}

/// Creates (no `id`) or changes (`id`) an account; omitted keys keep their
/// value (a new account: active, not the default).
/// `guard` sees the old and the checked new account before anything is
/// written (the API's rights check for connection changes). Marking one as
/// default clears the mark elsewhere.
pub async fn save(db: &Db, actor: &Actor, input: &J, guard: impl FnOnce(Option<&MailAccount>, &MailAccount) -> Result<()>) -> Result<MailAccount> {
    need_table(db, &*db.schema().await)?;
    let id = match input.get("id") {
        None | Some(J::Null) => None,
        Some(v) => Some(v.as_i64().ok_or_else(|| invalid("id: ganze Zahl erwartet"))?),
    };
    let mut tx = db.begin(&actor.user).await?;
    // all accounts under lock: two concurrent saves of a default or a name wait for each other
    let lock = tx.for_update();
    let cols = cols(&tx.schema);
    let rows = tx.query(&format!("SELECT {cols} FROM {TABLE}{lock}"), &[]).await?;
    let all: Vec<MailAccount> = rows.iter().map(of).collect();
    let old = match id {
        Some(id) => Some(all.iter().find(|a| a.id == Some(id)).cloned().ok_or_else(|| not_found(format!("Mailkonto #{id} nicht gefunden")))?),
        None => None,
    };
    let mut a = match &old {
        Some(o) => o.clone(),
        None => MailAccount {
            smtp_sicherheit: "starttls".into(),
            imap_sicherheit: "tls".into(),
            aktiv: true,
            // never the default by itself: sending through an account is chosen explicitly
            standard: false,
            ..Default::default()
        },
    };
    apply(&mut a, input)?;
    if let Some(d) = all.iter().find(|x| x.id != id && x.kurzname.eq_ignore_ascii_case(&a.kurzname)) {
        return Err(conflict(format!("Den Kurznamen „{}“ hat schon Mailkonto #{}", a.kurzname, d.id.unwrap_or(0))));
    }
    guard(old.as_ref(), &a)?;
    let t = |o: &Option<String>| o.clone().map(Value::Text).unwrap_or(Value::Null);
    let n = |o: Option<i64>| o.map(Value::Int).unwrap_or(Value::Null);
    let d = crate::data! {
        "kurzname" => a.kurzname.clone(), "bezeichnung" => t(&a.bezeichnung),
        "absender_email" => a.absender_email.clone(), "absender_name" => t(&a.absender_name),
        "smtp_server" => t(&a.smtp_server), "smtp_port" => n(a.smtp_port), "smtp_sicherheit" => a.smtp_sicherheit.clone(), "smtp_benutzer" => t(&a.smtp_benutzer),
        "imap_server" => t(&a.imap_server), "imap_port" => n(a.imap_port), "imap_sicherheit" => a.imap_sicherheit.clone(), "imap_benutzer" => t(&a.imap_benutzer),
        "ordner_gesendet" => t(&a.ordner_gesendet), "ordner_eingang" => t(&a.ordner_eingang),
        "zwecke" => a.zwecke.join(","),
        "standard" => a.standard as i64, "aktiv" => a.aktiv as i64,
    };
    let mut d = d;
    if has_owner(&tx.schema) {
        if let Some(uid) = a.benutzer_id {
            if tx.query_one(&format!("SELECT ID FROM {} WHERE ID = ?", crate::auth::USERS), &[Value::Int(uid)]).await?.is_none() {
                return Err(not_found(format!("Benutzer #{uid} nicht gefunden")));
            }
            if let Some(o) = all.iter().find(|x| x.id != id && x.benutzer_id == Some(uid)) {
                return Err(conflict(format!("Dieser Benutzer hat schon ein persönliches Postfach: Mailkonto „{}“", o.kurzname)));
            }
        }
        d.insert("benutzer_id".into(), a.benutzer_id.map(Value::Int).unwrap_or(Value::Null));
    } else if a.benutzer_id.is_some() {
        return Err(invalid("Persönliche Postfächer brauchen die ElagER-Erweiterung v45 (ElagER einmal mit beschreibbarer Datenbank starten)"));
    }
    if let Some((col, max)) = d.iter().find_map(|(k, v)| super::misc::too_long(&tx.schema, TABLE, k, v)) {
        return Err(invalid(format!("Feld {col}: höchstens {max} Zeichen")));
    }
    if a.standard {
        for o in all.iter().filter(|x| x.standard && x.id != id).filter_map(|x| x.id) {
            crud::update(&mut tx, TABLE, o, &crate::data! {"standard" => 0i64}).await?;
        }
    }
    let id = match id {
        Some(id) => {
            crud::update(&mut tx, TABLE, id, &d).await?;
            id
        }
        None => crud::insert(&mut tx, TABLE, &d).await?,
    };
    let r = tx.query_one(&format!("SELECT {cols} FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)]).await?.ok_or_else(|| not_found("Mailkonto verschwunden"))?;
    tx.commit().await?;
    Ok(of(&r))
}

/// Deletes an account (the send logs keep the sender as text). The password
/// lines in the elager.ini stay until the administrator removes them.
pub async fn delete(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    need_table(db, &*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    if crud::lock_row(&mut tx, TABLE, id).await?.is_none() {
        return Err(not_found(format!("Mailkonto #{id} nicht gefunden")));
    }
    crud::delete(&mut tx, TABLE, id).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
#[path = "mail_accounts_tests.rs"]
pub(crate) mod tests;
