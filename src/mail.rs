// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Sending e-mail over SMTP (lettre, rustls with ring), independent of what is
//! sent: invoices today (`domain::invoice_mail`), orders to suppliers later.
//!
//! * The configuration lives only in ElageR's own ini, section `[Mail]`:
//!   `Server`, `Port`, `Sicherheit` (`starttls` | `tls` | `none`), `Benutzer`,
//!   `Passwort` or `PasswortDatei`, `Absender`, optional `Antwort_An`. It is
//!   read on every use, so a change on the settings page needs no restart.
//! * Without `Server` mail goes to the local MTA relay: `localhost`, port 25
//!   (or `Port`), no TLS, no login (`Benutzer`/`Passwort` without `Server` are
//!   refused, `Sicherheit` is ignored). Without `Absender` the caller's
//!   fallback sender is used (the company e-mail); without either, mail is
//!   not set up.
//! * The password never leaves this module: not in the database, not in any
//!   API or MCP answer ([`Status`] only says whether mail is set up and who the
//!   sender is), not in logs or error messages (`Debug` of [`Config`] hides it).
//! * [`send`] builds one message (plain text body, attachments) and returns its
//!   Message-ID; BCC recipients are only in the envelope, never in the headers.
//! * [`test`] connects, says EHLO, starts TLS and authenticates, without mail.
//! * Mail accounts (`domain::mail_accounts`, Einstellungen → Mail) come
//!   first: [`Config::from_account`] builds the settings of an account from
//!   its database row plus the password of the ini section
//!   `[Mail.<Kurzname>]` (`Passwort` or `PasswortDatei`, read like `[Mail]`).
//!   Without an account for a purpose `[Mail]` applies as before.

use crate::domain::mail_accounts::MailAccount;
use crate::settings::ElagerIni;
use anyhow::{anyhow, bail, Context, Result};
use lettre::message::header::ContentType;
use lettre::message::{Attachment as LAttachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
#[cfg(test)]
use lettre::transport::stub::AsyncStubTransport;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::Serialize;
use std::time::Duration;

/// Section of the ini.
pub const SECTION: &str = "Mail";

/// Most recipients of one message (To and Bcc together).
const MAX_RECIPIENTS: usize = 20;

/// Largest message (all attachments), bytes; most providers accept 20–25 MB.
pub const MAX_SIZE: usize = 20 * 1024 * 1024;

/// Seconds for connecting and every SMTP command.
const TIMEOUT_SECS: u64 = 30;

/// Hint where mail is set up (German, for messages).
pub const WHERE: &str = "Abschnitt [Mail] der elager.ini (Einstellungen → Dateien → ElageR: Server, Port, Sicherheit, Benutzer, Passwort, Absender); ohne Server über das lokale Relay (localhost:25)";

/// Host of the local relay (no `Server` set).
pub const RELAY_HOST: &str = "localhost";

/// Neither `[Mail] Absender` nor a fallback sender.
pub const NO_SENDER: &str = "E-Mail-Versand ist nicht eingerichtet – Absender fehlt: [Mail] Absender oder E-Mail unter Einstellungen → Betrieb eintragen";

/// Transport security.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// plain connection upgraded with STARTTLS (required), default port 587
    StartTls,
    /// TLS from the first byte (SMTPS), default port 465
    Tls,
    /// no encryption (only a relay on the same machine or network), port 25
    None,
}

impl Security {
    fn parse(s: &str) -> Result<Security> {
        Self::parse_named(s, "[Mail] Sicherheit")
    }

    /// `what` names the setting in the error.
    pub fn parse_named(s: &str, what: &str) -> Result<Security> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "starttls" => Ok(Security::StartTls),
            "tls" | "ssl" | "smtps" | "imaps" => Ok(Security::Tls),
            "none" | "keine" | "aus" => Ok(Security::None),
            o => bail!("{what} „{o}“ unbekannt: starttls, tls oder none"),
        }
    }

    fn default_port(self) -> u16 {
        match self {
            Security::StartTls => 587,
            Security::Tls => 465,
            Security::None => 25,
        }
    }
}

/// How messages leave: the SMTP server, or (tests) lettre's stub transport.
#[derive(Clone)]
enum Via {
    Smtp,
    #[cfg(test)]
    Stub(AsyncStubTransport),
}

