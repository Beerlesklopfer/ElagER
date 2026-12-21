// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Login of browser users: ElagER's own users (`elager_benutzer`) with a
//! configurable role each (`elager_rolle`, a set of [`Right`]s), passwords
//! hashed with argon2id, browser sessions in memory, workstation sessions
//! (`elager-cli login`) in memory and, hashed, in `elager_cli_sitzung` (they
//! survive a restart of the server), failed logins rate-limited.
//!
//! MCP/AI clients and scripts keep the bearer token; a loopback server without
//! proxy and token stays open as before. Reading needs no right; every write
//! endpoint needs one (see `api::route_right`). The password hash never leaves
//! this module: the structs sent out ([`UserInfo`], [`RoleInfo`]) do not have it.

use crate::db::{Db, Row, RowExt, Value};
use crate::domain::{conflict, invalid, not_found, Actor};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as J};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const USERS: &str = "elager_benutzer";
pub const ROLES: &str = "elager_rolle";
/// Workstation sessions (v20): SHA-256 of the secret, user, workstation, end and
/// renewal limit (Unix seconds). Read when a bearer secret is not in memory (after
/// a restart), so a package update no longer logs out every `elager-cli`.
pub const CLI_SESSIONS: &str = "elager_cli_sitzung";

/// Name of the session cookie.
pub const COOKIE: &str = "elager_session";
/// A session ends after this long without a request …
pub const IDLE: Duration = Duration::from_secs(12 * 3600);
/// … and in any case this long after the login.
pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
/// Default lifetime of a workstation session (`elager-cli login`), like a
/// Kerberos ticket; `[Server] CliSitzung` (hours) changes it.
pub const CLI_LIFETIME: Duration = Duration::from_secs(10 * 3600);
/// A workstation session can be renewed while valid, up to this long after the login.
pub const CLI_RENEW_MAX: Duration = Duration::from_secs(7 * 24 * 3600);
/// Bounds of `[Server] CliSitzung`.
pub const CLI_LIFETIME_MIN: Duration = Duration::from_secs(5 * 60);
pub const CLI_LIFETIME_MAX: Duration = Duration::from_secs(7 * 24 * 3600);
/// Longest workstation label kept.
const MAX_CLIENT: usize = 80;
/// User, role and rights of a session are re-read from the database this often.
const RECHECK: Duration = Duration::from_secs(60);
/// Failed logins are counted over this window …
const FAIL_WINDOW: Duration = Duration::from_secs(15 * 60);
/// … at most this many per user name from one address (a name is never locked
/// for everybody: nobody can lock the admin out from elsewhere) …
const FAIL_PER_NAME: u32 = 5;
/// … and this many per client address.
const FAIL_PER_IP: u32 = 20;
/// Brake per account, from every address together: after `BRAKE_FREE` failed
/// logins of an account the next one waits `BRAKE_BASE · BRAKE_FACTOR^(n − BRAKE_FREE)`
/// seconds after the last failure (a·xⁿ), at most `BRAKE_MAX`; a good login ends it,
/// and it is forgotten `BRAKE_FORGET` after the last failure. Slows guessing spread
/// over many addresses. An address the account logged in from before (within
/// `BRAKE_TRUST`) is not braked: whoever guesses elsewhere cannot lock the owner out.
const BRAKE_FREE: u32 = 3;
const BRAKE_BASE: u64 = 1;
const BRAKE_FACTOR: u64 = 2;
const BRAKE_MAX: Duration = Duration::from_secs(15 * 60);
const BRAKE_FORGET: Duration = Duration::from_secs(24 * 3600);
const BRAKE_TRUST: Duration = Duration::from_secs(30 * 24 * 3600);
/// Entries kept at most (failures and trusted addresses each); beyond that nothing
/// new is noted (the limits per address still hold).
const BRAKE_CAP: usize = 10_000;
/// A good Basic login (WebDAV sends name and password with every request) is
/// remembered this long, so not every request runs argon2.
const BASIC_TTL: Duration = Duration::from_secs(300);

/// The account brake (see `BRAKE_FREE`).
#[derive(Default)]
struct Brake {
    /// account key → failed logins and time of the last one
    fails: HashMap<String, (u32, Instant)>,
    /// (account key, address) with a good login: not braked
    trusted: HashMap<(String, String), Instant>,
    swept: Option<Instant>,
}

impl Brake {
    /// Drops old entries, at most once a minute (no full scan per login).
    fn sweep(&mut self) {
        if self.swept.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            return;
        }
        self.swept = Some(Instant::now());
        self.fails.retain(|_, (_, t)| t.elapsed() < BRAKE_FORGET);
        self.trusted.retain(|_, t| t.elapsed() < BRAKE_TRUST);
    }

    /// How long the account must wait before a login from `ip`.
    fn wait(&self, key: &str, ip: &str) -> Duration {
        if self.trusted.get(&(key.to_string(), ip.to_string())).is_some_and(|t| t.elapsed() < BRAKE_TRUST) {
            return Duration::ZERO;
        }
        match self.fails.get(key) {
            Some((n, t)) if t.elapsed() < BRAKE_FORGET => brake_delay(*n).saturating_sub(t.elapsed()),
            _ => Duration::ZERO,
        }
    }

    fn failed(&mut self, key: &str) {
        if !self.fails.contains_key(key) && self.fails.len() >= BRAKE_CAP {
            self.sweep();
            if self.fails.len() >= BRAKE_CAP {
                return;
            }
        }
        let e = self.fails.entry(key.to_string()).or_insert((0, Instant::now()));
        if e.1.elapsed() >= BRAKE_FORGET {
            e.0 = 0;
        }
        *e = (e.0.saturating_add(1), Instant::now());
    }

    fn succeeded(&mut self, key: &str, ip: &str) {
        self.fails.remove(key);
        let k = (key.to_string(), ip.to_string());
        if !self.trusted.contains_key(&k) && self.trusted.len() >= BRAKE_CAP {
            self.sweep();
            if self.trusted.len() >= BRAKE_CAP {
                return;
            }
        }
        self.trusted.insert(k, Instant::now());
    }
}

/// Brake key of an account: the user id when the name is known (any spelling the
/// database takes as the same name), else the name in lower case.
fn brake_key(user: Option<&UserInfo>, name: &str) -> String {
    match user {
        Some(u) => format!("id:{}", u.id),
        None => format!("n:{}", name.trim().to_lowercase()),
    }
}

/// The wait after `n` counted attempts of one name (see `BRAKE_FREE`).
fn brake_delay(n: u32) -> Duration {
    if n < BRAKE_FREE {
        return Duration::ZERO;
    }
    let secs = BRAKE_FACTOR.checked_pow(n - BRAKE_FREE).and_then(|p| p.checked_mul(BRAKE_BASE)).unwrap_or(u64::MAX);
    Duration::from_secs(secs).min(BRAKE_MAX)
}

/// Password checks running at the same time (argon2 takes ~19 MiB and a CPU each) …
const VERIFY_PARALLEL: usize = 3;
/// … and waiting for one; more get 429 at once.
const VERIFY_QUEUE: usize = 32;
/// Longest wait for a free password check.
const VERIFY_WAIT: Duration = Duration::from_secs(10);
/// Whether login is set up is re-read this often (another server on the same database).
const LOGIN_RECHECK: Duration = Duration::from_secs(30);

pub const MIN_PASSWORD: usize = 8;
const MAX_PASSWORD: usize = 256;
const MAX_NAME: usize = 50;

/// The one message for an unknown user, a wrong password and a disabled user.
pub const LOGIN_FAILED: &str = "Benutzername oder Kennwort falsch";
pub const TOO_MANY: &str = "Zu viele Fehlversuche – bitte in einigen Minuten erneut versuchen";

// ---------------------------------------------------------------- rights

/// A right beyond reading. Reading is allowed to every role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Right {
    /// book stock, storage places, transfers, boxes
    Bestand,
    /// parts, variants, packages, addresses, datasheets, pictures
    Teile,
    /// orders, supplier offers, prices
    Bestellungen,
    /// projects, BOM import, revisions, CAD files
    Projekte,
    /// labels and Kanban cards
    Drucken,
    /// settings, printers, server tools
    Einstellungen,
    /// users and roles
    Benutzer,
    /// the mail app: read, send and file the mail of all mail accounts
    Mail,
}

impl Right {
    pub const ALL: [Right; 8] = [Right::Bestand, Right::Teile, Right::Bestellungen, Right::Projekte, Right::Drucken, Right::Einstellungen, Right::Benutzer, Right::Mail];

    pub fn as_str(self) -> &'static str {
        match self {
            Right::Bestand => "bestand",
            Right::Teile => "teile",
            Right::Bestellungen => "bestellungen",
            Right::Projekte => "projekte",
            Right::Drucken => "drucken",
            Right::Einstellungen => "einstellungen",
            Right::Benutzer => "benutzer",
            Right::Mail => "mail",
        }
    }

    /// German name for messages.
    pub fn label(self) -> &'static str {
        match self {
            Right::Bestand => "Bestand",
            Right::Teile => "Teile",
            Right::Bestellungen => "Bestellungen",
            Right::Projekte => "Projekte",
            Right::Drucken => "Drucken",
            Right::Einstellungen => "Einstellungen",
            Right::Benutzer => "Benutzer",
            Right::Mail => "Mail",
        }
    }

    pub fn parse(s: &str) -> Option<Right> {
        let s = s.trim().to_lowercase();
        Right::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

/// Rights stored in `elager_rolle.Rechte` (unknown words and `lesen` are ignored).
pub fn parse_rights(s: &str) -> Vec<Right> {
    let mut v: Vec<Right> = s.split([',', ' ', ';']).filter_map(Right::parse).collect();
    v.sort_by_key(|r| Right::ALL.iter().position(|x| x == r));
    v.dedup();
    v
}

pub fn rights_text(rights: &[Right]) -> String {
    let mut v = rights.to_vec();
    v.sort_by_key(|r| Right::ALL.iter().position(|x| x == r));
    v.dedup();
    v.iter().map(|r| r.as_str()).collect::<Vec<_>>().join(",")
}

/// Roles created with the table (name, rights, info). Plain ASCII-safe SQL literals.
pub const DEFAULT_ROLES: &[(&str, &[Right], &str)] = &[
    ("admin", &Right::ALL, "Alles, auch Benutzer und Einstellungen"),
    ("lager", &[Right::Bestand, Right::Teile, Right::Drucken], "Bestand buchen, Teile pflegen, Etiketten drucken"),
    ("entwickler", &[Right::Projekte, Right::Teile, Right::Drucken], "Projekte, Teile pflegen, Etiketten drucken"),
    ("buchhaltung", &[Right::Bestellungen], "Bestellungen und Preise, Lagerwert lesen"),
    ("lesen", &[], "Nur lesen"),
];

// ---------------------------------------------------------------- passwords

/// Length and content rules of a new password.
pub fn check_password(pw: &str) -> Result<()> {
    let n = pw.chars().count();
    if n < MIN_PASSWORD {
        return Err(invalid(format!("Das Kennwort muss mindestens {MIN_PASSWORD} Zeichen lang sein")));
    }
    if n > MAX_PASSWORD {
        return Err(invalid(format!("Das Kennwort darf höchstens {MAX_PASSWORD} Zeichen lang sein")));
    }
    if pw.chars().any(char::is_control) {
        return Err(invalid("Das Kennwort darf keine Steuerzeichen enthalten"));
    }
    Ok(())
}

/// argon2id hash (PHC string with a random salt). CPU-heavy: call it off the runtime threads.
pub fn hash_password(pw: &str) -> Result<String> {
    use argon2::password_hash::{PasswordHasher, SaltString};
    check_password(pw)?;
    let salt = SaltString::generate(&mut rand_core::OsRng);
    argon2::Argon2::default()
        .hash_password(pw.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("Kennwort nicht verschlüsselbar: {e}"))
}

/// Compares in constant time (by the crate); false for a damaged hash.
pub fn verify_password(pw: &str, hash: &str) -> bool {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};
    let Ok(parsed) = PasswordHash::new(hash) else { return false };
    argon2::Argon2::default().verify_password(pw.as_bytes(), &parsed).is_ok()
}

/// A hash that matches nothing anyone types: verified for unknown users, so
/// they take as long as known ones.
fn dummy_hash() -> &'static str {
    static H: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    H.get_or_init(|| hash_password("elager-dummy-password-never-valid").unwrap_or_default())
}

/// [`hash_password`] on a blocking thread.
pub async fn hash_blocking(pw: String) -> Result<String> {
    tokio::task::spawn_blocking(move || hash_password(&pw)).await?
}

// ---------------------------------------------------------------- database

/// A user as sent out: never with the password hash.
#[derive(Clone, Debug, Serialize)]
pub struct UserInfo {
    pub id: i64,
    pub name: String,
    pub rolle_id: Option<i64>,
    pub rolle: Option<String>,
    pub aktiv: bool,
    pub letzte_anmeldung: Option<String>,
    pub info: Option<String>,
    /// contact data (v45): the clerk of the documents the user finalizes
    pub anzeigename: Option<String>,
    pub email: Option<String>,
    pub telefon: Option<String>,
    pub funktion: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RoleInfo {
    pub id: i64,
    pub name: String,
    pub rechte: Vec<Right>,
    pub info: Option<String>,
    /// users with this role
    pub benutzer: i64,
}

/// The tables exist (extension v14 or newer).
pub async fn available(db: &Db) -> bool {
    let s = db.schema().await;
    s.has_table(USERS) && s.has_table(ROLES)
}

async fn require_tables(db: &Db) -> Result<()> {
    if !available(db).await {
        return Err(conflict(
            "Die Benutzerverwaltung braucht die ElagER-Erweiterung v14 (elager db install, oder ElagER einmal als Server starten, um sie zu aktualisieren)",
        ));
    }
    Ok(())
}

const USER_COLS: &str = "u.ID, u.Name, u.Rolle_ID, r.Name AS rolle, r.Rechte AS rechte, u.Aktiv, u.Letzte_Anmeldung, u.Info";

/// The contact columns of a user (v45, `ddl_sender::USER_COLS`).
pub fn has_profile(schema: &crate::db::Schema) -> bool {
    schema.has_col(USERS, "anzeigename")
}

/// The columns read for a user: with the contact data from v45 on.
async fn user_cols(db: &Db) -> String {
    match has_profile(&*db.schema().await) {
        true => format!("{USER_COLS}, u.Anzeigename, u.Email, u.Telefon, u.Funktion"),
        false => USER_COLS.to_string(),
    }
}

fn user_from(r: &Row) -> UserInfo {
    UserInfo {
        id: r.int("id").unwrap_or(0),
        name: r.text("name").unwrap_or_default(),
        rolle_id: r.int("rolle_id"),
        rolle: r.text("rolle"),
        aktiv: r.int("aktiv").unwrap_or(0) != 0,
        letzte_anmeldung: r.text("letzte_anmeldung"),
        info: r.text("info"),
        anzeigename: profile_text(r, "anzeigename"),
        email: profile_text(r, "email"),
        telefon: profile_text(r, "telefon"),
        funktion: profile_text(r, "funktion"),
    }
}

fn profile_text(r: &Row, k: &str) -> Option<String> {
    r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub async fn list_users(db: &Db) -> Result<Vec<UserInfo>> {
    require_tables(db).await?;
    let rows = db
        .query(&format!("SELECT {} FROM {USERS} u LEFT JOIN {ROLES} r ON r.ID = u.Rolle_ID ORDER BY u.Name", user_cols(db).await), &[])
        .await?;
    Ok(rows.iter().map(user_from).collect())
}

pub async fn get_user(db: &Db, id: i64) -> Result<UserInfo> {
    require_tables(db).await?;
    let r = db
        .query_one(&format!("SELECT {} FROM {USERS} u LEFT JOIN {ROLES} r ON r.ID = u.Rolle_ID WHERE u.ID = ?", user_cols(db).await), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Benutzer #{id} nicht gefunden")))?;
    Ok(user_from(&r))
}

/// User with rights (for a session), None if unknown.
async fn user_access(db: &Db, id: i64) -> Result<Option<(UserInfo, Vec<Right>)>> {
    let r = db
        .query_one(&format!("SELECT {} FROM {USERS} u LEFT JOIN {ROLES} r ON r.ID = u.Rolle_ID WHERE u.ID = ?", user_cols(db).await), &[Value::Int(id)])
        .await?;
    Ok(r.map(|r| (user_from(&r), parse_rights(&r.text("rechte").unwrap_or_default()))))
}

/// For the login: user, rights and hash, by name (case-insensitive).
async fn find_login(db: &Db, name: &str) -> Result<Option<(UserInfo, Vec<Right>, String)>> {
    let r = db
        .query_one(
            &format!("SELECT {}, u.Passwort_Hash FROM {USERS} u LEFT JOIN {ROLES} r ON r.ID = u.Rolle_ID WHERE LOWER(u.Name) = LOWER(?)", user_cols(db).await),
            &[Value::Text(name.trim().to_string())],
        )
        .await?;
    Ok(r.map(|r| (user_from(&r), parse_rights(&r.text("rechte").unwrap_or_default()), r.text("passwort_hash").unwrap_or_default())))
}

/// The rights of the active user `name` (case-insensitive); None: no such
/// user or inactive. For the MCP tools that act for a named user (mail app).
pub async fn user_rights(db: &Db, name: &str) -> Result<Option<Vec<Right>>> {
    if !available(db).await {
        return Ok(None);
    }
    Ok(find_login(db, name).await?.filter(|(u, _, _)| u.aktiv).map(|(_, r, _)| r))
}

async fn find_user_id(db: &Db, name: &str) -> Result<i64> {
    db.query_one(&format!("SELECT ID FROM {USERS} WHERE LOWER(Name) = LOWER(?)"), &[Value::Text(name.trim().to_string())])
        .await?
        .and_then(|r| r.int("id"))
        .ok_or_else(|| not_found(format!("Benutzer {} nicht gefunden", name.trim())))
}

pub async fn list_roles(db: &Db) -> Result<Vec<RoleInfo>> {
    require_tables(db).await?;
    let rows = db
        .query(
            &format!("SELECT r.ID, r.Name, r.Rechte, r.Info, (SELECT COUNT(*) FROM {USERS} u WHERE u.Rolle_ID = r.ID) AS n FROM {ROLES} r ORDER BY r.Name"),
            &[],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| RoleInfo {
            id: r.int("id").unwrap_or(0),
            name: r.text("name").unwrap_or_default(),
            rechte: parse_rights(&r.text("rechte").unwrap_or_default()),
            info: r.text("info"),
            benutzer: r.int("n").unwrap_or(0),
        })
        .collect())
}

/// Role id by name (case-insensitive) or by number.
async fn role_id(tx: &mut crate::db::Tx, role: &str) -> Result<i64> {
    let role = role.trim();
    if let Ok(id) = role.parse::<i64>() {
        if tx.query_one(&format!("SELECT ID FROM {ROLES} WHERE ID = ?"), &[Value::Int(id)]).await?.is_some() {
            return Ok(id);
        }
    }
    tx.query_one(&format!("SELECT ID FROM {ROLES} WHERE LOWER(Name) = LOWER(?)"), &[Value::Text(role.into())])
        .await?
        .and_then(|r| r.int("id"))
        .ok_or_else(|| invalid(format!("Rolle {role} gibt es nicht")))
}

fn clean_name(name: &str, what: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        return Err(invalid(format!("{what}: Name fehlt")));
    }
    if n.chars().count() > MAX_NAME {
        return Err(invalid(format!("{what}: Name höchstens {MAX_NAME} Zeichen")));
    }
    if n.chars().any(char::is_control) {
        return Err(invalid(format!("{what}: Name ohne Steuerzeichen")));
    }
    Ok(n.to_string())
}

async fn check_unique(tx: &mut crate::db::Tx, table: &str, name: &str, id: Option<i64>, what: &str) -> Result<()> {
    let r = tx
        .query_one(&format!("SELECT ID FROM {table} WHERE LOWER(Name) = LOWER(?) AND ID <> ?"), &[Value::Text(name.into()), Value::Int(id.unwrap_or(0))])
        .await?;
    if r.is_some() {
        return Err(conflict(format!("{what} {name} existiert bereits")));
    }
    Ok(())
}

/// Active users whose role may manage users.
async fn admins(tx: &mut crate::db::Tx) -> Result<usize> {
    let rows = tx
        .query(&format!("SELECT r.Rechte FROM {USERS} u JOIN {ROLES} r ON r.ID = u.Rolle_ID WHERE u.Aktiv <> 0"), &[])
        .await?;
    Ok(rows.iter().filter(|r| parse_rights(&r.text("rechte").unwrap_or_default()).contains(&Right::Benutzer)).count())
}

/// Locks the users (PostgreSQL/MySQL row locks; SQLite holds the write lock of
/// the transaction anyway): changes of users and roles run one after the other,
/// so two of them cannot each remove "another" last admin.
async fn lock_users(tx: &mut crate::db::Tx) -> Result<()> {
    let lock = tx.for_update();
    tx.query(&format!("SELECT ID FROM {USERS}{lock}"), &[]).await?;
    Ok(())
}

/// Refuses a change after which users exist but none of them is active with
/// the right `benutzer`: nobody could manage users any more. The first user
/// therefore needs such a role (e.g. admin).
async fn keep_an_admin(tx: &mut crate::db::Tx) -> Result<()> {
    let users = tx.scalar(&format!("SELECT COUNT(*) AS n FROM {USERS}"), &[]).await?.as_i64().unwrap_or(0);
    if users > 0 && admins(tx).await? == 0 {
        return Err(conflict(
            "Das geht nicht: es muss immer einen aktiven Benutzer mit dem Recht „Benutzer“ geben, der Benutzer und Rollen verwalten kann (der erste Benutzer braucht eine solche Rolle, z. B. admin)",
        ));
    }
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
pub struct NewUser {
    pub name: String,
    pub password: Option<String>,
    /// role id or name
    pub rolle: Option<J>,
    pub rolle_id: Option<i64>,
    pub aktiv: Option<bool>,
    pub info: Option<String>,
    /// contact data (v45)
    #[serde(flatten)]
    pub profil: ProfilePatch,
}

/// Contact data of a user (v45): absent fields stay, `null` or "" clears.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct ProfilePatch {
    #[serde(default, deserialize_with = "some_option")]
    pub anzeigename: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_option")]
    pub email: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_option")]
    pub telefon: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_option")]
    pub funktion: Option<Option<String>>,
}

impl ProfilePatch {
    /// The columns to write, checked (lengths, e-mail address, no control
    /// characters).
    pub fn data(&self) -> Result<crate::db::crud::Data> {
        let mut d = crate::db::crud::Data::new();
        let fields: [(&str, &str, &Option<Option<String>>, usize); 4] = [
            ("anzeigename", "Anzeigename", &self.anzeigename, 100),
            ("email", "E-Mail", &self.email, 250),
            ("telefon", "Telefon", &self.telefon, 50),
            ("funktion", "Funktion", &self.funktion, 100),
        ];
        for (col, label, v, max) in fields {
            let Some(v) = v else { continue };
            let v = v.as_deref().map(str::trim).filter(|s| !s.is_empty());
            if let Some(t) = v {
                if t.chars().count() > max {
                    return Err(invalid(format!("{label}: höchstens {max} Zeichen")));
                }
                if t.chars().any(char::is_control) {
                    return Err(invalid(format!("{label}: keine Steuerzeichen")));
                }
                if col == "email" && t.parse::<lettre::Address>().is_err() {
                    return Err(invalid(format!("E-Mail „{t}“ ist keine gültige Adresse")));
                }
            }
            d.insert(col.into(), v.map(|t| Value::Text(t.to_string())).unwrap_or(Value::Null));
        }
        Ok(d)
    }
}

/// Refusal of contact data on a database before v45.
const NO_PROFILE: &str = "Anzeigename, E-Mail, Telefon und Funktion brauchen die ElagER-Erweiterung v45 (ElagER einmal mit beschreibbarer Datenbank starten)";

fn role_ref(rolle: &Option<J>, rolle_id: Option<i64>) -> Option<String> {
    rolle_id.map(|i| i.to_string()).or_else(|| match rolle {
        Some(J::String(s)) => Some(s.clone()),
        Some(J::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

/// Creates a user with an already hashed password.
pub async fn create_user(db: &Db, actor: &Actor, u: &NewUser, hash: String) -> Result<UserInfo> {
    require_tables(db).await?;
    let name = clean_name(&u.name, "Benutzer")?;
    let role = role_ref(&u.rolle, u.rolle_id).ok_or_else(|| invalid("Benutzer: Rolle fehlt"))?;
    let info = u.info.clone().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let aktiv = u.aktiv.unwrap_or(true);
    let profile = u.profil.data()?;
    if !profile.is_empty() && !has_profile(&*db.schema().await) {
        return Err(invalid(NO_PROFILE));
    }
    let mut tx = db.begin(&actor.user).await?;
    lock_users(&mut tx).await?;
    check_unique(&mut tx, USERS, &name, None, "Benutzer").await?;
    let rid = role_id(&mut tx, &role).await?;
    let mut d = crate::data! {"name" => name.as_str(), "passwort_hash" => hash.as_str(), "rolle_id" => rid, "aktiv" => if aktiv { 1i64 } else { 0 }, "info" => info};
    d.extend(profile);
    let id = crate::db::crud::insert(&mut tx, USERS, &d).await?;
    keep_an_admin(&mut tx).await?;
    tx.commit().await?;
    get_user(db, id).await
}

#[derive(Debug, Default, Deserialize)]
pub struct UserPatch {
    pub name: Option<String>,
    pub rolle: Option<J>,
    pub rolle_id: Option<i64>,
    pub aktiv: Option<bool>,
    /// `null` or "" clears it
    #[serde(default, deserialize_with = "some_option")]
    pub info: Option<Option<String>>,
    /// contact data (v45)
    #[serde(flatten)]
    pub profil: ProfilePatch,
}

/// Tells an absent field (None) from an explicit `null` (Some(None)).
fn some_option<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?))
}

pub async fn update_user(db: &Db, actor: &Actor, id: i64, p: &UserPatch) -> Result<UserInfo> {
    require_tables(db).await?;
    let name = p.name.as_deref().map(|n| clean_name(n, "Benutzer")).transpose()?;
    let role = role_ref(&p.rolle, p.rolle_id);
    let aktiv = p.aktiv;
    let info = p.info.clone().map(|i| i.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    let profile = p.profil.data()?;
    if !profile.is_empty() && !has_profile(&*db.schema().await) {
        return Err(invalid(NO_PROFILE));
    }
    let mut tx = db.begin(&actor.user).await?;
    lock_users(&mut tx).await?;
    if tx.query_one(&format!("SELECT ID FROM {USERS} WHERE ID = ?"), &[Value::Int(id)]).await?.is_none() {
        return Err(not_found(format!("Benutzer #{id} nicht gefunden")));
    }
    let mut d = crate::db::crud::Data::new();
    if let Some(n) = name {
        check_unique(&mut tx, USERS, &n, Some(id), "Benutzer").await?;
        d.insert("name".into(), Value::Text(n));
    }
    if let Some(r) = role {
        d.insert("rolle_id".into(), Value::Int(role_id(&mut tx, &r).await?));
    }
    if let Some(a) = aktiv {
        d.insert("aktiv".into(), Value::Int(a as i64));
        if !a {
            delete_cli_rows(db, &mut tx, id).await?;
        }
    }
    if let Some(i) = info {
        d.insert("info".into(), i.into());
    }
    d.extend(profile);
    if !d.is_empty() {
        crate::db::crud::update(&mut tx, USERS, id, &d).await?;
    }
    keep_an_admin(&mut tx).await?;
    tx.commit().await?;
    get_user(db, id).await
}

/// The user's own contact data (profile page): only these four fields, by
/// the logged-in user themselves.
pub async fn update_profile(db: &Db, actor: &Actor, id: i64, p: &ProfilePatch) -> Result<UserInfo> {
    require_tables(db).await?;
    if !has_profile(&*db.schema().await) {
        return Err(invalid(NO_PROFILE));
    }
    let d = p.data()?;
    let mut tx = db.begin(&actor.user).await?;
    if tx.query_one(&format!("SELECT ID FROM {USERS} WHERE ID = ?"), &[Value::Int(id)]).await?.is_none() {
        return Err(not_found(format!("Benutzer #{id} nicht gefunden")));
    }
    if !d.is_empty() {
        crate::db::crud::update(&mut tx, USERS, id, &d).await?;
    }
    tx.commit().await?;
    get_user(db, id).await
}

pub async fn set_password(db: &Db, actor: &Actor, id: i64, hash: String) -> Result<()> {
    require_tables(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    if tx.query_one(&format!("SELECT ID FROM {USERS} WHERE ID = ?"), &[Value::Int(id)]).await?.is_none() {
        return Err(not_found(format!("Benutzer #{id} nicht gefunden")));
    }
    crate::db::crud::update(&mut tx, USERS, id, &crate::data! {"passwort_hash" => hash}).await?;
    // a new password ends the user's workstation sessions, also the stored ones
    delete_cli_rows(db, &mut tx, id).await?;
    tx.commit().await
}

async fn touch_login(db: &Db, user: &str, id: i64) -> Result<()> {
    // not through crud::update: a login is no change of the user (AendDatum stays)
    let mut tx = db.begin(user).await?;
    tx.execute(&format!("UPDATE {USERS} SET Letzte_Anmeldung = ? WHERE ID = ?"), &[Value::DateTime(crate::db::value::now()), Value::Int(id)]).await?;
    tx.commit().await
}

#[derive(Debug, Default, Deserialize)]
pub struct RoleInput {
    pub name: Option<String>,
    pub rechte: Option<Vec<String>>,
    #[serde(default, deserialize_with = "some_option")]
    pub info: Option<Option<String>>,
}

fn rights_input(v: &[String]) -> Result<String> {
    let mut out = Vec::new();
    for s in v {
        if s.trim().eq_ignore_ascii_case("lesen") {
            continue; // implicit
        }
        out.push(Right::parse(s).ok_or_else(|| invalid(format!("Unbekanntes Recht {s} (möglich: {})", rights_text(&Right::ALL))))?);
    }
    Ok(rights_text(&out))
}

pub async fn create_role(db: &Db, actor: &Actor, r: &RoleInput) -> Result<RoleInfo> {
    require_tables(db).await?;
    let name = clean_name(r.name.as_deref().unwrap_or(""), "Rolle")?;
    let rights = rights_input(r.rechte.as_deref().unwrap_or(&[]))?;
    let info = r.info.clone().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut tx = db.begin(&actor.user).await?;
    check_unique(&mut tx, ROLES, &name, None, "Rolle").await?;
    let id = crate::db::crud::insert(&mut tx, ROLES, &crate::data! {"name" => name.as_str(), "rechte" => rights, "info" => info}).await?;
    tx.commit().await?;
    role(db, id).await
}

async fn role(db: &Db, id: i64) -> Result<RoleInfo> {
    list_roles(db).await?.into_iter().find(|r| r.id == id).ok_or_else(|| not_found(format!("Rolle #{id} nicht gefunden")))
}

pub async fn update_role(db: &Db, actor: &Actor, id: i64, r: &RoleInput) -> Result<RoleInfo> {
    require_tables(db).await?;
    let name = r.name.as_deref().map(|n| clean_name(n, "Rolle")).transpose()?;
    let rights = r.rechte.as_deref().map(rights_input).transpose()?;
    let info = r.info.clone().map(|i| i.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    let mut tx = db.begin(&actor.user).await?;
    lock_users(&mut tx).await?;
    if tx.query_one(&format!("SELECT ID FROM {ROLES} WHERE ID = ?"), &[Value::Int(id)]).await?.is_none() {
        return Err(not_found(format!("Rolle #{id} nicht gefunden")));
    }
    let mut d = crate::db::crud::Data::new();
    if let Some(n) = name {
        check_unique(&mut tx, ROLES, &n, Some(id), "Rolle").await?;
        d.insert("name".into(), Value::Text(n));
    }
    if let Some(r) = rights {
        d.insert("rechte".into(), Value::Text(r));
    }
    if let Some(i) = info {
        d.insert("info".into(), i.into());
    }
    if !d.is_empty() {
        crate::db::crud::update(&mut tx, ROLES, id, &d).await?;
    }
    keep_an_admin(&mut tx).await?;
    tx.commit().await?;
    role(db, id).await
}

/// Deletes a role nobody has.
pub async fn delete_role(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    require_tables(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    // like the changes of users: nobody gets this role while it is deleted
    lock_users(&mut tx).await?;
    let n = tx.scalar(&format!("SELECT COUNT(*) AS n FROM {USERS} WHERE Rolle_ID = ?"), &[Value::Int(id)]).await?.as_i64().unwrap_or(0);
    if n > 0 {
        return Err(conflict(format!("Die Rolle hat noch {n} Benutzer – erst diesen eine andere Rolle geben")));
    }
    if crate::db::crud::delete(&mut tx, ROLES, id).await? == 0 {
        return Err(not_found(format!("Rolle #{id} nicht gefunden")));
    }
    tx.commit().await
}

/// The login is set up: a user exists (active or not; once set up, a server
/// never falls back to open, even with every user locked out). Without the
/// tables a server without token in the network stays open as before. Err: the
/// database did not answer (the caller treats that as "login on").
async fn has_users(db: &Db) -> Result<bool> {
    if !available(db).await {
        return Ok(false);
    }
    let n = db.scalar(&format!("SELECT COUNT(*) AS n FROM {USERS}"), &[]).await?;
    Ok(n.as_i64().ok_or_else(|| anyhow::anyhow!("COUNT ohne Zahl"))? > 0)
}

// ---------------------------------------------------------------- sessions

/// Who is logged in (attached to the request).
#[derive(Clone, Debug, Serialize)]
pub struct SessionUser {
    pub id: i64,
    pub name: String,
    pub rolle: Option<String>,
    pub rechte: Vec<Right>,
    /// Workstation label of a workstation session (`elager-cli login`, sent as
    /// `Authorization: Bearer`); None for a browser session (cookie).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
}

impl SessionUser {
    pub fn may(&self, r: Right) -> bool {
        self.rechte.contains(&r)
    }
}

struct Session {
    user: SessionUser,
    created: Instant,
    last: Instant,
    checked: Instant,
    generation: u64,
    /// a workstation session: fixed end instead of the idle limit
    cli: Option<CliTimes>,
}

/// Times of a workstation session in Unix seconds (wall clock: they are stored
/// and survive a restart, unlike an `Instant`).
#[derive(Clone, Copy)]
struct CliTimes {
    expires: i64,
    renew_until: i64,
    /// the session has its row in [`CLI_SESSIONS`] (false: the database is
    /// read-only or older than v20, the session lives in memory only)
    stored: bool,
}

fn now_s() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A workstation session as the client sees it (login, renew, `GET /api/cli/session`).
#[derive(Clone, Debug, Serialize)]
pub struct CliSessionInfo {
    pub user: SessionUser,
    /// end of the session (UTC, RFC 3339)
    pub expires_at: String,
    /// renewable up to then (UTC, RFC 3339)
    pub renew_until: String,
    /// seconds left
    pub expires_in: u64,
}

fn wall(at: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(at, 0).unwrap_or_default().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

impl CliTimes {
    fn info(&self, user: SessionUser) -> CliSessionInfo {
        CliSessionInfo { user, expires_at: wall(self.expires), renew_until: wall(self.renew_until), expires_in: (self.expires - now_s()).max(0) as u64 }
    }
    fn over(&self) -> bool {
        now_s() >= self.expires
    }
}

/// Cleans the workstation label sent by a client: printable, at most [`MAX_CLIENT`] characters.
pub fn clean_client(label: &str) -> String {
    let s: String = label.chars().filter(|c| !c.is_control()).take(MAX_CLIENT).collect();
    let s = s.trim();
    if s.is_empty() { "unbekannt".into() } else { s.to_string() }
}

#[derive(Default)]
struct Fails {
    map: HashMap<String, (u32, Instant)>,
}

impl Fails {
    fn count(&mut self, key: &str) -> u32 {
        match self.map.get(key) {
            Some((n, t)) if t.elapsed() < FAIL_WINDOW => *n,
            Some(_) => {
                self.map.remove(key);
                0
            }
            None => 0,
        }
    }
    fn add(&mut self, key: String) {
        if self.map.len() > 10_000 {
            self.map.retain(|_, (_, t)| t.elapsed() < FAIL_WINDOW);
        }
        let e = self.map.entry(key).or_insert((0, Instant::now()));
        if e.1.elapsed() >= FAIL_WINDOW {
            *e = (0, Instant::now());
        }
        e.0 += 1;
    }
    /// Takes back one counted attempt (it succeeded).
    fn undo(&mut self, key: &str) {
        if let Some(e) = self.map.get_mut(key) {
            e.0 = e.0.saturating_sub(1);
        }
    }
}

/// The password checks running and waiting (see [`VERIFY_PARALLEL`]).
struct Verifier {
    permits: std::sync::Arc<tokio::sync::Semaphore>,
    waiting: std::sync::atomic::AtomicUsize,
}

impl Default for Verifier {
    fn default() -> Self {
        Verifier { permits: std::sync::Arc::new(tokio::sync::Semaphore::new(VERIFY_PARALLEL)), waiting: Default::default() }
    }
}

/// Login state of a server: sessions, failed logins, settings of the transport.
#[derive(Default)]
pub struct Auth {
    sessions: Mutex<HashMap<[u8; 32], Session>>,
    fails: Mutex<Fails>,
    /// per account (all addresses), see `BRAKE_FREE`
    brake: Mutex<Brake>,
    verifier: Verifier,
    login: Mutex<Option<(Instant, bool)>>,
    /// bumped by every change of users or roles: sessions re-read their user
    generation: AtomicU64,
    /// a reverse proxy forwards the requests: X-Forwarded-For names the client
    pub behind_proxy: bool,
    /// this server speaks HTTPS itself
    pub tls: bool,
    /// good Basic logins (WebDAV), see [`BASIC_TTL`]
    basic: Mutex<BasicCache>,
    /// lifetime of new workstation sessions in seconds (0: [`CLI_LIFETIME`]);
    /// `[Server] CliSitzung`, applied again by a reload
    cli_lifetime: AtomicU64,
    /// bearer secrets looked up in [`CLI_SESSIONS`] in vain (a random secret is
    /// never created later): not asked again for [`CLI_MISS_TTL`]
    cli_misses: Mutex<HashMap<[u8; 32], Instant>>,
}

/// How long an unknown bearer secret is not looked up in the database again.
const CLI_MISS_TTL: Duration = Duration::from_secs(300);

fn hex(key: &[u8; 32]) -> String {
    key.iter().map(|x| format!("{x:02x}")).collect()
}

/// Workstation sessions can be stored: the table exists and the database is writable.
async fn cli_store_ok(db: &Db) -> bool {
    !db.readonly && db.schema().await.has_table(CLI_SESSIONS)
}

/// Deletes the stored workstation sessions of a user (new password, disabled), in `tx`.
async fn delete_cli_rows(db: &Db, tx: &mut crate::db::Tx, user_id: i64) -> Result<()> {
    if db.schema().await.has_table(CLI_SESSIONS) {
        tx.execute(&format!("DELETE FROM {CLI_SESSIONS} WHERE Benutzer_ID = ?"), &[Value::Int(user_id)]).await?;
    }
    Ok(())
}

/// Deletes expired workstation sessions from [`CLI_SESSIONS`] (server start,
/// every login); returns how many. Nothing to do without the table or read-only.
pub async fn cleanup_cli_sessions(db: &Db) -> Result<u64> {
    if !cli_store_ok(db).await {
        return Ok(0);
    }
    let mut tx = db.begin("elager").await?;
    let r = tx.execute(&format!("DELETE FROM {CLI_SESSIONS} WHERE Ablauf <= ?"), &[Value::Int(now_s())]).await?;
    tx.commit().await?;
    Ok(r.rows_affected)
}

/// Keys: SHA-256 over a per-process salt, the name and the password; never stored.
#[derive(Default)]
struct BasicCache {
    salt: Option<[u8; 32]>,
    map: HashMap<[u8; 32], (SessionUser, Instant, u64)>,
}

fn key_of(id: &str) -> [u8; 32] {
    Sha256::digest(id.as_bytes()).into()
}

/// The server answers only this computer: bound to a loopback address and not
/// behind a reverse proxy (which would forward other machines).
pub fn local_only(bind: std::net::SocketAddr, behind_proxy: bool) -> bool {
    bind.ip().is_loopback() && !behind_proxy
}

/// Others than this computer reach the server and nothing asks who calls: no
/// bearer token and no ElagER users (browser login off). Only what the server
/// itself knows counts; a proxy in front of a loopback bind is not guessed.
pub fn open_without_login(loopback_only: bool, token: bool, users: bool) -> bool {
    !loopback_only && !token && !users
}

impl Auth {
    pub fn new(behind_proxy: bool, tls: bool) -> Auth {
        Auth { behind_proxy, tls, ..Default::default() }
    }

    /// Users or roles changed: sessions re-read their user, the login switch is
    /// re-read (it only ever goes from off to on).
    pub fn changed(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let mut l = self.login.lock().unwrap();
        if !matches!(*l, Some((_, true))) {
            *l = None;
        }
    }

    /// Ends all sessions of a user (password changed, disabled).
    pub fn end_user(&self, user_id: i64) {
        self.sessions.lock().unwrap().retain(|_, s| s.user.id != user_id);
        self.changed();
    }

    /// Login is set up (a user exists); cached for a short while. Once true it
    /// stays true for this process; a database error counts as true and is not cached.
    pub async fn login_enabled(&self, db: &Db) -> bool {
        if let Some((t, v)) = *self.login.lock().unwrap() {
            if v || t.elapsed() < LOGIN_RECHECK {
                return v;
            }
        }
        match has_users(db).await {
            Ok(v) => {
                *self.login.lock().unwrap() = Some((Instant::now(), v));
                v
            }
            Err(e) => {
                tracing::warn!("Anmeldung: Benutzer nicht lesbar ({e:#}) – Zugang nur mit Anmeldung oder Token");
                true
            }
        }
    }

    /// New session: returns the id for the cookie (64 hex digits, 32 random bytes).
    pub fn create(&self, user: SessionUser) -> String {
        use rand_core::RngCore;
        let mut b = [0u8; 32];
        rand_core::OsRng.fill_bytes(&mut b);
        let id: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let now = Instant::now();
        let mut m = self.sessions.lock().unwrap();
        if m.len() > 10_000 {
            m.retain(|_, s| s.last.elapsed() < IDLE && s.created.elapsed() < MAX_AGE);
        }
        m.insert(key_of(&id), Session { user, created: now, last: now, checked: now, generation: self.generation.load(Ordering::SeqCst), cli: None });
        id
    }

    /// Lifetime of new workstation sessions.
    pub fn cli_lifetime(&self) -> Duration {
        match self.cli_lifetime.load(Ordering::SeqCst) {
            0 => CLI_LIFETIME,
            s => Duration::from_secs(s),
        }
    }

    /// Sets the lifetime of new workstation sessions (clamped to the allowed range).
    pub fn set_cli_lifetime(&self, d: Duration) {
        let d = d.clamp(CLI_LIFETIME_MIN, CLI_LIFETIME_MAX);
        self.cli_lifetime.store(d.as_secs(), Ordering::SeqCst);
    }

    /// New workstation session for `user` from `client` (label): valid for
    /// [`Auth::cli_lifetime`], renewable up to [`CLI_RENEW_MAX`] after now.
    /// Returns the secret (64 hex digits) the client sends as bearer token.
    /// In memory only: [`Auth::login_cli`] stores it in the database as well.
    pub fn create_cli(&self, mut user: SessionUser, client: &str) -> (String, CliSessionInfo) {
        use rand_core::RngCore;
        let mut b = [0u8; 32];
        rand_core::OsRng.fill_bytes(&mut b);
        let id: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let now = Instant::now();
        let renew_until = now_s() + CLI_RENEW_MAX.as_secs() as i64;
        let times = CliTimes { expires: (now_s() + self.cli_lifetime().as_secs() as i64).min(renew_until), renew_until, stored: false };
        user.client = Some(clean_client(client));
        let mut m = self.sessions.lock().unwrap();
        if m.len() > 10_000 {
            m.retain(|_, s| match s.cli {
                Some(t) => !t.over(),
                None => s.last.elapsed() < IDLE && s.created.elapsed() < MAX_AGE,
            });
        }
        m.insert(key_of(&id), Session { user: user.clone(), created: now, last: now, checked: now, generation: self.generation.load(Ordering::SeqCst), cli: Some(times) });
        (id, times.info(user))
    }

    /// Writes the workstation session of `id` into [`CLI_SESSIONS`] (and deletes
    /// expired ones); false when it stays in memory only (read-only database,
    /// extension older than v20, database error – then it ends with a restart, as before).
    async fn store_cli(&self, db: &Db, id: &str) -> bool {
        if !cli_store_ok(db).await {
            return false;
        }
        let key = key_of(id);
        let Some((user, t)) = self.sessions.lock().unwrap().get(&key).and_then(|s| s.cli.map(|t| (s.user.clone(), t))) else { return false };
        let res = async {
            let mut tx = db.begin(&user.name).await?;
            tx.execute(&format!("DELETE FROM {CLI_SESSIONS} WHERE Ablauf <= ?"), &[Value::Int(now_s())]).await?;
            tx.execute(
                &format!("INSERT INTO {CLI_SESSIONS} (Hash, Benutzer_ID, Arbeitsplatz, Erstellt, Ablauf, Erneuerbar_Bis) VALUES (?, ?, ?, ?, ?, ?)"),
                &[Value::Text(hex(&key)), Value::Int(user.id), Value::Text(user.client.clone().unwrap_or_default()), Value::Int(now_s()), Value::Int(t.expires), Value::Int(t.renew_until)],
            )
            .await?;
            tx.commit().await
        }
        .await;
        match res {
            Ok(()) => {
                let still = match self.sessions.lock().unwrap().get_mut(&key).and_then(|s| s.cli.as_mut()) {
                    Some(t) => {
                        t.stored = true;
                        true
                    }
                    None => false,
                };
                if !still {
                    // ended meanwhile (new password, user disabled, logout): the
                    // row written after that must not bring it back
                    self.forget_cli_row(db, key, false).await;
                    return false;
                }
                true
            }
            Err(e) => {
                tracing::warn!("Arbeitsplatz-Sitzung nicht gespeichert ({e:#}) – sie endet mit einem Neustart des Servers");
                false
            }
        }
    }

    /// A workstation session from [`CLI_SESSIONS`] that is not in memory (the
    /// server restarted, or another server opened it): loaded with the user's
    /// current role and rights. None: unknown, expired (its row is deleted), or
    /// the user is gone or disabled.
    async fn load_cli(&self, db: &Db, key: [u8; 32]) -> Option<()> {
        if !db.schema().await.has_table(CLI_SESSIONS) {
            return None;
        }
        {
            let mut miss = self.cli_misses.lock().unwrap();
            if miss.get(&key).is_some_and(|t| t.elapsed() < CLI_MISS_TTL) {
                return None;
            }
            if miss.len() > 10_000 {
                miss.clear();
            }
        }
        let missed = || {
            self.cli_misses.lock().unwrap().insert(key, Instant::now());
            None
        };
        let row = match db
            .query_one(&format!("SELECT Benutzer_ID, Arbeitsplatz, Ablauf, Erneuerbar_Bis FROM {CLI_SESSIONS} WHERE Hash = ?"), &[Value::Text(hex(&key))])
            .await
        {
            Ok(Some(r)) => r,
            Ok(None) => return missed(),
            Err(e) => {
                tracing::warn!("Arbeitsplatz-Sitzung nicht lesbar: {e:#}");
                return None;
            }
        };
        let times = CliTimes { expires: row.int("ablauf").unwrap_or(0), renew_until: row.int("erneuerbar_bis").unwrap_or(0), stored: true };
        // a final outcome is remembered like an unknown secret: a read-only
        // database cannot delete the row, it would be read on every request
        let gone = |what: &str| {
            tracing::debug!("Gespeicherte Arbeitsplatz-Sitzung verworfen: {what}");
            self.cli_misses.lock().unwrap().insert(key, Instant::now());
            None
        };
        if times.over() {
            self.forget_cli_row(db, key, true).await;
            return gone("abgelaufen");
        }
        let (u, rechte) = match user_access(db, row.int("benutzer_id").unwrap_or(0)).await {
            Ok(Some(x)) if x.0.aktiv => x,
            Ok(_) => {
                self.forget_cli_row(db, key, false).await;
                return gone("Benutzer fehlt oder ist gesperrt");
            }
            Err(e) => {
                tracing::warn!("Arbeitsplatz-Sitzung: Benutzer nicht lesbar: {e:#}");
                return None;
            }
        };
        let user = SessionUser { id: u.id, name: u.name, rolle: u.rolle, rechte, client: Some(row.text("arbeitsplatz").map(|c| clean_client(&c)).unwrap_or_else(|| clean_client(""))) };
        let now = Instant::now();
        let gen = self.generation.load(Ordering::SeqCst);
        self.sessions.lock().unwrap().entry(key).or_insert(Session { user, created: now, last: now, checked: now, generation: gen, cli: Some(times) });
        Some(())
    }

    /// Deletes the row of a workstation session (best effort; read-only:
    /// nothing). `only_expired`: only while its end has passed in the database
    /// (another server may have renewed it meanwhile).
    async fn forget_cli_row(&self, db: &Db, key: [u8; 32], only_expired: bool) -> bool {
        if !cli_store_ok(db).await {
            return false;
        }
        let res = async {
            let mut tx = db.begin("elager").await?;
            let r = if only_expired {
                tx.execute(&format!("DELETE FROM {CLI_SESSIONS} WHERE Hash = ? AND Ablauf <= ?"), &[Value::Text(hex(&key)), Value::Int(now_s())]).await?
            } else {
                tx.execute(&format!("DELETE FROM {CLI_SESSIONS} WHERE Hash = ?"), &[Value::Text(hex(&key))]).await?
            };
            tx.commit().await?;
            anyhow::Ok(r.rows_affected > 0)
        }
        .await;
        res.unwrap_or_else(|e| {
            tracing::warn!("Arbeitsplatz-Sitzung nicht gelöscht: {e:#}");
            false
        })
    }

    /// The workstation session of `id` (None: unknown, expired, or a browser session).
    pub async fn cli_info(&self, db: &Db, id: &str) -> Option<CliSessionInfo> {
        let user = self.lookup_kind(db, id, true).await?;
        let m = self.sessions.lock().unwrap();
        m.get(&key_of(id)).and_then(|s| s.cli).map(|t| t.info(user))
    }

    /// Extends a valid workstation session by the lifetime, at most up to its renewal limit.
    pub async fn renew_cli(&self, db: &Db, id: &str) -> Option<CliSessionInfo> {
        let user = self.lookup_kind(db, id, true).await?;
        let lifetime = self.cli_lifetime().as_secs() as i64;
        let key = key_of(id);
        let t = {
            let mut m = self.sessions.lock().unwrap();
            let s = m.get_mut(&key)?;
            let t = s.cli.as_mut()?;
            t.expires = (now_s() + lifetime).min(t.renew_until).max(t.expires);
            *t
        };
        if t.stored && cli_store_ok(db).await {
            let res = async {
                let mut tx = db.begin(&user.name).await?;
                let r = tx.execute(&format!("UPDATE {CLI_SESSIONS} SET Ablauf = ? WHERE Hash = ?"), &[Value::Int(t.expires), Value::Text(hex(&key))]).await?;
                tx.commit().await?;
                anyhow::Ok(r.rows_affected)
            }
            .await;
            match res {
                // no row changed: gone (revoked elsewhere – logout on another
                // server, new password)? MySQL may also count an unchanged row as 0
                Ok(0) => {
                    let gone = db.query_one(&format!("SELECT ID FROM {CLI_SESSIONS} WHERE Hash = ?"), &[Value::Text(hex(&key))]).await.is_ok_and(|r| r.is_none());
                    if gone {
                        self.sessions.lock().unwrap().remove(&key);
                        return None;
                    }
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("Verlängerung der Arbeitsplatz-Sitzung nicht gespeichert: {e:#}"),
            }
        }
        Some(t.info(user))
    }

    /// Ends a workstation session, in memory and in the database; false when
    /// it was not one (or not known).
    pub async fn remove_cli(&self, db: &Db, id: &str) -> bool {
        let key = key_of(id);
        let in_memory = {
            let mut m = self.sessions.lock().unwrap();
            match m.get(&key) {
                Some(s) if s.cli.is_some() => {
                    m.remove(&key);
                    true
                }
                Some(_) => return false,
                None => false,
            }
        };
        let in_db = id.len() == 64 && self.forget_cli_row(db, key, false).await;
        in_memory || in_db
    }

    /// Sessions open now: (browser, workstation). Workstation sessions are
    /// counted in the database when it has them (also those not used since a restart).
    pub async fn session_counts(&self, db: &Db) -> (usize, usize) {
        let (browser, cli) = {
            let m = self.sessions.lock().unwrap();
            let cli = m.values().filter(|s| s.cli.is_some_and(|t| !t.over())).count();
            let browser = m.values().filter(|s| s.cli.is_none() && s.last.elapsed() < IDLE && s.created.elapsed() < MAX_AGE).count();
            (browser, cli)
        };
        if db.schema().await.has_table(CLI_SESSIONS) {
            let memory_only = self.sessions.lock().unwrap().values().filter(|s| s.cli.is_some_and(|t| !t.over() && !t.stored)).count();
            if let Ok(n) = db.scalar(&format!("SELECT COUNT(*) AS n FROM {CLI_SESSIONS} WHERE Ablauf > ?"), &[Value::Int(now_s())]).await {
                if let Some(n) = n.as_i64() {
                    return (browser, n as usize + memory_only);
                }
            }
        }
        (browser, cli)
    }

    /// Ends a browser session (a workstation session is left alone: it ends with `remove_cli`).
    pub fn remove(&self, id: &str) {
        let mut m = self.sessions.lock().unwrap();
        let key = key_of(id);
        if m.get(&key).is_some_and(|s| s.cli.is_none()) {
            m.remove(&key);
        }
    }

    /// Is the browser session `id` still open (not logged out, idle or too old)?
    /// Unlike [`Auth::lookup`] this does not count as use (a passive tab
    /// checking it would keep the session alive forever).
    pub fn is_open(&self, id: &str) -> bool {
        if id.len() != 64 {
            return false;
        }
        let m = self.sessions.lock().unwrap();
        m.get(&key_of(id)).is_some_and(|s| s.cli.is_none() && s.last.elapsed() < IDLE && s.created.elapsed() < MAX_AGE)
    }

    /// The user of a valid browser session (cookie); refreshes user, role and
    /// rights from the database now and then (a disabled or deleted user ends the session).
    pub async fn lookup(&self, db: &Db, id: &str) -> Option<SessionUser> {
        self.lookup_kind(db, id, false).await
    }

    /// The user of a valid workstation session (bearer secret of `elager-cli login`).
    pub async fn lookup_cli(&self, db: &Db, id: &str) -> Option<SessionUser> {
        self.lookup_kind(db, id, true).await
    }

    /// A session of the given kind only: a cookie never opens a workstation
    /// session and a bearer secret never a browser session. A workstation
    /// session not in memory is looked up in [`CLI_SESSIONS`] (after a restart).
    async fn lookup_kind(&self, db: &Db, id: &str, cli: bool) -> Option<SessionUser> {
        if id.len() != 64 {
            return None;
        }
        let key = key_of(id);
        if cli && !self.sessions.lock().unwrap().contains_key(&key) {
            self.load_cli(db, key).await?;
        }
        let gen = self.generation.load(Ordering::SeqCst);
        // Err(stored): the session is over (removed from memory)
        let found = {
            let mut m = self.sessions.lock().unwrap();
            let s = m.get_mut(&key)?;
            if s.cli.is_some() != cli {
                return None;
            }
            let over = match s.cli {
                Some(t) => t.over(),
                None => s.last.elapsed() >= IDLE || s.created.elapsed() >= MAX_AGE,
            };
            if over {
                let stored = s.cli.is_some_and(|t| t.stored);
                m.remove(&key);
                Err(stored)
            } else {
                s.last = Instant::now();
                Ok((s.user.clone(), s.checked.elapsed() >= RECHECK || s.generation != gen, s.cli.is_some_and(|t| t.stored)))
            }
        };
        let (user, stale, stored) = match found {
            Ok(x) => x,
            Err(stored) => {
                // only if it is over in the database too: another server may
                // have renewed it (then the next request loads the later end)
                if stored {
                    self.forget_cli_row(db, key, true).await;
                }
                return None;
            }
        };
        if !stale {
            return Some(user);
        }
        // a stored workstation session whose row is gone was revoked elsewhere
        // (`elager user passwd`, another server, a logout there)
        if stored {
            match db.query_one(&format!("SELECT Ablauf FROM {CLI_SESSIONS} WHERE Hash = ?"), &[Value::Text(hex(&key))]).await {
                Ok(None) => {
                    self.sessions.lock().unwrap().remove(&key);
                    return None;
                }
                Ok(Some(r)) => {
                    // renewed by another server: take over its end
                    if let Some(a) = r.int("ablauf") {
                        if let Some(t) = self.sessions.lock().unwrap().get_mut(&key).and_then(|s| s.cli.as_mut()) {
                            t.expires = t.expires.max(a);
                        }
                    }
                }
                Err(_) => {}
            }
        }
        match user_access(db, user.id).await {
            Ok(Some((u, rechte))) if u.aktiv => {
                let fresh = SessionUser { id: u.id, name: u.name, rolle: u.rolle, rechte, client: user.client.clone() };
                if let Some(s) = self.sessions.lock().unwrap().get_mut(&key) {
                    s.user = fresh.clone();
                    s.checked = Instant::now();
                    s.generation = gen;
                }
                Some(fresh)
            }
            Ok(_) => {
                self.sessions.lock().unwrap().remove(&key);
                if stored {
                    self.forget_cli_row(db, key, false).await;
                }
                None
            }
            // database briefly unreachable: keep the known state
            Err(_) => Some(user),
        }
    }

    fn keys(name: &str, ip: &str) -> (String, String) {
        (format!("n:{}|{ip}", name.trim().to_lowercase()), format!("ip:{ip}"))
    }

    /// Checks the limits per address and counts the attempt before the password
    /// check, in one step (concurrent attempts cannot slip past a limit). Also an
    /// attempt the account brake refuses counts here: polling the brake is bounded.
    fn admit(&self, name: &str, ip: &str) -> std::result::Result<(), LoginError> {
        let (n, i) = Self::keys(name, ip);
        let mut f = self.fails.lock().unwrap();
        if f.count(&n) >= FAIL_PER_NAME || f.count(&i) >= FAIL_PER_IP {
            return Err(LoginError::TooMany);
        }
        f.add(n);
        f.add(i);
        Ok(())
    }

    /// Too many wrong KiCad keys from `ip` (`kicadhttp`): counted like failed
    /// logins per address, in the same window, under a key of their own.
    pub fn key_blocked(&self, ip: &str) -> bool {
        self.fails.lock().unwrap().count(&format!("kicad:{ip}")) >= FAIL_PER_IP
    }

    /// Counts a wrong KiCad key from `ip`.
    pub fn key_failed(&self, ip: &str) {
        self.fails.lock().unwrap().add(format!("kicad:{ip}"));
    }

    /// A good password: the attempt does not count, the name's failures from this address are forgotten.
    fn succeeded(&self, name: &str, ip: &str) {
        let (n, i) = Self::keys(name, ip);
        let mut f = self.fails.lock().unwrap();
        f.map.remove(&n);
        f.undo(&i);
    }

    /// Runs one argon2 check with a permit: at most [`VERIFY_PARALLEL`] at once,
    /// [`VERIFY_QUEUE`] waiting; None when too many (429).
    async fn verify_limited(&self, pw: String, hash: Option<String>) -> Option<bool> {
        /// Counts one waiting check and takes it back however the wait ends
        /// (also when the request is dropped: the client closed the connection).
        struct Waiting<'a>(&'a std::sync::atomic::AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let v = &self.verifier;
        let waiting = Waiting(&v.waiting);
        if v.waiting.fetch_add(1, Ordering::SeqCst) >= VERIFY_QUEUE {
            return None;
        }
        let permit = tokio::time::timeout(VERIFY_WAIT, v.permits.clone().acquire_owned()).await.ok()?.ok()?;
        drop(waiting);
        // the permit goes with the blocking check: a dropped request frees it only when argon2 is done
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match hash {
                Some(h) => verify_password(&pw, &h),
                None => {
                    let _ = verify_password(&pw, dummy_hash());
                    false
                }
            }
        })
        .await
        .ok()
    }

    /// Checks name and password under the rate limit (no session yet).
    /// `brake`: the account brake applies (not for the own password of a logged-in user).
    async fn verify(&self, db: &Db, name: &str, password: &str, ip: &str, brake: bool) -> std::result::Result<(UserInfo, Vec<Right>), LoginError> {
        if !available(db).await {
            return Err(LoginError::NotSetUp);
        }
        // no user has a longer name: never a long map key, never a database lookup
        let name: String = name.trim().chars().take(MAX_NAME + 1).collect();
        self.admit(&name, ip)?;
        if name.chars().count() > MAX_NAME || password.is_empty() || password.len() > 4 * MAX_PASSWORD {
            return Err(LoginError::Failed);
        }
        let found = find_login(db, &name).await.map_err(|e| LoginError::Db(format!("{e:#}")))?;
        let (hash, user) = match found {
            Some((u, rechte, h)) => (Some(h), Some((u, rechte))),
            None => (None, None),
        };
        let key = brake_key(user.as_ref().map(|(u, _)| u), &name);
        if brake {
            let wait = self.brake.lock().unwrap().wait(&key, ip);
            if !wait.is_zero() {
                return Err(LoginError::Wait(wait.as_millis().div_ceil(1000).max(1) as u64));
            }
        }
        // a full queue (429) is no failed password: it does not feed the brake
        let ok = self.verify_limited(password.to_string(), hash).await.ok_or(LoginError::TooMany)?;
        match user {
            Some((u, rechte)) if ok && u.aktiv => {
                self.succeeded(&name, ip);
                if brake {
                    self.brake.lock().unwrap().succeeded(&key, ip);
                }
                Ok((u, rechte))
            }
            _ => {
                if brake {
                    self.brake.lock().unwrap().failed(&key);
                }
                Err(LoginError::Failed)
            }
        }
    }

    /// The password of a logged-in user (before changing it), under the rate limit.
    pub async fn check_own_password(&self, db: &Db, user: &SessionUser, password: &str) -> bool {
        self.verify(db, &user.name, password, &format!("user:{}", user.id), false).await.is_ok_and(|(u, _)| u.id == user.id)
    }

    /// Name and password sent with a request (HTTP Basic, WebDAV clients): the same
    /// checks and limits as the login, without a session. A good login is
    /// remembered for [`BASIC_TTL`] or until users or roles change.
    pub async fn login_basic(&self, db: &Db, name: &str, password: &str, ip: &str) -> std::result::Result<SessionUser, LoginError> {
        let gen = self.generation.load(Ordering::SeqCst);
        let key: [u8; 32] = {
            let mut c = self.basic.lock().unwrap();
            let salt = *c.salt.get_or_insert_with(|| {
                use rand_core::RngCore;
                let mut b = [0u8; 32];
                rand_core::OsRng.fill_bytes(&mut b);
                b
            });
            let mut h = Sha256::new();
            h.update(salt);
            h.update(name.trim().to_lowercase().as_bytes());
            h.update([0u8]);
            h.update(password.as_bytes());
            let key = h.finalize().into();
            if let Some((u, t, g)) = c.map.get(&key) {
                if t.elapsed() < BASIC_TTL && *g == gen {
                    return Ok(u.clone());
                }
            }
            key
        };
        let (u, rechte) = self.verify(db, name, password, ip, true).await?;
        let su = SessionUser { id: u.id, name: u.name, rolle: u.rolle, rechte, client: None };
        let mut c = self.basic.lock().unwrap();
        if c.map.len() > 1000 {
            c.map.retain(|_, (_, t, g)| t.elapsed() < BASIC_TTL && *g == gen);
        }
        c.map.insert(key, (su.clone(), Instant::now(), gen));
        Ok(su)
    }

    /// Checks name and password (same limits as the browser login) and opens a
    /// workstation session for `client`.
    pub async fn login_cli(&self, db: &Db, name: &str, password: &str, ip: &str, client: &str) -> std::result::Result<(String, CliSessionInfo), LoginError> {
        let (u, rechte) = self.verify(db, name, password, ip, true).await?;
        let _ = touch_login(db, &u.name, u.id).await;
        let su = SessionUser { id: u.id, name: u.name, rolle: u.rolle, rechte, client: None };
        let (id, info) = self.create_cli(su, client);
        self.store_cli(db, &id).await;
        Ok((id, info))
    }

    /// Checks name and password and opens a session (id for the cookie).
    pub async fn login(&self, db: &Db, name: &str, password: &str, ip: &str) -> std::result::Result<(String, SessionUser), LoginError> {
        let (u, rechte) = self.verify(db, name, password, ip, true).await?;
        let _ = touch_login(db, &u.name, u.id).await;
        let su = SessionUser { id: u.id, name: u.name, rolle: u.rolle, rechte, client: None };
        Ok((self.create(su.clone()), su))
    }
}

#[derive(Debug)]
pub enum LoginError {
    NotSetUp,
    TooMany,
    /// the account brake: seconds until the next attempt of this name
    Wait(u64),
    Failed,
    Db(String),
}

/// Session id from the Cookie header.
pub fn cookie_value(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.trim().to_string())
}

/// Set-Cookie for a new session (`id`) or to remove it (None).
pub fn set_cookie(auth: &Auth, headers: &axum::http::HeaderMap, id: Option<&str>) -> String {
    let forwarded = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).map(|v| v.trim().to_ascii_lowercase());
    // behind the proxy HTTPS unless it says otherwise
    let secure = auth.tls || forwarded.as_deref() == Some("https") || (auth.behind_proxy && forwarded.as_deref() != Some("http"));
    let (val, age) = match id {
        Some(id) => (id, MAX_AGE.as_secs()),
        None => ("", 0),
    };
    format!("{COOKIE}={val}; Path=/; HttpOnly; SameSite=Strict; Max-Age={age}{}", if secure { "; Secure" } else { "" })
}

/// The client's address, kept by the server for every connection (plain TCP
/// and TLS alike) as `ConnectInfo<Peer>`.
#[derive(Clone, Copy, Debug)]
pub struct Peer(pub std::net::SocketAddr);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, tokio::net::TcpListener>> for Peer {
    fn connect_info(stream: axum::serve::IncomingStream<'_, tokio::net::TcpListener>) -> Self {
        Peer(*stream.remote_addr())
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, crate::tls::TlsListener>> for Peer {
    fn connect_info(stream: axum::serve::IncomingStream<'_, crate::tls::TlsListener>) -> Self {
        Peer(*stream.remote_addr())
    }
}

/// Client address for the rate limit: X-Forwarded-For only behind a proxy and
/// only from a loopback peer (the proxy on this machine; its last entry is the
/// one nginx added), else the peer.
pub fn client_ip(auth: &Auth, headers: &axum::http::HeaderMap, peer: Option<std::net::SocketAddr>) -> String {
    if auth.behind_proxy && peer.is_some_and(|p| p.ip().is_loopback()) {
        if let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return ip.to_string();
        }
    }
    peer.map(|p| p.ip().to_string()).unwrap_or_else(|| "?".into())
}

// ---------------------------------------------------------------- CLI over IPC

/// A user command of the CLI (`elager user …`), run by the running instance
/// (over IPC) or by the CLI itself when none runs. Passwords arrive hashed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum UserOp {
    /// role None: admin for the first user, lesen otherwise
    Add { name: String, role: Option<String>, hash: String },
    Passwd { name: String, hash: String },
    List,
    Disable { name: String },
    Enable { name: String },
}

/// Runs a [`UserOp`]; the answer is the text the CLI prints.
pub async fn run_op(db: &Db, auth: Option<&Auth>, op: UserOp) -> Result<String> {
    require_tables(db).await?;
    if db.readonly && !matches!(op, UserOp::List) {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – Benutzer nicht änderbar"));
    }
    let actor = Actor::new(format!("{} (CLI)", crate::domain::os_user()));
    let out = match op {
        UserOp::List => {
            let users = list_users(db).await?;
            if users.is_empty() {
                return Ok("Keine Benutzer angelegt.".into());
            }
            let mut s = format!("{:<6} {:<25} {:<15} {:<6} {}\n", "ID", "Name", "Rolle", "Aktiv", "Letzte Anmeldung");
            for u in users {
                s.push_str(&format!(
                    "{:<6} {:<25} {:<15} {:<6} {}\n",
                    u.id,
                    u.name,
                    u.rolle.unwrap_or_else(|| "-".into()),
                    if u.aktiv { "ja" } else { "nein" },
                    u.letzte_anmeldung.unwrap_or_else(|| "-".into())
                ));
            }
            return Ok(s.trim_end().to_string());
        }
        UserOp::Add { name, role, hash } => {
            check_hash(&hash)?;
            let role = match role {
                Some(r) => r,
                None if list_users(db).await?.is_empty() => "admin".into(),
                None => "lesen".into(),
            };
            let u = create_user(db, &actor, &NewUser { name, rolle: Some(J::String(role)), aktiv: Some(true), ..Default::default() }, hash).await?;
            format!("Benutzer {} (#{}) mit Rolle {} angelegt.", u.name, u.id, u.rolle.unwrap_or_default())
        }
        UserOp::Passwd { name, hash } => {
            check_hash(&hash)?;
            let id = find_user_id(db, &name).await?;
            set_password(db, &actor, id, hash).await?;
            if let Some(a) = auth {
                a.end_user(id);
            }
            format!("Kennwort von {} geändert; offene Anmeldungen sind beendet.", name.trim())
        }
        UserOp::Disable { name } => {
            let id = find_user_id(db, &name).await?;
            update_user(db, &actor, id, &UserPatch { aktiv: Some(false), ..Default::default() }).await?;
            if let Some(a) = auth {
                a.end_user(id);
            }
            format!("Benutzer {} gesperrt; offene Anmeldungen sind beendet.", name.trim())
        }
        UserOp::Enable { name } => {
            let id = find_user_id(db, &name).await?;
            update_user(db, &actor, id, &UserPatch { aktiv: Some(true), ..Default::default() }).await?;
            format!("Benutzer {} wieder freigegeben.", name.trim())
        }
    };
    if let Some(a) = auth {
        a.changed();
    }
    Ok(out)
}

/// A hash sent over IPC must be an argon2 PHC string (the CLI hashed it).
fn check_hash(h: &str) -> Result<()> {
    use argon2::password_hash::PasswordHash;
    match PasswordHash::new(h) {
        Ok(p) if p.algorithm.as_str() == "argon2id" => Ok(()),
        _ => Err(invalid("Ungültiger Kennwort-Hash")),
    }
}

/// `/api/me` and the login answer.
pub fn me_json(via: &str, user: Option<&SessionUser>, login: bool) -> J {
    json!({
        "authenticated": via != "none",
        "via": via,
        "user": user,
        "rechte": match user {
            Some(u) => J::from(u.rechte.iter().map(|r| r.as_str()).collect::<Vec<_>>()),
            None if via == "none" => json!([]),
            // local, token, open: no role limits
            None => J::from(Right::ALL.iter().map(|r| r.as_str()).collect::<Vec<_>>()),
        },
        "login": login,
    })
}

#[cfg(test)]
mod open_network_tests {
    use super::{local_only, open_without_login};

    #[test]
    fn open_without_login_table() {
        // (bind, behind proxy, token, users, expected)
        let cases = [
            ("127.0.0.1:8484", false, false, false, false),
            ("[::1]:8484", false, false, false, false),
            ("127.0.0.1:8484", true, false, false, true),
            ("127.0.0.1:8484", true, false, true, false),
            ("0.0.0.0:8484", false, false, false, true),
            ("[::]:8484", false, false, false, true),
            ("192.168.1.10:8484", false, false, false, true),
            ("0.0.0.0:8484", false, true, false, false),
            ("0.0.0.0:8484", false, false, true, false),
            ("0.0.0.0:8484", false, true, true, false),
            ("[fd00::5]:8484", false, false, false, true),
        ];
        for (bind, proxy, token, users, want) in cases {
            let loopback = local_only(bind.parse().unwrap(), proxy);
            assert_eq!(open_without_login(loopback, token, users), want, "{bind} proxy={proxy} token={token} users={users}");
        }
    }
}

#[cfg(test)]
mod tests {

    #[tokio::test]
    async fn dropped_logins_do_not_block_the_queue() {
        let auth = Auth::new(false, false);
        let hash = hash_blocking("richtig-1234".into()).await.unwrap();
        // hold every permit, queue many checks, then drop them (clients closed the connection)
        let held: Vec<_> = (0..VERIFY_PARALLEL).map(|_| auth.verifier.permits.clone().try_acquire_owned().unwrap()).collect();
        let mut waiting = Vec::new();
        for _ in 0..VERIFY_QUEUE {
            let a = &auth;
            let h = hash.clone();
            waiting.push(Box::pin(async move { a.verify_limited("x".into(), Some(h)).await }));
        }
        for w in waiting.iter_mut() {
            assert!(tokio::time::timeout(Duration::from_millis(5), w.as_mut()).await.is_err(), "still waiting");
        }
        drop(waiting);
        drop(held);
        assert_eq!(auth.verifier.waiting.load(Ordering::SeqCst), 0, "dropped waits are taken back");
        assert_eq!(auth.verify_limited("richtig-1234".into(), Some(hash)).await, Some(true), "a login works again");
    }
    use super::*;

    #[test]
    fn hashing_round_trip() {
        let h = hash_password("geheim123").unwrap();
        assert!(h.starts_with("$argon2id$"), "{h}");
        assert!(verify_password("geheim123", &h));
        assert!(!verify_password("geheim124", &h));
        assert!(!verify_password("geheim123", "kaputt"));
        // a new salt every time
        assert_ne!(h, hash_password("geheim123").unwrap());
        assert!(hash_password("kurz").is_err());
        assert!(check_hash(&h).is_ok());
        assert!(check_hash("$2y$10$abc").is_err());
    }

    #[test]
    fn rights_parse_and_print() {
        assert_eq!(parse_rights("teile, bestand,lesen,unsinn,teile"), vec![Right::Bestand, Right::Teile]);
        assert_eq!(rights_text(&[Right::Benutzer, Right::Bestand]), "bestand,benutzer");
        assert!(rights_input(&["drucken".into(), "lesen".into()]).is_ok());
        assert!(rights_input(&["fliegen".into()]).is_err());
    }

    #[test]
    fn cookie_parsing() {
        let mut h = axum::http::HeaderMap::new();
        h.insert(axum::http::header::COOKIE, "a=1; elager_session=abc ; b=2".parse().unwrap());
        assert_eq!(cookie_value(&h).as_deref(), Some("abc"));
        let a = Auth::new(true, false);
        assert!(set_cookie(&a, &h, Some("x")).contains("; Secure"));
        assert!(set_cookie(&a, &h, Some("x")).contains("HttpOnly; SameSite=Strict"));
        h.insert("x-forwarded-proto", "http".parse().unwrap());
        assert!(!set_cookie(&a, &h, Some("x")).contains("Secure"));
        assert!(!set_cookie(&Auth::new(false, false), &axum::http::HeaderMap::new(), Some("x")).contains("Secure"));
    }

    #[test]
    fn forwarded_for_only_behind_proxy() {
        let mut h = axum::http::HeaderMap::new();
        h.insert("x-forwarded-for", "6.6.6.6, 10.0.0.5".parse().unwrap());
        let peer = Some("127.0.0.1:5000".parse().unwrap());
        assert_eq!(client_ip(&Auth::new(true, false), &h, peer), "10.0.0.5");
        assert_eq!(client_ip(&Auth::new(false, false), &h, peer), "127.0.0.1");
        // only the proxy on this machine is believed
        let far = Some("192.0.2.9:5000".parse().unwrap());
        assert_eq!(client_ip(&Auth::new(true, false), &h, far), "192.0.2.9");
    }

    async fn setup() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        (dir, db)
    }

    #[tokio::test]
    async fn default_roles_and_users() {
        let (_d, db) = setup().await;
        let roles = list_roles(&db).await.unwrap();
        let names: Vec<_> = roles.iter().map(|r| r.name.as_str()).collect();
        for n in ["admin", "lager", "entwickler", "buchhaltung", "lesen"] {
            assert!(names.contains(&n), "{names:?}");
        }
        assert_eq!(roles.iter().find(|r| r.name == "admin").unwrap().rechte.len(), Right::ALL.len());
        let a = Actor::new("t");
        let h = hash_password("geheim123").unwrap();
        let u = create_user(&db, &a, &NewUser { name: "Anna".into(), rolle: Some(json!("admin")), ..Default::default() }, h.clone()).await.unwrap();
        assert!(u.aktiv && u.rolle.as_deref() == Some("admin"));
        // unique without regard to case
        let e = create_user(&db, &a, &NewUser { name: "anna".into(), rolle: Some(json!("lager")), ..Default::default() }, h.clone()).await.unwrap_err();
        assert!(format!("{e}").contains("existiert bereits"), "{e}");
        let e = create_user(&db, &a, &NewUser { name: "Bob".into(), rolle: Some(json!("chef")), ..Default::default() }, h.clone()).await.unwrap_err();
        assert!(format!("{e}").contains("Rolle chef"), "{e}");
        // the last admin can neither be disabled nor demoted, nor can admin lose the right
        let e = update_user(&db, &a, u.id, &UserPatch { aktiv: Some(false), ..Default::default() }).await.unwrap_err();
        assert!(format!("{e}").contains("immer einen aktiven Benutzer"), "{e}");
        let e = update_user(&db, &a, u.id, &UserPatch { rolle: Some(json!("lesen")), ..Default::default() }).await.unwrap_err();
        assert!(format!("{e}").contains("immer einen aktiven Benutzer"), "{e}");
        let admin = roles.iter().find(|r| r.name == "admin").unwrap().id;
        let e = update_role(&db, &a, admin, &RoleInput { rechte: Some(vec!["teile".into()]), ..Default::default() }).await.unwrap_err();
        assert!(format!("{e}").contains("immer einen aktiven Benutzer"), "{e}");
        let e = delete_role(&db, &a, admin).await.unwrap_err();
        assert!(format!("{e}").contains("noch 1 Benutzer"), "{e}");
        // a raw insert with another case is refused by the database itself
        assert!(db.execute_raw("INSERT INTO elager_benutzer (Name, Passwort_Hash, Aktiv) VALUES ('ANNA', 'x', 1)").await.is_err());
        let e = set_password(&db, &a, 9999, h.clone()).await.unwrap_err();
        assert!(e.downcast_ref::<crate::domain::DomainError>().is_some_and(|d| matches!(d, crate::domain::DomainError::NotFound(_))), "{e}");
        // a second admin: now the first may go
        create_user(&db, &a, &NewUser { name: "Carla".into(), rolle_id: Some(admin), ..Default::default() }, h.clone()).await.unwrap();
        let u2 = update_user(&db, &a, u.id, &UserPatch { rolle: Some(json!("lager")), info: Some(Some("Werkstatt".into())), ..Default::default() }).await.unwrap();
        assert_eq!((u2.rolle.as_deref(), u2.info.as_deref()), (Some("lager"), Some("Werkstatt")));
        // roles: create, refuse unknown rights, delete unused
        let r = create_role(&db, &a, &RoleInput { name: Some("Einkauf".into()), rechte: Some(vec!["bestellungen".into(), "lesen".into()]), info: None }).await.unwrap();
        assert_eq!(r.rechte, vec![Right::Bestellungen]);
        assert!(create_role(&db, &a, &RoleInput { name: Some("einkauf".into()), ..Default::default() }).await.is_err());
        delete_role(&db, &a, r.id).await.unwrap();
        // the hash is in no output
        let all = serde_json::to_string(&(list_users(&db).await.unwrap(), list_roles(&db).await.unwrap())).unwrap();
        assert!(!all.contains("argon2") && !all.contains(&h), "{all}");
    }

    #[tokio::test]
    async fn login_ok_wrong_disabled_and_rate_limit() {
        let (_d, db) = setup().await;
        let a = Actor::new("t");
        let auth = Auth::new(false, false);
        assert!(!auth.login_enabled(&db).await);
        let h = hash_password("geheim123").unwrap();
        create_user(&db, &a, &NewUser { name: "Anna".into(), rolle: Some(json!("admin")), ..Default::default() }, h.clone()).await.unwrap();
        let lese = create_user(&db, &a, &NewUser { name: "Lea".into(), rolle: Some(json!("lesen")), ..Default::default() }, h.clone()).await.unwrap();
        auth.changed();
        assert!(auth.login_enabled(&db).await);

        let (sid, u) = auth.login(&db, "anna", "geheim123", "1.2.3.4").await.unwrap();
        assert_eq!(u.name, "Anna");
        assert!(u.may(Right::Benutzer));
        assert_eq!(auth.lookup(&db, &sid).await.unwrap().id, u.id);
        assert!(get_user(&db, u.id).await.unwrap().letzte_anmeldung.is_some());
        assert!(auth.lookup(&db, &"0".repeat(64)).await.is_none());
        auth.remove(&sid);
        assert!(auth.lookup(&db, &sid).await.is_none());

        assert!(matches!(auth.login(&db, "Anna", "falsch!!", "1.2.3.4").await, Err(LoginError::Failed)));
        assert!(matches!(auth.login(&db, "Niemand", "geheim123", "1.2.3.4").await, Err(LoginError::Failed)));
        // disabled: the same answer, and the open session ends
        let (sid, _) = auth.login(&db, "Lea", "geheim123", "1.2.3.4").await.unwrap();
        update_user(&db, &a, lese.id, &UserPatch { aktiv: Some(false), ..Default::default() }).await.unwrap();
        auth.changed();
        assert!(auth.lookup(&db, &sid).await.is_none());
        assert!(matches!(auth.login(&db, "Lea", "geheim123", "1.2.3.4").await, Err(LoginError::Failed)));

        // five failures for one name lock it from that address, also with the right
        // password; from another address the right password still works
        // (the account brake is left out here: see `the_account_brake_grows_and_ends`)
        for _ in 0..5 {
            auth.brake.lock().unwrap().fails.clear();
            let _ = auth.login(&db, "Anna", "falsch!!", "5.5.5.5").await;
        }
        auth.brake.lock().unwrap().fails.clear();
        assert!(matches!(auth.login(&db, "Anna", "geheim123", "5.5.5.5").await, Err(LoginError::TooMany)));
        auth.brake.lock().unwrap().fails.clear();
        assert!(auth.login(&db, "Anna", "geheim123", "5.5.5.6").await.is_ok());
        // an absurdly long name: refused without a lookup, counted for the address
        assert!(matches!(auth.login(&db, &"x".repeat(10_000), "geheim123", "7.7.7.7").await, Err(LoginError::Failed)));
        assert!(auth.fails.lock().unwrap().map.keys().all(|k| k.len() < 200));
        // per address: other names from the same address get locked too
        for i in 0..20 {
            let _ = auth.login(&db, &format!("x{i}"), "falsch!!", "9.9.9.9").await;
        }
        auth.brake.lock().unwrap().fails.clear();
        assert!(matches!(auth.login(&db, "Carl", "irgendwas", "9.9.9.9").await, Err(LoginError::TooMany)));
    }

    #[test]
    fn brake_delay_grows_as_a_power() {
        let d: Vec<u64> = (0..8).map(|n| brake_delay(n).as_secs()).collect();
        assert_eq!(d, vec![0, 0, 0, 1, 2, 4, 8, 16]);
        assert_eq!(brake_delay(30), BRAKE_MAX);
        assert_eq!(brake_delay(u32::MAX), BRAKE_MAX, "no overflow");
    }

    /// Guessing one account from many addresses: after the free failures each next
    /// try waits a·xⁿ; an address the owner logged in from is not braked; a good
    /// login ends the brake.
    #[tokio::test]
    async fn the_account_brake_grows_and_spares_the_owner() {
        let (_d, db) = setup().await;
        let auth = Auth::new(false, false);
        let a = Actor::new("t");
        let anna = create_user(&db, &a, &NewUser { name: "Anna".into(), rolle: Some(json!("admin")), ..Default::default() }, hash_password("geheim123").unwrap()).await.unwrap();
        auth.changed();
        let key = format!("id:{}", anna.id);
        // the owner logged in from home before
        assert!(auth.login(&db, "Anna", "geheim123", "10.0.0.1").await.is_ok());
        // the last failure happened `s` seconds ago (no timing in the test)
        let at = |auth: &Auth, s: u64| auth.brake.lock().unwrap().fails.get_mut(&key).unwrap().1 = Instant::now().checked_sub(Duration::from_secs(s)).unwrap();
        for i in 0..BRAKE_FREE {
            assert!(matches!(auth.login(&db, "Anna", "falsch!!", &format!("10.1.0.{i}")).await, Err(LoginError::Failed)));
        }
        at(&auth, 0);
        // another address, the same account (any case): wait, also with the right password
        assert!(matches!(auth.login(&db, "ANNA", "falsch!!", "10.2.0.1").await, Err(LoginError::Wait(1))));
        at(&auth, 0);
        assert!(matches!(auth.login(&db, "Anna", "geheim123", "10.2.0.2").await, Err(LoginError::Wait(_))));
        assert_eq!(auth.brake.lock().unwrap().fails[&key].0, BRAKE_FREE, "a refused try feeds no failure");
        // other names are not slowed
        assert!(matches!(auth.login(&db, "Bert", "falsch!!", "10.2.0.3").await, Err(LoginError::Failed)));
        // after the wait one more try, then 2 s
        at(&auth, 1);
        assert!(matches!(auth.login(&db, "Anna", "falsch!!", "10.3.0.1").await, Err(LoginError::Failed)));
        at(&auth, 0);
        assert!(matches!(auth.login(&db, "Anna", "falsch!!", "10.3.0.2").await, Err(LoginError::Wait(2))));
        // the owner at home is not braked, and the good login ends the brake
        assert!(auth.login(&db, "Anna", "geheim123", "10.0.0.1").await.is_ok());
        assert!(auth.brake.lock().unwrap().fails.get(&key).is_none());
        // the own password (logged in) is never braked
        for i in 0..BRAKE_FREE + 2 {
            let _ = auth.login(&db, "Anna", "falsch!!", &format!("10.4.0.{i}")).await;
        }
        let su = SessionUser { id: anna.id, name: "Anna".into(), rolle: None, rechte: vec![], client: None };
        assert!(auth.check_own_password(&db, &su, "geheim123").await);
    }

    #[tokio::test]
    async fn cli_ops() {
        let (_d, db) = setup().await;
        let h = hash_password("geheim123").unwrap();
        // the first user must be able to manage users
        assert!(run_op(&db, None, UserOp::Add { name: "erster".into(), role: Some("lesen".into()), hash: h.clone() }).await.is_err());
        // without --role the first user becomes admin, later ones lesen
        let out = run_op(&db, None, UserOp::Add { name: "root".into(), role: None, hash: h.clone() }).await.unwrap();
        assert!(out.contains("angelegt") && out.contains("admin"), "{out}");
        let out = run_op(&db, None, UserOp::Add { name: "gast".into(), role: None, hash: h.clone() }).await.unwrap();
        assert!(out.contains("lesen"), "{out}");
        assert!(run_op(&db, None, UserOp::Add { name: "x".into(), role: Some("admin".into()), hash: "klartext".into() }).await.is_err());
        let out = run_op(&db, None, UserOp::List).await.unwrap();
        assert!(out.contains("root") && out.contains("admin") && !out.contains("argon2"), "{out}");
        run_op(&db, None, UserOp::Passwd { name: "ROOT".into(), hash: hash_password("anderes99").unwrap() }).await.unwrap();
        let auth = Auth::new(false, false);
        assert!(auth.login(&db, "root", "anderes99", "1").await.is_ok());
        // the only admin cannot be disabled
        assert!(run_op(&db, None, UserOp::Disable { name: "root".into() }).await.is_err());
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    /// A database error never opens the server; once set up, the login stays on.
    #[tokio::test]
    async fn login_switch_fails_closed_and_sticks() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let auth = Auth::new(false, false);
        assert!(!auth.login_enabled(&db).await);
        let h = hash_password("geheim123").unwrap();
        let u = create_user(&db, &Actor::new("t"), &NewUser { name: "Anna".into(), rolle: Some(json!("admin")), ..Default::default() }, h).await.unwrap();
        auth.changed();
        assert!(auth.login_enabled(&db).await);
        // even a locked-out last user (forced past the checks) keeps the login on
        db.execute_raw(&format!("UPDATE elager_benutzer SET Aktiv = 0 WHERE ID = {}", u.id)).await.unwrap();
        auth.changed();
        assert!(auth.login_enabled(&db).await);
        // the database fails: on, and not cached as off
        let fresh = Auth::new(false, false);
        db.execute_raw("ALTER TABLE elager_benutzer RENAME TO elager_benutzer_weg").await.unwrap();
        assert!(fresh.login_enabled(&db).await);
    }

    /// Many logins at once: at most a few argon2 checks run, the rest wait or get 429.
    #[tokio::test]
    async fn parallel_logins_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let h = hash_password("geheim123").unwrap();
        create_user(&db, &Actor::new("t"), &NewUser { name: "Anna".into(), rolle: Some(json!("admin")), ..Default::default() }, h).await.unwrap();
        let auth = std::sync::Arc::new(Auth::new(false, false));
        let mut tasks = Vec::new();
        for i in 0..80 {
            let (auth, db) = (auth.clone(), db.clone());
            tasks.push(tokio::spawn(async move { auth.login(&db, &format!("u{i}"), "falsch!!", &format!("10.0.0.{i}")).await }));
        }
        let mut too_many = 0;
        for t in tasks {
            if matches!(t.await.unwrap(), Err(LoginError::TooMany)) {
                too_many += 1;
            }
        }
        assert!(too_many > 0, "the queue must overflow");
        assert_eq!(auth.verifier.permits.available_permits(), VERIFY_PARALLEL);
        assert_eq!(auth.verifier.waiting.load(Ordering::SeqCst), 0);
    }
}

#[cfg(test)]
mod cli_session_tests {
    use super::*;

    fn anna() -> SessionUser {
        SessionUser { id: 1, name: "Anna".into(), rolle: Some("admin".into()), rechte: Right::ALL.to_vec(), client: None }
    }

    /// Workstation sessions: only as bearer, fixed end, renewal bounded, revoked
    /// by logout and by the user's password change; browser sessions untouched.
    #[tokio::test]
    async fn cli_sessions_expire_renew_and_end() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let auth = Auth::new(false, false);
        let (id, info) = auth.create_cli(anna(), "PC-A");
        assert_eq!(info.user.client.as_deref(), Some("PC-A"));
        // the user row does not exist in this database: keep the session as long as it is not re-read
        assert_eq!(auth.lookup_cli(&db, &id).await.map(|u| u.name), Some("Anna".into()));
        assert!(auth.lookup(&db, &id).await.is_none(), "never as cookie");
        let browser = auth.create(anna());
        assert!(auth.lookup_cli(&db, &browser).await.is_none(), "a browser session is no bearer");
        assert_eq!(auth.session_counts(&db).await, (1, 1));
        // over: gone
        auth.sessions.lock().unwrap().get_mut(&key_of(&id)).unwrap().cli.as_mut().unwrap().expires = now_s();
        assert!(auth.lookup_cli(&db, &id).await.is_none());
        assert!(!auth.sessions.lock().unwrap().contains_key(&key_of(&id)));
        assert!(auth.renew_cli(&db, &id).await.is_none());
        // renewal never beyond the renewal limit
        let (id, _) = auth.create_cli(anna(), "PC-A");
        auth.sessions.lock().unwrap().get_mut(&key_of(&id)).unwrap().cli.as_mut().unwrap().renew_until = now_s() + 60;
        auth.sessions.lock().unwrap().get_mut(&key_of(&id)).unwrap().cli.as_mut().unwrap().expires = now_s() + 10;
        let r = auth.renew_cli(&db, &id).await.unwrap();
        assert!(r.expires_in <= 60 && r.expires_in >= 50, "{r:?}");
        // the browser logout cannot end it, the workstation logout can
        auth.remove(&id);
        assert!(auth.lookup_cli(&db, &id).await.is_some());
        assert!(!auth.remove_cli(&db, &browser).await, "not a workstation session");
        assert!(auth.remove_cli(&db, &id).await);
        assert!(auth.lookup_cli(&db, &id).await.is_none());
        // a password change (end_user) ends workstation sessions too
        let (id, _) = auth.create_cli(anna(), "PC-B");
        auth.end_user(1);
        assert!(auth.lookup_cli(&db, &id).await.is_none());
        // lifetime: default, set, clamped
        assert_eq!(auth.cli_lifetime(), CLI_LIFETIME);
        auth.set_cli_lifetime(Duration::from_secs(2 * 3600));
        let (_, info) = auth.create_cli(anna(), "");
        assert!(info.expires_in <= 7200 && info.expires_in > 7190);
        assert_eq!(info.user.client.as_deref(), Some("unbekannt"));
        auth.set_cli_lifetime(Duration::from_secs(1));
        assert_eq!(auth.cli_lifetime(), CLI_LIFETIME_MIN);
        auth.set_cli_lifetime(Duration::from_secs(u64::MAX / 4));
        assert_eq!(auth.cli_lifetime(), CLI_LIFETIME_MAX);
        assert_eq!(clean_client(&"x".repeat(200)).len(), MAX_CLIENT);
    }

    async fn rows(db: &Db) -> i64 {
        db.scalar(&format!("SELECT COUNT(*) AS n FROM {CLI_SESSIONS}"), &[]).await.unwrap().as_i64().unwrap()
    }

    /// A workstation session survives a restart of the server (a new `Auth`):
    /// stored hashed, loaded on the first request, renewal and logout reach the
    /// database; a new password, a disabled user and expiry end the stored ones.
    #[tokio::test]
    async fn cli_sessions_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("t");
        let h = hash_password("geheim123").unwrap();
        create_user(&db, &a, &NewUser { name: "Root".into(), rolle: Some(json!("admin")), ..Default::default() }, h.clone()).await.unwrap();
        let u = create_user(&db, &a, &NewUser { name: "Anna".into(), rolle: Some(json!("lesen")), ..Default::default() }, h.clone()).await.unwrap();
        let first = Auth::new(false, false);
        let (id, info) = first.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-A").await.unwrap();
        assert_eq!(rows(&db).await, 1);
        // only the hash is stored, never the secret
        let stored = db.scalar(&format!("SELECT Hash AS h FROM {CLI_SESSIONS}"), &[]).await.unwrap().as_str().map(String::from).unwrap();
        assert_eq!(stored, hex(&key_of(&id)));
        assert_ne!(stored, id);

        // "restart": a new Auth knows nothing in memory
        let second = Auth::new(false, false);
        assert_eq!(second.session_counts(&db).await, (0, 1), "counted in the database");
        let back = second.cli_info(&db, &id).await.expect("session after the restart");
        assert_eq!(back.user.name, "Anna");
        assert_eq!(back.user.client.as_deref(), Some("PC-A"));
        assert_eq!(back.expires_at, info.expires_at);
        assert_eq!(back.renew_until, info.renew_until);
        assert!(second.lookup(&db, &id).await.is_none(), "never as cookie");
        // a renewal is stored: a third start sees the new end
        let key = key_of(&id);
        second.sessions.lock().unwrap().get_mut(&key).unwrap().cli.as_mut().unwrap().expires = now_s() + 30;
        let r = second.renew_cli(&db, &id).await.unwrap();
        assert!(r.expires_in > 30);
        let third = Auth::new(false, false);
        assert_eq!(third.cli_info(&db, &id).await.unwrap().expires_at, r.expires_at);
        // an unknown secret: None, and not asked again for a while
        let bogus = "ab".repeat(32);
        assert!(third.lookup_cli(&db, &bogus).await.is_none());
        assert!(third.cli_misses.lock().unwrap().contains_key(&key_of(&bogus)));

        // logout on another instance deletes the row; the first instance, which
        // still has the session in memory, notices at its next check
        assert!(third.remove_cli(&db, &id).await);
        assert_eq!(rows(&db).await, 0);
        assert!(Auth::new(false, false).lookup_cli(&db, &id).await.is_none());
        first.sessions.lock().unwrap().get_mut(&key).unwrap().checked = Instant::now() - RECHECK - Duration::from_secs(1);
        assert!(first.lookup_cli(&db, &id).await.is_none(), "revoked elsewhere");

        // L2: a renewal of a session whose row is gone ends it
        let (id, _) = first.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-A").await.unwrap();
        db.execute_raw(&format!("DELETE FROM {CLI_SESSIONS}")).await.unwrap();
        assert!(first.renew_cli(&db, &id).await.is_none());
        assert!(!first.sessions.lock().unwrap().contains_key(&key_of(&id)));
        // L3: over in memory, but renewed in the database by another server: the row stays
        // and the next request loads the later end
        let (id, _) = first.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-A").await.unwrap();
        first.sessions.lock().unwrap().get_mut(&key_of(&id)).unwrap().cli.as_mut().unwrap().expires = now_s();
        assert!(first.lookup_cli(&db, &id).await.is_none());
        assert_eq!(rows(&db).await, 1, "renewed elsewhere: not deleted");
        assert!(first.lookup_cli(&db, &id).await.is_some(), "loaded again with the later end");
        assert!(first.remove_cli(&db, &id).await);
        // L1: a session ended while its row was being written does not come back
        let (id, _) = first.create_cli(SessionUser { id: u.id, name: "Anna".into(), rolle: None, rechte: vec![], client: None }, "PC-X");
        first.sessions.lock().unwrap().remove(&key_of(&id));
        assert!(!first.store_cli(&db, &id).await);
        assert_eq!(rows(&db).await, 0);
        let (id, _) = first.create_cli(SessionUser { id: u.id, name: "Anna".into(), rolle: None, rechte: vec![], client: None }, "PC-Y");
        assert!(first.store_cli(&db, &id).await);
        assert_eq!(rows(&db).await, 1);
        assert!(first.remove_cli(&db, &id).await);
        // a new password and a disabled user delete the stored sessions
        let (id, _) = first.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-A").await.unwrap();
        set_password(&db, &a, u.id, h.clone()).await.unwrap();
        assert_eq!(rows(&db).await, 0);
        assert!(Auth::new(false, false).lookup_cli(&db, &id).await.is_none());
        let (id, _) = first.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-A").await.unwrap();
        update_user(&db, &a, u.id, &UserPatch { aktiv: Some(false), ..Default::default() }).await.unwrap();
        assert_eq!(rows(&db).await, 0);
        assert!(Auth::new(false, false).lookup_cli(&db, &id).await.is_none());
        update_user(&db, &a, u.id, &UserPatch { aktiv: Some(true), ..Default::default() }).await.unwrap();

        // expired rows: not loaded (and deleted), cleaned up at the start and with a login
        let (id, _) = first.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-A").await.unwrap();
        db.execute_raw(&format!("UPDATE {CLI_SESSIONS} SET Ablauf = 1")).await.unwrap();
        let fresh = Auth::new(false, false);
        assert!(fresh.lookup_cli(&db, &id).await.is_none());
        assert!(fresh.cli_misses.lock().unwrap().contains_key(&key_of(&id)), "not read again on every request");
        assert_eq!(rows(&db).await, 0);
        first.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-A").await.unwrap();
        first.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-B").await.unwrap();
        db.execute_raw(&format!("UPDATE {CLI_SESSIONS} SET Ablauf = 1 WHERE Arbeitsplatz = 'PC-A'")).await.unwrap();
        assert_eq!(cleanup_cli_sessions(&db).await.unwrap(), 1);
        assert_eq!(rows(&db).await, 1);
        db.execute_raw(&format!("UPDATE {CLI_SESSIONS} SET Ablauf = 1")).await.unwrap();
        first.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-C").await.unwrap();
        assert_eq!(rows(&db).await, 1, "the login removed the expired row");
    }