/// The mail settings. The password is private to this module.
#[derive(Clone)]
pub struct Config {
    pub server: String,
    pub port: u16,
    pub security: Security,
    pub user: Option<String>,
    password: Option<String>,
    /// sender as given (`Name <adresse>` or `adresse`)
    pub sender: Mailbox,
    pub reply_to: Option<Mailbox>,
    /// the local relay (no `Server` in the ini)
    pub relay: bool,
    /// the mail account used (short name); None: `[Mail]` of the ini
    pub konto: Option<String>,
    /// "BCC an mich" goes here when set (the account's own address); None:
    /// the company e-mail (Einstellungen → Betrieb)
    pub bcc: Option<Mailbox>,
    /// a copy of each sent message goes into this IMAP folder (account with
    /// IMAP and folder Gesendet); best effort, a failure is only logged
    sent_copy: Option<(crate::imap::Settings, String)>,
    via: Via,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("server", &self.server)
            .field("port", &self.port)
            .field("security", &self.security)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("sender", &self.sender.to_string())
            .field("konto", &self.konto)
            .field("sent_copy", &self.sent_copy.as_ref().map(|(_, f)| f))
            .finish()
    }
}

/// What the GUI, `/api/info` and MCP may learn about the mail settings.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Status {
    /// a sender is known and the settings are usable
    pub configured: bool,
    /// sent through the local relay (localhost, no `Server` set)
    pub relay: bool,
    /// the sender address (no password, no user name)
    pub absender: Option<String>,
    /// why the settings cannot be used (None: fine or not set up)
    pub fehler: Option<String>,
    /// the mail account used (short name); None: `[Mail]` of the elager.ini
    #[serde(skip_serializing_if = "Option::is_none")]
    pub konto: Option<String>,
    /// address of "BCC an mich" when an account sends (its own address)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bcc: Option<String>,
}

fn value(ini: &ElagerIni, key: &str) -> Option<String> {
    ini.get(SECTION, key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// One address or `Name <address>`.
pub fn mailbox(s: &str) -> Result<Mailbox> {
    let t = s.trim();
    t.parse::<Mailbox>().map_err(|_| anyhow!("„{t}“ ist keine gültige E-Mail-Adresse"))
}

/// A list of addresses separated by `,` or `;` (empty entries skipped); a
/// separator inside a quoted name (`"Müller, Hans" <a@b.de>`) or inside `<…>`
/// does not split.
pub fn mailboxes(s: &str) -> Result<Vec<Mailbox>> {
    let (mut parts, mut cur, mut quoted, mut angle, mut escaped) = (Vec::new(), String::new(), false, false, false);
    for c in s.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' if !angle => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            ',' | ';' if !quoted && !angle => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if quoted {
        bail!("Empfänger: Anführungszeichen nicht geschlossen");
    }
    parts.push(cur);
    parts.iter().map(|x| x.trim()).filter(|x| !x.is_empty()).map(mailbox).collect()
}

impl Config {
    /// The settings of `[Mail]`. `fallback_sender`: used when `Absender` is
    /// not set (the company e-mail); without either, an error ([`NO_SENDER`]).
    pub fn from_ini(ini: &ElagerIni, fallback_sender: Option<&str>) -> Result<Config> {
        Self::parse(ini, fallback_sender, true)
    }

    /// `read_secret = false` (status only): a PasswortDatei is checked for
    /// existence, not read.
    fn parse(ini: &ElagerIni, fallback_sender: Option<&str>, read_secret: bool) -> Result<Config> {
        let server = value(ini, "Server");
        let relay = server.is_none();
        if relay && ["Benutzer", "Passwort", "PasswortDatei"].iter().any(|k| value(ini, k).is_some()) {
            bail!("[Mail] Benutzer/Passwort ohne Server: das lokale Relay (localhost) nimmt keine Anmeldung – Server eintragen oder Benutzer und Passwort entfernen");
        }
        // the relay: always without TLS (Sicherheit is ignored)
        let security = match relay {
            true => Security::None,
            false => Security::parse(&value(ini, "Sicherheit").unwrap_or_default())?,
        };
        let port = match value(ini, "Port") {
            None => security.default_port(),
            Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| anyhow!("[Mail] Port „{p}“ ist keine Portnummer"))?,
        };
        let sender = match (value(ini, "Absender"), fallback_sender.map(str::trim).filter(|s| !s.is_empty())) {
            (Some(a), _) => mailbox(&a).context("[Mail] Absender")?,
            (None, Some(f)) => mailbox(f).context("E-Mail unter Einstellungen → Betrieb (Absender)")?,
            (None, None) => bail!("{NO_SENDER} (Server-Einstellungen: {WHERE})"),
        };
        let server = server.unwrap_or_else(|| RELAY_HOST.to_string());
        let reply_to = value(ini, "Antwort_An").map(|r| mailbox(&r).context("[Mail] Antwort_An")).transpose()?;
        let user = value(ini, "Benutzer");
        let password = password_of(ini, SECTION, read_secret)?;
        if password.is_some() && user.is_none() {
            bail!("[Mail] Passwort ohne Benutzer: Benutzer eintragen");
        }
        if user.is_some() && password.is_none() {
            bail!("[Mail] Benutzer ohne Passwort: Passwort oder PasswortDatei eintragen");
        }
        if security == Security::None && user.is_some() {
            bail!("[Mail] Anmeldung nur verschlüsselt: Sicherheit starttls oder tls wählen (sonst ginge das Passwort im Klartext)");
        }
        Ok(Config { server, port, security, user, password, sender, reply_to, relay, konto: None, bcc: None, sent_copy: None, via: Via::Smtp })
    }

    /// The settings of mail account `a` (SMTP part); the password comes from
    /// the ini section `[Mail.<Kurzname>]`. `read_secret = false` (status):
    /// a PasswortDatei is only checked for existence.
    pub fn from_account(a: &MailAccount, ini: &ElagerIni, read_secret: bool) -> Result<Config> {
        let k = &a.kurzname;
        let relay = a.smtp_server.is_none();
        if relay && a.smtp_benutzer.is_some() {
            bail!("Mailkonto „{k}“: SMTP-Benutzer ohne SMTP-Server – das lokale Relay (localhost) nimmt keine Anmeldung");
        }
        let security = match relay {
            true => Security::None,
            false => Security::parse_named(&a.smtp_sicherheit, &format!("Mailkonto „{k}“: SMTP-Verschlüsselung"))?,
        };
        let port = match a.smtp_port {
            None => security.default_port(),
            Some(p) => u16::try_from(p).ok().filter(|p| *p > 0).ok_or_else(|| anyhow!("Mailkonto „{k}“: SMTP-Port {p} ist keine Portnummer"))?,
        };
        let sender = account_sender(a)?;
        let user = a.smtp_benutzer.clone();
        let password = match user.is_some() {
            true => password_of(ini, &account_section(k), read_secret)?,
            false => None,
        };
        if user.is_some() && password.is_none() {
            bail!("Mailkonto „{k}“: Passwort fehlt – in der elager.ini des Servers unter [{}] Passwort=… (oder PasswortDatei=…) eintragen", account_section(k));
        }
        if security == Security::None && user.is_some() {
            bail!("Mailkonto „{k}“: Anmeldung nur verschlüsselt – starttls oder tls wählen");
        }
        // the copy into Gesendet: only when sending for real (the password is read)
        let sent_copy = match (read_secret, &a.imap_server, &a.ordner_gesendet) {
            (true, Some(host), Some(folder)) => {
                let sec = Security::parse_named(&a.imap_sicherheit, &format!("Mailkonto „{k}“: IMAP-Verschlüsselung"))?;
                let pw = account_password(ini, k)?;
                match (sec, pw) {
                    (Security::None, _) | (_, None) => None,
                    (sec, Some(pw)) => {
                        let port = a.imap_port.and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
                        Some((crate::imap::Settings::new(host, port, sec, a.imap_user(), pw), folder.clone()))
                    }
                }
            }
            _ => None,
        };
        Ok(Config {
            sent_copy,
            server: a.smtp_server.clone().unwrap_or_else(|| RELAY_HOST.to_string()),
            port,
            security,
            user,
            password,
            bcc: Some(Mailbox::new(None, sender.email.clone())),
            sender,
            reply_to: None,
            relay,
            konto: Some(k.clone()),
            via: Via::Smtp,
        })
    }

    /// A configuration that sends nothing: lettre's stub transport records the
    /// messages (tests; `ok = false` makes every send fail).
    #[cfg(test)]
    pub fn stub(sender: &str, ok: bool) -> (Config, AsyncStubTransport) {
        let t = if ok { AsyncStubTransport::new_ok() } else { AsyncStubTransport::new_error() };
        let c = Config {
            server: "stub.invalid".into(),
            port: 25,
            security: Security::None,
            user: None,
            password: None,
            sender: mailbox(sender).expect("test sender"),
            reply_to: None,
            relay: false,
            konto: None,
            bcc: None,
            sent_copy: None,
            via: Via::Stub(t.clone()),
        };
        (c, t)
    }

    fn transport(&self) -> Result<AsyncSmtpTransport<Tokio1Executor>> {
        let b = match self.security {
            Security::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&self.server),
            Security::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&self.server),
            Security::None => Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.server)),
        }
        .map_err(|e| anyhow!("SMTP-Server {}: {}", self.server, clean(&e.to_string())))?;
        let mut b = b.port(self.port).timeout(Some(Duration::from_secs(TIMEOUT_SECS)));
        if let (Some(u), Some(p)) = (&self.user, &self.password) {
            b = b.credentials(Credentials::new(u.clone(), p.clone()));
        }
        Ok(b.build())
    }
}

/// Status for GUI and API (never the password, never the user name).
pub fn status(ini: &ElagerIni, fallback_sender: Option<&str>) -> Status {
    match Config::parse(ini, fallback_sender, false) {
        Ok(c) => Status { configured: true, relay: c.relay, absender: Some(c.sender.to_string()), fehler: None, ..Default::default() },
        Err(e) => Status { configured: false, relay: value(ini, "Server").is_none(), absender: value(ini, "Absender"), fehler: Some(e.to_string()), ..Default::default() },
    }
}