    /// v19 → v20 adds the table (all backends get it, MySQL with its TRY index).
    #[tokio::test]
    async fn upgrade_adds_the_session_table() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        assert!(db.schema().await.has_table(CLI_SESSIONS));
        db.execute_raw(&format!("DROP TABLE {CLI_SESSIONS}")).await.unwrap();
        db.execute_raw("UPDATE elager_meta SET val = 19 WHERE name = 'ddl_version'").await.unwrap();
        db.reload_schema().await.unwrap();
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(19));
        assert!(db.schema().await.has_table(CLI_SESSIONS));
        for b in [crate::db::Backend::Sqlite, crate::db::Backend::Postgres, crate::db::Backend::MySql] {
            let s = crate::db::ddl::upgrade_statements(b).join(";\n");
            assert!(s.contains("CREATE TABLE IF NOT EXISTS elager_cli_sitzung") && s.contains("elager_cli_sitzung_ux"), "{b:?}");
            let purge = crate::db::ddl::uninstall_statements(b, &[], true).join(";\n");
            assert!(purge.contains("DROP TABLE IF EXISTS elager_cli_sitzung"), "{b:?}");
        }
    }

    /// Without the table (extension older than v20) sessions stay in memory, as before.
    #[tokio::test]
    async fn cli_sessions_without_the_table() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        create_user(&db, &Actor::new("t"), &NewUser { name: "Anna".into(), rolle: Some(json!("admin")), ..Default::default() }, hash_password("geheim123").unwrap()).await.unwrap();
        db.execute_raw(&format!("DROP TABLE {CLI_SESSIONS}")).await.unwrap();
        db.reload_schema().await.unwrap();
        let auth = Auth::new(false, false);
        let (id, _) = auth.login_cli(&db, "anna", "geheim123", "10.0.0.1", "PC-A").await.unwrap();
        assert!(auth.lookup_cli(&db, &id).await.is_some());
        assert_eq!(auth.session_counts(&db).await, (0, 1));
        assert!(Auth::new(false, false).lookup_cli(&db, &id).await.is_none());
        assert_eq!(cleanup_cli_sessions(&db).await.unwrap(), 0);
        assert!(auth.remove_cli(&db, &id).await);
    }
}