/// Status of sending through mail account `a` (no secrets).
pub fn status_account(a: &MailAccount, ini: &ElagerIni) -> Status {
    let konto = Some(a.kurzname.clone());
    match Config::from_account(a, ini, false) {
        Ok(c) => Status { configured: true, relay: c.relay, absender: Some(c.sender.to_string()), fehler: None, bcc: c.bcc.map(|m| m.to_string()), konto },
        Err(e) => Status { configured: false, relay: a.smtp_server.is_none(), absender: account_sender(a).ok().map(|m| m.to_string()), fehler: Some(e.to_string()), bcc: None, konto },
    }
}

// ---------------------------------------------------------------------------
// Mail accounts: the password in the ini
// ---------------------------------------------------------------------------

/// Prefix of the ini sections of the mail accounts: `[Mail.<Kurzname>]`.
pub const ACCOUNT_PREFIX: &str = "Mail.";

/// The ini section that holds the password of account `kurzname`.
pub fn account_section(kurzname: &str) -> String {
    format!("{ACCOUNT_PREFIX}{kurzname}")
}

/// Whether `section` is the section of a mail account (`Mail.<name>`).
pub fn is_account_section(section: &str) -> bool {
    let s = section.trim();
    s.len() > ACCOUNT_PREFIX.len() && s.get(..ACCOUNT_PREFIX.len()).is_some_and(|p| p.eq_ignore_ascii_case(ACCOUNT_PREFIX))
}

/// The lines the administrator adds to the elager.ini for account
/// `kurzname` (without the value).
pub fn account_ini_lines(kurzname: &str) -> Vec<String> {
    vec![format!("[{}]", account_section(kurzname)), "Passwort=".into(), format!("; oder statt Passwort: PasswortDatei=/etc/elager/mail-{}.pass", kurzname.to_lowercase())]
}

/// Whether a password is set for account `kurzname` (the file of a
/// PasswortDatei must exist; it is not read): Ok(true/false) or the error.
pub fn account_password_present(ini: &ElagerIni, kurzname: &str) -> Result<bool> {
    Ok(password_of(ini, &account_section(kurzname), false)?.is_some())
}

/// The password of account `a` (for IMAP); None: none in the ini.
pub fn account_password(ini: &ElagerIni, kurzname: &str) -> Result<Option<String>> {
    password_of(ini, &account_section(kurzname), true)
}

/// `Passwort` or `PasswortDatei` of `section`. `read_secret = false`: a
/// PasswortDatei is checked for existence only (Some("") when it exists).
fn password_of(ini: &ElagerIni, section: &str, read_secret: bool) -> Result<Option<String>> {
    let file = ini.get(section, "PasswortDatei").map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    Ok(match (ini.get(section, "Passwort").filter(|p| !p.is_empty()), file) {
        (Some(p), _) => Some(p),
        (None, Some(file)) if !read_secret => match std::path::Path::new(&file).is_file() {
            true => Some(String::new()),
            false => bail!("[{section}] PasswortDatei {file} nicht gefunden"),
        },
        (None, Some(file)) => {
            let raw = std::fs::read_to_string(&file).map_err(|e| anyhow!("[{section}] PasswortDatei {file} nicht lesbar: {}", e.kind()))?;
            Some(raw.trim_end_matches(['\r', '\n']).to_string()).filter(|p| !p.is_empty())
        }
        (None, None) => None,
    })
}

/// The sender of account `a`: `Anzeigename <adresse>`.
pub fn account_sender(a: &MailAccount) -> Result<Mailbox> {
    let m = mailbox(&a.absender_email).with_context(|| format!("Mailkonto „{}“: Absender", a.kurzname))?;
    Ok(Mailbox::new(a.absender_name.clone().filter(|n| !n.trim().is_empty()), m.email))
}

/// The configuration for sending, with a German error when mail is not set up.
pub fn require(ini: &ElagerIni, fallback_sender: Option<&str>) -> Result<Config> {
    Config::from_ini(ini, fallback_sender)
}

/// An attachment.
#[derive(Debug, Clone)]
pub struct Attachment {
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// One message: plain text body, attachments.
#[derive(Debug, Clone, Default)]
pub struct Outgoing {
    pub to: Vec<Mailbox>,
    /// blind copies: in the envelope only
    pub bcc: Vec<Mailbox>,
    pub subject: String,
    pub body: String,
    pub attachments: Vec<Attachment>,
}

/// A message as built: lettre's message and its Message-ID (with `<>`).
pub struct Built {
    pub message: Message,
    pub message_id: String,
}

/// Builds the MIME message (From = the configured sender, Reply-To if set,
/// a fresh Message-ID on the sender's domain).
pub fn build(cfg: &Config, out: &Outgoing) -> Result<Built> {
    if out.to.is_empty() {
        bail!("Kein Empfänger angegeben");
    }
    if out.to.len() + out.bcc.len() > MAX_RECIPIENTS {
        bail!("Zu viele Empfänger (höchstens {MAX_RECIPIENTS})");
    }
    let subject = out.subject.trim();
    if subject.is_empty() {
        bail!("Betreff fehlt");
    }
    if subject.contains(['\r', '\n']) {
        bail!("Der Betreff darf keinen Zeilenumbruch enthalten");
    }
    let size: usize = out.attachments.iter().map(|a| a.bytes.len()).sum();
    if size > MAX_SIZE {
        bail!("Anhänge zu groß ({} MB, höchstens {} MB)", size / 1_048_576, MAX_SIZE / 1_048_576);
    }
    let domain = cfg.sender.email.domain().to_string();
    let message_id = format!("<{}@{}>", uuid::Uuid::new_v4().simple(), domain);
    let mut b = Message::builder().from(cfg.sender.clone()).subject(subject).message_id(Some(message_id.clone())).date_now();
    if let Some(r) = &cfg.reply_to {
        b = b.reply_to(r.clone());
    }
    for m in &out.to {
        b = b.to(m.clone());
    }
    for m in &out.bcc {
        b = b.bcc(m.clone());
    }
    // lines end in CRLF on the wire
    let text = out.body.replace("\r\n", "\n").replace('\n', "\r\n");
    let mut parts = MultiPart::mixed().singlepart(SinglePart::plain(text));
    for a in &out.attachments {
        let ct = ContentType::parse(&a.content_type).map_err(|_| anyhow!("Unbekannter Inhaltstyp {}", a.content_type))?;
        parts = parts.singlepart(LAttachment::new(a.name.clone()).body(a.bytes.clone(), ct));
    }
    let message = b.multipart(parts).map_err(|e| anyhow!("E-Mail nicht erstellbar: {e}"))?;
    Ok(Built { message, message_id })
}

/// Error text of lettre without anything secret (lettre never puts the
/// password into its errors; the server's reply may echo the user name).
fn clean(s: &str) -> String {
    s.replace(['\r', '\n'], " ").chars().take(500).collect()
}

/// Sends `out`; returns the Message-ID. With an account that names an IMAP
/// folder Gesendet a copy goes there afterwards (a failure is logged, the
/// send counts).
pub async fn send(cfg: &Config, out: &Outgoing) -> Result<String> {
    let built = build(cfg, out)?;
    let copy = cfg.sent_copy.as_ref().map(|_| built.message.formatted());
    match &cfg.via {
        #[cfg(test)]
        Via::Stub(t) => t.send(built.message).await.map_err(|e| anyhow!("Versand fehlgeschlagen: {e}"))?,
        Via::Smtp => {
            let t = cfg.transport()?;
            t.send(built.message).await.map(|_| ()).map_err(|e| anyhow!("Versand über {}:{} fehlgeschlagen: {}", cfg.server, cfg.port, clean(&e.to_string())))?
        }
    };
    if let (Some((imap, folder)), Some(bytes)) = (&cfg.sent_copy, copy) {
        match crate::imap::append_sent(imap, folder, &bytes).await {
            Ok(()) => tracing::info!("{} in IMAP-Ordner „{folder}“ von {} abgelegt", built.message_id, imap.host),
            Err(e) => tracing::warn!("{} versendet, aber nicht in IMAP-Ordner „{folder}“ abgelegt: {e}", built.message_id),
        }
    }
    Ok(built.message_id)
}

/// Connection test: connect, TLS, EHLO and login, no mail.
pub async fn test(cfg: &Config) -> Result<String> {
    match &cfg.via {
        #[cfg(test)]
        Via::Stub(_) => Ok("Testtransport".into()),
        Via::Smtp => {
            let t = cfg.transport()?;
            match t.test_connection().await {
                Ok(true) => Ok(format!(
                    "Verbindung zu {}{}:{} ({}){} erfolgreich",
                    if cfg.relay { "lokalem Relay " } else { "" },
                    cfg.server,
                    cfg.port,
                    match cfg.security {
                        Security::StartTls => "STARTTLS",
                        Security::Tls => "TLS",
                        Security::None => "unverschlüsselt",
                    },
                    if cfg.user.is_some() { " mit Anmeldung" } else { "" }
                )),
                Ok(false) => bail!("SMTP-Server {}:{} antwortet nicht", cfg.server, cfg.port),
                Err(e) => bail!("Verbindung zu {}:{} fehlgeschlagen: {}", cfg.server, cfg.port, clean(&e.to_string())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ini(text: &str) -> (tempfile::TempDir, ElagerIni) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("elager.ini");
        std::fs::write(&p, text).unwrap();
        let i = ElagerIni::load(p).unwrap();
        (dir, i)
    }

    #[test]
    fn config_from_ini() {
        let (_d, i) = ini("[Mail]\nServer=smtp.example.org\nBenutzer=werkstatt\nPasswort=geheim-123\nAbsender=Werkstatt <rechnung@example.org>\n");
        let c = Config::from_ini(&i, None).unwrap();
        assert_eq!((c.port, c.security, c.relay), (587, Security::StartTls, false));
        assert_eq!(c.sender.email.to_string(), "rechnung@example.org");
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("geheim-123"), "{dbg}");
        let s = serde_json::to_string(&status(&i, None)).unwrap();
        assert!(!s.contains("geheim") && !s.contains("werkstatt\""), "{s}");
        assert!(s.contains("\"configured\":true"), "{s}");

        let (_d, i) = ini("[Mail]\nServer=smtp.example.org\nSicherheit=tls\nAbsender=a@example.org\n");
        let c = Config::from_ini(&i, Some("firma@example.org")).unwrap();
        assert_eq!((c.port, c.security), (465, Security::Tls));
        assert_eq!(c.sender.email.to_string(), "a@example.org", "the ini's Absender wins");

        // no [Mail]: the local relay with the company e-mail as sender
        let (_d, i) = ini("[Server]\nBind=127.0.0.1:1\n");
        let c = Config::from_ini(&i, Some("Werkstatt <buero@example.org>")).unwrap();
        assert_eq!((c.server.as_str(), c.port, c.security, c.relay, c.user.is_none()), (RELAY_HOST, 25, Security::None, true, true));
        assert_eq!(c.sender.email.to_string(), "buero@example.org");
        let st = status(&i, Some("buero@example.org"));
        assert!(st.configured && st.relay && st.fehler.is_none(), "{st:?}");
        // … without a sender: not set up, a clear German error
        let e = require(&i, None).unwrap_err().to_string();
        assert!(e.contains("nicht eingerichtet") && e.contains("Absender fehlt") && e.contains("Betrieb"), "{e}");
        let st = status(&i, None);
        assert!(!st.configured && st.fehler.unwrap().contains("Absender fehlt"));
        assert!(Config::from_ini(&i, Some("kein-at")).is_err());
        // the relay: Port overrides, Sicherheit is ignored, a login is refused
        let (_d, i) = ini("[Mail]\nPort=2525\nSicherheit=tls\nAbsender=a@example.org\n");
        let c = Config::from_ini(&i, None).unwrap();
        assert_eq!((c.port, c.security, c.relay), (2525, Security::None, true));
        let (_d, i) = ini("[Mail]\nBenutzer=u\nPasswort=Relay-Geheim\nAbsender=a@example.org\n");
        let e = Config::from_ini(&i, None).unwrap_err().to_string();
        assert!(e.contains("ohne Server") && !e.contains("Relay-Geheim"), "{e}");
        assert!(!serde_json::to_string(&status(&i, None)).unwrap().contains("Relay-Geheim"));

        // a password without encryption is refused
        let (_d, i) = ini("[Mail]\nServer=smtp.example.org\nSicherheit=none\nBenutzer=u\nPasswort=p\nAbsender=a@example.org\n");
        let e = Config::from_ini(&i, None).unwrap_err().to_string();
        assert!(e.contains("verschlüsselt") && !e.contains("=p"), "{e}");
        let st = status(&i, None);
        assert!(!st.configured && st.fehler.is_some());

        // password from a file
        let dir = tempfile::tempdir().unwrap();
        let pw = dir.path().join("pw");
        std::fs::write(&pw, "aus-datei\n").unwrap();
        let (_d, i) = ini(&format!("[Mail]\nServer=s.example.org\nBenutzer=u\nPasswortDatei={}\nAbsender=a@example.org\n", pw.display()));
        let c = Config::from_ini(&i, None).unwrap();
        assert_eq!(c.password.as_deref(), Some("aus-datei"));
        // the status only checks that the file exists
        assert!(status(&i, None).configured);
        let (_d, i) = ini("[Mail]\nServer=s.example.org\nBenutzer=u\nPasswortDatei=/nonexistent/elager-pw\nAbsender=a@example.org\n");
        let st = status(&i, None);
        assert!(!st.configured && st.fehler.unwrap().contains("nicht gefunden"));
    }

    /// The connection test of the relay: EHLO without TLS and login, against a
    /// minimal SMTP responder in this process (no real server).
    #[tokio::test]
    async fn relay_connection_test() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let (sock, _) = l.accept().await.unwrap();
            let (r, mut w) = sock.into_split();
            let mut r = BufReader::new(r);
            w.write_all(b"220 test ESMTP\r\n").await.unwrap();
            let mut seen = Vec::new();
            let mut line = String::new();
            while r.read_line(&mut line).await.unwrap() > 0 {
                let cmd = line.trim().to_ascii_uppercase();
                seen.push(cmd.clone());
                let reply: &[u8] = if cmd.starts_with("EHLO") { b"250 test\r\n" } else if cmd == "QUIT" { b"221 bye\r\n" } else { b"250 ok\r\n" };
                w.write_all(reply).await.unwrap();
                if cmd == "QUIT" {
                    break;
                }
                line.clear();
            }
            seen
        });
        let (_d, i) = ini(&format!("[Mail]\nPort={port}\n"));
        let cfg = Config::from_ini(&i, Some("buero@example.org")).unwrap();
        let m = test(&cfg).await.unwrap();
        assert!(m.contains("lokalem Relay") && m.contains("unverschlüsselt") && !m.contains("Anmeldung"), "{m}");
        let seen = srv.await.unwrap();
        assert!(seen.iter().any(|c| c.starts_with("EHLO")) && !seen.iter().any(|c| c.starts_with("AUTH") || c.starts_with("STARTTLS")), "{seen:?}");
    }

    fn account(k: &str) -> MailAccount {
        MailAccount {
            id: Some(1),
            kurzname: k.into(),
            absender_email: "blacksmith@example.org".into(),
            absender_name: Some("Schmiede".into()),
            smtp_server: Some("mail.example.org".into()),
            smtp_sicherheit: "tls".into(),
            smtp_benutzer: Some("blacksmith@example.org".into()),
            imap_server: Some("mail.example.org".into()),
            imap_sicherheit: "tls".into(),
            ordner_gesendet: Some("Sent".into()),
            aktiv: true,
            ..Default::default()
        }
    }

    #[test]
    fn config_from_account() {
        // the password from [Mail.<kurzname>]; the old [Mail] is not used
        let (_d, i) = ini("[Mail]\nServer=alt.example.org\nAbsender=alt@example.org\n\n[Mail.blacksmith]\nPasswort=Konto-Geheim\n");
        let c = Config::from_account(&account("blacksmith"), &i, true).unwrap();
        assert_eq!((c.server.as_str(), c.port, c.security, c.relay), ("mail.example.org", 465, Security::Tls, false));
        assert_eq!(c.sender.to_string(), "Schmiede <blacksmith@example.org>");
        assert_eq!(c.bcc.as_ref().unwrap().to_string(), "blacksmith@example.org", "BCC follows the account");
        assert_eq!(c.password.as_deref(), Some("Konto-Geheim"));
        assert_eq!(c.konto.as_deref(), Some("blacksmith"));
        assert!(c.sent_copy.is_some(), "IMAP and folder Gesendet: copy");
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("Konto-Geheim"), "{dbg}");
        // the section name is case-insensitive
        let (_d, i) = ini("[mail.BLACKSMITH]\nPasswort=x\n");
        assert!(Config::from_account(&account("blacksmith"), &i, true).is_ok());
        // status: configured, never the password
        let (_d, i) = ini("[Mail.blacksmith]\nPasswort=Konto-Geheim\n");
        let st = status_account(&account("blacksmith"), &i);
        let j = serde_json::to_string(&st).unwrap();
        assert!(st.configured && !j.contains("Geheim") && j.contains("\"konto\":\"blacksmith\""), "{j}");
        assert!(account_password_present(&i, "blacksmith").unwrap());
        assert!(!account_password_present(&i, "andere").unwrap());
        // no password: a clear error naming the ini lines
        let (_d, i) = ini("[Mail]\nPasswort=fremd\n");
        let e = Config::from_account(&account("blacksmith"), &i, true).unwrap_err().to_string();
        assert!(e.contains("[Mail.blacksmith]") && e.contains("Passwort fehlt"), "{e}");
        assert!(!status_account(&account("blacksmith"), &i).configured);
        // the local relay: no server, no login, no password needed
        let mut relay = account("relay");
        relay.smtp_server = None;
        relay.smtp_benutzer = None;
        let c = Config::from_account(&relay, &i, true).unwrap();
        assert_eq!((c.server.as_str(), c.port, c.security, c.relay), (RELAY_HOST, 25, Security::None, true));
        assert!(c.sent_copy.is_none(), "no IMAP password: no copy");
        // a PasswortDatei: status checks existence, sending reads it
        let dir = tempfile::tempdir().unwrap();
        let pw = dir.path().join("pw");
        std::fs::write(&pw, "aus-datei\n").unwrap();
        let (_d, i) = ini(&format!("[Mail.blacksmith]\nPasswortDatei={}\n", pw.display()));
        assert_eq!(Config::from_account(&account("blacksmith"), &i, true).unwrap().password.as_deref(), Some("aus-datei"));
        assert!(status_account(&account("blacksmith"), &i).configured);
        let (_d, i) = ini("[Mail.blacksmith]\nPasswortDatei=/nonexistent/elager-pw\n");
        assert!(status_account(&account("blacksmith"), &i).fehler.unwrap().contains("nicht gefunden"));
        // the ini lines shown to the administrator carry no value
        assert_eq!(account_ini_lines("blacksmith")[..2], ["[Mail.blacksmith]".to_string(), "Passwort=".to_string()]);
        assert!(is_account_section("Mail.x") && is_account_section(" mail.X ") && !is_account_section("Mail") && !is_account_section("Mail.") && !is_account_section("Mailer"));
    }

    /// Sending through an account's settings with the stub: From and BCC.
    #[tokio::test]
    async fn account_sender_and_bcc_in_message() {
        let (mut cfg, stub) = Config::stub("x@example.org", true);
        let a = account("blacksmith");
        cfg.sender = account_sender(&a).unwrap();
        cfg.bcc = Some(Mailbox::new(None, cfg.sender.email.clone()));
        let out = Outgoing { to: mailboxes("kunde@example.com").unwrap(), bcc: vec![cfg.bcc.clone().unwrap()], subject: "Bestellung".into(), body: "x".into(), attachments: vec![] };
        send(&cfg, &out).await.unwrap();
        let msgs = stub.messages().await;
        let (env, raw) = &msgs[0];
        assert!(raw.contains("From: Schmiede <blacksmith@example.org>"), "{raw}");
        assert!(env.to().iter().any(|a| a.to_string() == "blacksmith@example.org"));
    }

    #[test]
    fn mailbox_lists() {
        let v = mailboxes("\"Müller, Hans\" <a@b.de>; c@d.de,  ,e@f.de").unwrap();
        let e: Vec<String> = v.iter().map(|m| m.email.to_string()).collect();
        assert_eq!(e, ["a@b.de", "c@d.de", "e@f.de"]);
        assert_eq!(v[0].name.as_deref(), Some("Müller, Hans"));
        assert!(mailboxes("\"offen <a@b.de>").is_err());
        assert!(mailboxes("a@b.de, kein-at").is_err());
        assert!(mailboxes("").unwrap().is_empty());
    }

    #[tokio::test]
    async fn builds_and_sends_through_stub() {
        let (cfg, stub) = Config::stub("Werkstatt <rechnung@example.org>", true);
        let out = Outgoing {
            to: mailboxes("kunde@example.com").unwrap(),
            bcc: mailboxes("ich@example.org").unwrap(),
            subject: "Rechnung RE2026-0001".into(),
            body: "Guten Tag,\nanbei die Rechnung.".into(),
            attachments: vec![Attachment { name: "RE2026-0001.pdf".into(), content_type: "application/pdf".into(), bytes: b"%PDF-1.7 test".to_vec() }],
        };
        let id = send(&cfg, &out).await.unwrap();
        assert!(id.starts_with('<') && id.ends_with("@example.org>"), "{id}");
        let msgs = stub.messages().await;
        assert_eq!(msgs.len(), 1);
        let (env, raw) = &msgs[0];
        let to: Vec<String> = env.to().iter().map(|a| a.to_string()).collect();
        assert!(to.contains(&"kunde@example.com".to_string()) && to.contains(&"ich@example.org".to_string()), "{to:?}");
        assert!(raw.contains("To: kunde@example.com"), "{raw}");
        assert!(raw.contains("From: Werkstatt <rechnung@example.org>"), "{raw}");
        assert!(raw.contains("Subject: Rechnung RE2026-0001"), "{raw}");
        assert!(raw.contains(&format!("Message-ID: {id}")), "{raw}");
        assert!(!raw.contains("ich@example.org"), "Bcc not in the headers: {raw}");
        assert!(!raw.to_ascii_lowercase().contains("\nbcc:"), "{raw}");
        assert!(raw.contains("filename=\"RE2026-0001.pdf\""), "{raw}");
        assert!(raw.contains("Content-Type: application/pdf"), "{raw}");
        assert!(raw.contains("anbei die Rechnung."), "{raw}");

        // errors: no recipient, no subject, a line break in the subject
        assert!(send(&cfg, &Outgoing { subject: "x".into(), ..Default::default() }).await.is_err());
        assert!(send(&cfg, &Outgoing { to: out.to.clone(), ..Default::default() }).await.is_err());
        assert!(send(&cfg, &Outgoing { to: out.to.clone(), subject: "a\r\nBcc: x@example.com".into(), ..Default::default() }).await.is_err());
        assert!(mailboxes("kein-at, x@example.com").is_err());
        assert_eq!(mailboxes("a@example.com; b@example.com,").unwrap().len(), 2);

        let (bad, _) = Config::stub("a@example.org", false);
        assert!(send(&bad, &out).await.unwrap_err().to_string().contains("fehlgeschlagen"));
    }
}
