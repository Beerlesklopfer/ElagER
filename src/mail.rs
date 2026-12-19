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
pub const WHERE: &str = "Abschnitt [Mail] der elager.ini (Einstellungen → ElageR.ini: Server, Port, Sicherheit, Benutzer, Passwort, Absender); ohne Server über das lokale Relay (localhost:25)";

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
    /// `bcc` is the company's archive address (sent from a personal mailbox,
    /// v45): always delivered, never replaced by the copy into Gesendet
    pub bcc_archive: bool,
    /// a copy of each sent message goes into this IMAP folder (account with
    /// IMAP and folder Gesendet); best effort, a failure is only logged
    sent_copy: Option<(crate::imap::Settings, String)>,
    /// files a sent message further, e.g. into project folders
    /// (`crate::projectmail::filer`); set by the caller, None: nothing more
    pub filer: Option<Filer>,
    /// own CA (PEM) trusted besides the webpki roots (`[Mail.<Kurzname>] CA`)
    pub ca: Option<std::path::PathBuf>,
    /// IMAP of the account, for drafts (`crate::belegdraft`): None without
    /// IMAP, Err: why it cannot be used (no password …)
    pub(crate) imap: Option<std::result::Result<(i64, crate::imap::Settings), String>>,
    /// tests: drafts go into this in-memory mailbox instead of IMAP
    #[cfg(test)]
    pub(crate) drafts_stub: Option<std::sync::Arc<tokio::sync::Mutex<crate::mailapp::store::fake::FakeStore>>>,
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
    /// the IMAP folder a copy of each sent message goes into; "BCC an mich"
    /// is then that copy (no BCC to the own address unless the copy fails)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kopie_gesendet: Option<String>,
    /// the account is the personal mailbox of the user who sends (v45)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub persoenlich: bool,
    /// a note for the send dialog, e.g. why the personal mailbox is not used
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hinweis: Option<String>,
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
        Ok(Config {
            server,
            port,
            security,
            user,
            password,
            sender,
            reply_to,
            relay,
            konto: None,
            bcc: None,
            bcc_archive: false,
            sent_copy: None,
            filer: None,
            ca: None,
            imap: None,
            #[cfg(test)]
            drafts_stub: None,
            via: Via::Smtp,
        })
    }

    /// The settings of mail account `a` (SMTP part); the password comes from
    /// the ini section `[Mail.<Kurzname>]`. `read_secret = false` (status):
    /// a PasswortDatei is only checked for existence.
    pub fn from_account(a: &MailAccount, ini: &ElagerIni, read_secret: bool) -> Result<Config> {
        let k = &a.kurzname;
        let section = account_section(k);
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
        if security == Security::None && user.is_some() {
            bail!("Mailkonto „{k}“: Anmeldung nur verschlüsselt – starttls oder tls wählen");
        }
        let password = match user.is_some() {
            true => {
                let pw = password_of(ini, &section, read_secret).map_err(|e| anyhow!("Mailkonto „{k}“: {e}"))?;
                if pw.is_none() {
                    bail!("Mailkonto „{k}“: Passwort fehlt – in der elager.ini des Servers unter [{section}] Passwort=… (oder PasswortDatei=…) eintragen");
                }
                // the password goes only to the server named next to it
                check_bound(ini, a, false)?;
                pw
            }
            false => None,
        };
        let ca = account_ca(ini, k)?;
        // the copy into Gesendet: only when sending for real; a problem there
        // (no password, other server, unreadable file) skips the copy, never the send
        let sent_copy = match (read_secret, &a.imap_server, &a.ordner_gesendet) {
            (true, Some(_), Some(folder)) => match account_imap(a, ini) {
                Ok(s) => Some((s, folder.clone())),
                Err(e) => {
                    tracing::warn!("Mailkonto „{k}“: keine Kopie in „{folder}“ – {e:#}");
                    None
                }
            },
            _ => None,
        };
        Ok(Config {
            sent_copy,
            filer: None,
            ca,
            server: a.smtp_server.clone().unwrap_or_else(|| RELAY_HOST.to_string()),
            port,
            security,
            user,
            password,
            bcc: Some(Mailbox::new(None, sender.email.clone())),
            bcc_archive: false,
            sender,
            reply_to: None,
            relay,
            konto: Some(k.clone()),
            imap: match (read_secret, &a.imap_server, a.id) {
                (true, Some(_), Some(id)) => Some(account_imap(a, ini).map(|s| (id, s)).map_err(|e| format!("{e:#}"))),
                _ => None,
            },
            #[cfg(test)]
            drafts_stub: None,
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
            bcc_archive: false,
            sent_copy: None,
            filer: None,
            ca: None,
            imap: None,
            drafts_stub: None,
            via: Via::Stub(t.clone()),
        };
        (c, t)
    }

    /// Hands the formatted message to the transport for `envelope`.
    async fn send_raw(&self, envelope: &lettre::address::Envelope, bytes: &[u8]) -> Result<()> {
        match &self.via {
            #[cfg(test)]
            Via::Stub(t) => t.send_raw(envelope, bytes).await.map(|_| ()).map_err(|e| anyhow!("Versand fehlgeschlagen: {e}")),
            Via::Smtp => {
                let t = self.transport()?;
                t.send_raw(envelope, bytes).await.map(|_| ()).map_err(|e| anyhow!("Versand über {}:{} fehlgeschlagen: {}", self.server, self.port, chain(&e)))
            }
        }
    }

    fn transport(&self) -> Result<AsyncSmtpTransport<Tokio1Executor>> {
        let b = match (&self.ca, self.security) {
            // an own CA: TLS parameters with that root added to the webpki roots
            (Some(ca), sec) if sec != Security::None => {
                use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};
                let pem = std::fs::read(ca).map_err(|e| anyhow!("CA-Zertifikat {} nicht lesbar: {}", ca.display(), e.kind()))?;
                let cert = Certificate::from_pem(&pem).map_err(|e| anyhow!("CA-Zertifikat {}: {e}", ca.display()))?;
                let params = TlsParameters::builder(self.server.clone())
                    .add_root_certificate(cert)
                    .build_rustls()
                    .map_err(|e| anyhow!("TLS-Einstellungen für {}: {e}", self.server))?;
                let tls = match sec {
                    Security::Tls => Tls::Wrapper(params),
                    _ => Tls::Required(params),
                };
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.server).tls(tls)
            }
            (_, Security::StartTls) => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&self.server).map_err(|e| anyhow!("SMTP-Server {}: {}", self.server, chain(&e)))?,
            (_, Security::Tls) => AsyncSmtpTransport::<Tokio1Executor>::relay(&self.server).map_err(|e| anyhow!("SMTP-Server {}: {}", self.server, chain(&e)))?,
            (_, Security::None) => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.server),
        };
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
    let kopie_gesendet = a.imap_server.as_ref().and(a.ordner_gesendet.clone());
    match Config::from_account(a, ini, false) {
        Ok(c) => Status {
            configured: true,
            relay: c.relay,
            absender: Some(c.sender.to_string()),
            fehler: None,
            bcc: c.bcc.map(|m| m.to_string()),
            konto,
            kopie_gesendet,
            persoenlich: false,
            hinweis: None,
        },
        Err(e) => Status {
            configured: false,
            relay: a.smtp_server.is_none(),
            absender: account_sender(a).ok().map(|m| m.to_string()),
            fehler: Some(format!("{e:#}")),
            bcc: None,
            konto,
            kopie_gesendet: None,
            persoenlich: false,
            hinweis: None,
        },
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

/// The lines the administrator adds to the elager.ini for account `a`
/// (without the password): the section, the servers the password is bound
/// to, `Passwort=` and the alternatives as comments.
pub fn account_ini_lines(a: &MailAccount) -> Vec<String> {
    let mut v = vec![format!("[{}]", account_section(&a.kurzname))];
    if let Some(h) = &a.smtp_server {
        v.push(format!("Server={h}"));
        if let Ok((port, sec)) = bound_values(a, false) {
            v.push(format!("Port={port}"));
            if sec != Security::None {
                v.push(format!("TLS={}", sec_key(sec)));
            }
        }
    }
    if let Some(h) = a.imap_server.as_ref().filter(|h| !a.smtp_server.as_ref().is_some_and(|s| s.eq_ignore_ascii_case(h))) {
        v.push(format!("IMAPServer={h}"));
    }
    if a.imap_server.is_some() {
        if let Ok((port, sec)) = bound_values(a, true) {
            v.push(format!("IMAPPort={port}"));
            v.push(format!("IMAPTLS={}", sec_key(sec)));
        }
    }
    v.push("Passwort=".into());
    v.push(format!("; oder statt Passwort: PasswortDatei=/etc/elager/mail-{}.pass", a.kurzname.to_lowercase()));
    v.push("; optional eine eigene CA (PEM): CA=/etc/elager/mail-ca.pem".into());
    v
}

/// Longest mailbox password accepted from a user (characters).
pub const PASSWORD_MAX: usize = 256;

/// A mailbox password a user may set: not empty, no control characters, no
/// blanks at the start or end (the ini reader trims values).
pub fn check_mailbox_password(pw: &str) -> Result<()> {
    if pw.is_empty() {
        bail!("Passwort fehlt");
    }
    if pw.chars().count() > PASSWORD_MAX {
        bail!("Passwort: höchstens {PASSWORD_MAX} Zeichen");
    }
    if pw.chars().any(char::is_control) {
        bail!("Passwort: keine Steuerzeichen oder Zeilenumbrüche");
    }
    if pw.trim() != pw {
        bail!("Passwort: keine Leerzeichen am Anfang oder Ende");
    }
    Ok(())
}

/// Writes the password of account `a` into the elager.ini at `path`: the
/// section `[Mail.<Kurzname>]` gets the servers, ports and encryption the
/// password is bound to (as [`account_ini_lines`]) and `Passwort`; an older
/// binding and a `PasswortDatei` of the section go. The file keeps its
/// comments and order (`settings::IniDoc`) and stays readable by the owner
/// only. The password is never logged, stored in the database or returned.
pub fn write_account_password(path: &std::path::Path, a: &MailAccount, password: &str) -> Result<()> {
    check_mailbox_password(password)?;
    crate::settings::with_save_lock(|| {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => bail!("Passwort nicht gespeichert: {} nicht lesbar ({}) – bitte den Administrator bitten, es dort einzutragen", path.display(), e.kind()),
        };
        let mut doc = crate::settings::IniDoc::parse(&bytes);
        let section = account_section(&a.kurzname);
        for k in ["Server", "Port", "TLS", "IMAPServer", "IMAPPort", "IMAPTLS", "PasswortDatei", "Passwort"] {
            doc.set(&section, k, None)?;
        }
        for l in account_ini_lines(a).iter().skip(1).filter(|l| !l.starts_with(';')) {
            if let Some((k, v)) = l.split_once('=').filter(|(k, _)| *k != "Passwort") {
                doc.set(&section, k, Some(v))?;
            }
        }
        doc.set(&section, "Passwort", Some(password))?;
        let out = doc.to_bytes()?;
        // no backup: a copy of the file would hold every password in it
        // (and the service's backup folder lies below its data folder)
        crate::settings::write_file(path, &out, true, None)
            .map_err(|e| anyhow!("Passwort nicht gespeichert: {} nicht beschreibbar ({e:#}) – bitte den Administrator bitten, es dort einzutragen", path.display()))
    })
}

/// The password of an account is used only for the server named in its ini
/// section (`Server`, for IMAP `IMAPServer`, else `Server`): changing the
/// server in the database never sends the password elsewhere.
fn check_bound(ini: &ElagerIni, a: &MailAccount, imap: bool) -> Result<()> {
    let k = &a.kurzname;
    let section = account_section(k);
    let (host, kind) = match imap {
        true => (a.imap_server.as_deref(), "IMAP"),
        false => (a.smtp_server.as_deref(), "SMTP"),
    };
    let Some(host) = host else { return Ok(()) };
    let (key, named) = match imap {
        true => match plain(ini, &section, "IMAPServer") {
            Some(h) => ("IMAPServer", Some(h)),
            None => ("Server", plain(ini, &section, "Server")),
        },
        false => ("Server", plain(ini, &section, "Server")),
    };
    let missing_key = if imap && !a.smtp_server.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(host)) { "IMAPServer" } else { "Server" };
    match named {
        None => bail!("Mailkonto „{k}“: in der elager.ini fehlt [{section}] {missing_key}={host} – das Passwort gilt nur für den dort genannten Server"),
        Some(n) if !n.trim().eq_ignore_ascii_case(host) => {
            bail!("Mailkonto „{k}“: der {kind}-Server {host} passt nicht zu [{section}] {key}={n} der elager.ini – das Passwort wird nicht verwendet")
        }
        Some(_) => {}
    }
    // optional: port and encryption bound like the server
    let (port, sec) = bound_values(a, imap)?;
    let (port_key, tls_key) = if imap { ("IMAPPort", "IMAPTLS") } else { ("Port", "TLS") };
    let raw = |key: &str| plain(ini, &section, key);
    if let Some(p) = raw(port_key) {
        match p.parse::<u16>() {
            Ok(n) if n == port => {}
            Ok(_) => bail!("Mailkonto „{k}“: der {kind}-Port {port} passt nicht zu [{section}] {port_key}={p} der elager.ini – das Passwort wird nicht verwendet"),
            Err(_) => bail!("Mailkonto „{k}“: [{section}] {port_key}={p} ist keine Portnummer"),
        }
    }
    if let Some(t) = raw(tls_key) {
        let want = match t.to_ascii_lowercase().as_str() {
            "starttls" => Security::StartTls,
            "tls" | "ssl" => Security::Tls,
            _ => bail!("Mailkonto „{k}“: [{section}] {tls_key}={t} unbekannt – starttls oder tls (ssl); unverschlüsselt nie"),
        };
        if want != sec {
            bail!(
                "Mailkonto „{k}“: die {kind}-Verschlüsselung {} passt nicht zu [{section}] {tls_key}={t} der elager.ini – das Passwort wird nicht verwendet",
                sec_key(sec)
            );
        }
    }
    Ok(())
}

/// A value of an account section without a trailing `; comment` (as in the
/// example elager.ini); never used for the password.
fn plain(ini: &ElagerIni, section: &str, key: &str) -> Option<String> {
    ini.get(section, key).map(|v| v.split(';').next().unwrap_or_default().trim().to_string()).filter(|v| !v.is_empty())
}

/// The ini spelling of an encryption mode.
fn sec_key(sec: Security) -> &'static str {
    match sec {
        Security::StartTls => "starttls",
        Security::Tls => "tls",
        Security::None => "none",
    }
}

/// The effective port and encryption of account `a` for SMTP or IMAP
/// (an empty port: the default of the encryption).
fn bound_values(a: &MailAccount, imap: bool) -> Result<(u16, Security)> {
    let k = &a.kurzname;
    let (sec, port, what) = match imap {
        true => (&a.imap_sicherheit, a.imap_port, "IMAP"),
        false => (&a.smtp_sicherheit, a.smtp_port, "SMTP"),
    };
    let sec = Security::parse_named(sec, &format!("Mailkonto „{k}“: {what}-Verschlüsselung"))?;
    let default = match (imap, sec) {
        (true, Security::Tls) => 993,
        (true, _) => 143,
        (false, s) => s.default_port(),
    };
    let port = match port {
        None => default,
        Some(p) => u16::try_from(p).ok().filter(|p| *p > 0).ok_or_else(|| anyhow!("Mailkonto „{k}“: {what}-Port {p} ist keine Portnummer"))?,
    };
    Ok((port, sec))
}

/// `[Mail.<Kurzname>] CA`: an own CA (PEM) for SMTP and IMAP; the file must exist.
fn account_ca(ini: &ElagerIni, kurzname: &str) -> Result<Option<std::path::PathBuf>> {
    let section = account_section(kurzname);
    match plain(ini, &section, "CA") {
        None => Ok(None),
        Some(p) => {
            let p = std::path::PathBuf::from(p);
            match p.is_file() {
                true => Ok(Some(p)),
                false => bail!("[{section}] CA {} nicht gefunden", p.display()),
            }
        }
    }
}

/// The IMAP settings of account `a` (password read, bound to the server,
/// encrypted only, own CA).
pub fn account_imap(a: &MailAccount, ini: &ElagerIni) -> Result<crate::imap::Settings> {
    let k = &a.kurzname;
    let section = account_section(k);
    let host = a.imap_server.as_deref().ok_or_else(|| anyhow!("Mailkonto „{k}“: kein IMAP-Server eingetragen"))?;
    let sec = Security::parse_named(&a.imap_sicherheit, &format!("Mailkonto „{k}“: IMAP-Verschlüsselung"))?;
    if sec == Security::None {
        bail!("Mailkonto „{k}“: IMAP nur verschlüsselt (tls oder starttls)");
    }
    let pw = password_of(ini, &section, true)
        .map_err(|e| anyhow!("Mailkonto „{k}“: {e}"))?
        .ok_or_else(|| anyhow!("Mailkonto „{k}“: Passwort fehlt – in der elager.ini des Servers unter [{section}] Passwort=… eintragen"))?;
    check_bound(ini, a, true)?;
    let port = a.imap_port.and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
    Ok(crate::imap::Settings::new(host, port, sec, a.imap_user(), pw).with_ca(account_ca(ini, k)?))
}

/// Whether a password is set for account `kurzname` (the file of a
/// PasswortDatei must exist; it is not read): Ok(true/false) or the error.
pub fn account_password_present(ini: &ElagerIni, kurzname: &str) -> Result<bool> {
    Ok(password_of(ini, &account_section(kurzname), false)?.is_some())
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

/// Header of a document mail stored as a draft (`domain::doc_drafts`):
/// `<beleg> <id> <art> <token>`. The mail app reads it when the draft is
/// sent; it never leaves ElageR (a sent mail is built anew without it).
#[derive(Debug, Clone, PartialEq)]
pub struct DocHeader(pub String);

/// Name of [`DocHeader`].
pub const DOC_HEADER: &str = "X-ElageR-Beleg";

impl lettre::message::header::Header for DocHeader {
    fn name() -> lettre::message::header::HeaderName {
        lettre::message::header::HeaderName::new_from_ascii_str(DOC_HEADER)
    }
    fn parse(s: &str) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(DocHeader(s.trim().to_string()))
    }
    fn display(&self) -> lettre::message::header::HeaderValue {
        lettre::message::header::HeaderValue::new(Self::name(), self.0.clone())
    }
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

/// An error with all its causes (e.g. the TLS reason behind a failed
/// connection), on one line; lettre never puts the password into an error.
fn chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(c) = src {
        let t = c.to_string();
        if !s.contains(&t) {
            s.push_str(": ");
            s.push_str(&t);
        }
        src = c.source();
    }
    clean(&s)
}

/// A sent message handed to a [`Filer`]: the raw message, its Message-ID and
/// subject, the projects it belongs to and the document it carries.
pub struct Filing {
    pub bytes: Vec<u8>,
    pub message_id: String,
    pub subject: String,
    pub projects: Vec<i64>,
    /// rechnung | angebot | bestellung
    pub beleg: &'static str,
    pub beleg_id: i64,
}

/// Files a sent message further (it spawns its own work and never fails the send).
pub type Filer = std::sync::Arc<dyn Fn(Filing) + Send + Sync>;

/// The copy of a sent message for the account's IMAP folder Gesendet, put
/// there by [`SentCopy::spawn`] in the background (after the send log), and
/// for the [`Filer`] of the configuration ([`SentCopy::spawn_for`]).
pub struct SentCopy {
    imap: Option<(crate::imap::Settings, String)>,
    bytes: Vec<u8>,
    message_id: String,
    subject: String,
    filer: Option<Filer>,
}

impl SentCopy {
    /// Appends the copy in a task of its own; errors are only logged.
    pub fn spawn(self) {
        self.spawn_for(Vec::new(), "", 0);
    }

    /// Like [`SentCopy::spawn`], and hands the message to the filer for
    /// `projects` (document `beleg` #`beleg_id`) when there are any.
    pub fn spawn_for(self, projects: Vec<i64>, beleg: &'static str, beleg_id: i64) {
        let SentCopy { imap, bytes, message_id, subject, filer } = self;
        if let (Some(f), false) = (filer, projects.is_empty()) {
            f(Filing { bytes: bytes.clone(), message_id: message_id.clone(), subject, projects, beleg, beleg_id });
        }
        let Some((imap, folder)) = imap else { return };
        tokio::spawn(async move {
            match crate::imap::append_sent(&imap, &folder, &bytes).await {
                Ok(()) => tracing::info!("{message_id} in IMAP-Ordner „{folder}“ von {} abgelegt", imap.host),
                Err(e) => tracing::warn!("{message_id} versendet, aber nicht in IMAP-Ordner „{folder}“ abgelegt: {e:#}"),
            }
        });
    }
}

/// Sends `out`; returns the Message-ID and, for an account with an IMAP
/// folder Gesendet or a configuration with a [`Filer`], the copy to put
/// there (the caller spawns it after writing its send log, so the answer
/// never waits for IMAP).
pub async fn send_message(cfg: &Config, out: &Outgoing) -> Result<(String, Option<SentCopy>)> {
    let built = build(cfg, out)?;
    send_prepared(cfg, built.message, built.message_id, out.subject.trim()).await
}

/// Sends a message built by the caller (the mail app: Cc, In-Reply-To,
/// References); like [`send_message`] otherwise. `message_id` with `<>`,
/// `subject` for the filer.
pub async fn send_prepared(cfg: &Config, message: Message, message_id: String, subject: &str) -> Result<(String, Option<SentCopy>)> {
    let bytes = message.formatted();
    let (envelope, left_out) = without_own_bcc(cfg, &message);
    cfg.send_raw(&envelope, &bytes).await?;
    let mut imap = cfg.sent_copy.clone();
    // "BCC an mich" left out: the copy into Gesendet is filed now (not in the
    // background), and if that fails the BCC goes out after all
    // (nothing left out – no own BCC: the copy stays for the background)
    if let Some(env) = left_out {
        if let Some((settings, folder)) = imap.take() {
            file_or_bcc(cfg, &settings, &folder, &env, &bytes, &message_id).await;
        }
    }
    let copy = (imap.is_some() || cfg.filer.is_some()).then(|| SentCopy { imap, bytes, message_id: message_id.clone(), subject: subject.to_string(), filer: cfg.filer.clone() });
    Ok((message_id, copy))
}

/// How long the copy into Gesendet may take before "BCC an mich" goes out instead.
const SENT_COPY_TIMEOUT: Duration = Duration::from_secs(15);

/// Files the copy into `folder` within [`SENT_COPY_TIMEOUT`]; on an error or
/// timeout sends the left-out own BCC (`env`) instead, so no copy is lost.
async fn file_or_bcc(cfg: &Config, settings: &crate::imap::Settings, folder: &str, env: &lettre::address::Envelope, bytes: &[u8], message_id: &str) {
    let why = match tokio::time::timeout(SENT_COPY_TIMEOUT, crate::imap::append_sent(settings, folder, bytes)).await {
        Ok(Ok(())) => {
            tracing::info!("{message_id} in IMAP-Ordner „{folder}“ von {} abgelegt (statt BCC an mich)", settings.host);
            return;
        }
        Ok(Err(e)) => format!("{e:#}"),
        Err(_) => format!("Zeitüberschreitung nach {} s", SENT_COPY_TIMEOUT.as_secs()),
    };
    let to = env.to().iter().map(|a| a.to_string()).collect::<Vec<_>>().join(", ");
    tracing::warn!("{message_id} versendet, aber nicht in IMAP-Ordner „{folder}“ abgelegt ({why}): BCC an {to} geht stattdessen hinaus");
    if let Err(e) = cfg.send_raw(env, bytes).await {
        tracing::warn!("{message_id}: BCC an {to} ließ sich auch nicht senden: {e:#}");
    }
}

/// The envelope without "BCC an mich" when the account files a copy into
/// Gesendet (that copy is the copy, no second one in the inbox), and the
/// envelope of what was left out (sent after all when the copy fails, see
/// [`SentCopy::spawn_for`]). Only own addresses (sender, the account's BCC)
/// that are not in To/Cc are left out; others stay.
fn without_own_bcc(cfg: &Config, message: &Message) -> (lettre::address::Envelope, Option<lettre::address::Envelope>) {
    use lettre::message::header::{Cc, To};
    use lettre::message::Mailboxes;
    let env = message.envelope().clone();
    if cfg.sent_copy.is_none() {
        return (env, None);
    }
    let low = |a: &lettre::Address| a.to_string().to_lowercase();
    // an archive BCC (personal mailbox) is no own copy: it always goes out
    let own: Vec<String> = std::iter::once(&cfg.sender).chain(cfg.bcc.as_ref().filter(|_| !cfg.bcc_archive)).map(|m| low(&m.email)).collect();
    let headers = message.headers();
    let visible: Vec<String> = headers
        .get::<To>()
        .map(Mailboxes::from)
        .into_iter()
        .chain(headers.get::<Cc>().map(Mailboxes::from))
        .flat_map(|m| m.into_iter().map(|b| low(&b.email)).collect::<Vec<_>>())
        .collect();
    let (out, keep): (Vec<lettre::Address>, Vec<lettre::Address>) = env.to().iter().cloned().partition(|a| {
        let a = low(a);
        own.contains(&a) && !visible.contains(&a)
    });
    if out.is_empty() || keep.is_empty() {
        return (env, None);
    }
    match (lettre::address::Envelope::new(env.from().cloned(), keep), lettre::address::Envelope::new(env.from().cloned(), out)) {
        (Ok(k), Ok(o)) => (k, Some(o)),
        _ => (env, None),
    }
}

/// Sends `out` and starts the copy into Gesendet at once; returns the Message-ID.
#[cfg_attr(not(test), allow(dead_code))]
pub async fn send(cfg: &Config, out: &Outgoing) -> Result<String> {
    let (id, copy) = send_message(cfg, out).await?;
    if let Some(c) = copy {
        c.spawn();
    }
    Ok(id)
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
                Err(e) => bail!("Verbindung zu {}:{} fehlgeschlagen: {}", cfg.server, cfg.port, chain(&e)),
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
        let (_d, i) = ini("[Mail]\nServer=alt.example.org\nAbsender=alt@example.org\n\n[Mail.blacksmith]\nServer=mail.example.org\nPasswort=Konto-Geheim\n");
        let c = Config::from_account(&account("blacksmith"), &i, true).unwrap();
        assert_eq!((c.server.as_str(), c.port, c.security, c.relay), ("mail.example.org", 465, Security::Tls, false));
        assert_eq!(c.sender.to_string(), "Schmiede <blacksmith@example.org>");
        assert_eq!(c.bcc.as_ref().unwrap().to_string(), "blacksmith@example.org", "BCC follows the account");
        assert_eq!(c.password.as_deref(), Some("Konto-Geheim"));
        assert_eq!(c.konto.as_deref(), Some("blacksmith"));
        assert!(c.sent_copy.is_some(), "IMAP and folder Gesendet: copy");
        assert_eq!(status_account(&account("blacksmith"), &i).kopie_gesendet.as_deref(), Some("Sent"), "the dialog names the copy");
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("Konto-Geheim"), "{dbg}");
        // the section name is case-insensitive
        let (_d, i) = ini("[mail.BLACKSMITH]\nserver=MAIL.example.org\nPasswort=x\n");
        assert!(Config::from_account(&account("blacksmith"), &i, true).is_ok());
        // the password is bound to the server named next to it
        let (_d, i) = ini("[Mail.blacksmith]\nPasswort=Konto-Geheim\n");
        let e = Config::from_account(&account("blacksmith"), &i, true).unwrap_err().to_string();
        assert!(e.contains("Server=mail.example.org") && !e.contains("Geheim"), "{e}");
        assert!(!status_account(&account("blacksmith"), &i).configured);
        let mut evil = account("blacksmith");
        evil.smtp_server = Some("evil.example.com".into());
        let (_d, i) = ini("[Mail.blacksmith]\nServer=mail.example.org\nPasswort=Konto-Geheim\n");
        let e = Config::from_account(&evil, &i, true).unwrap_err().to_string();
        assert!(e.contains("evil.example.com") && e.contains("passt nicht"), "{e}");
        // IMAP: IMAPServer, else Server
        let mut other = account("blacksmith");
        other.imap_server = Some("imap.example.org".into());
        let (_d, i) = ini("[Mail.blacksmith]\nServer=mail.example.org\nPasswort=Konto-Geheim\n");
        let e = account_imap(&other, &i).unwrap_err().to_string();
        assert!(e.contains("imap.example.org") && e.contains("passt nicht"), "{e}");
        let c = Config::from_account(&other, &i, true).unwrap();
        assert!(c.sent_copy.is_none(), "IMAP not bound: the mail goes out, no copy");
        let (_d, i) = ini("[Mail.blacksmith]\nServer=mail.example.org\nIMAPServer=imap.example.org\nPasswort=Konto-Geheim\n");
        assert_eq!(account_imap(&other, &i).unwrap().host, "imap.example.org");
        assert_eq!(account_ini_lines(&other)[1..7], ["Server=mail.example.org", "Port=465", "TLS=tls", "IMAPServer=imap.example.org", "IMAPPort=993", "IMAPTLS=tls"].map(String::from));
        // port and encryption bound like the server (optional keys)
        let cfg = |text: &str| {
            let (_d, i) = ini(text);
            Config::from_account(&account("blacksmith"), &i, true).map(|_| ()).map_err(|e| e.to_string())
        };
        let base = "[Mail.blacksmith]\nServer=mail.example.org   ; Kommentar\nPasswort=Konto-Geheim\n";
        assert!(cfg(&format!("{base}Port=465\nTLS=tls\n")).is_ok());
        assert!(cfg(&format!("{base}TLS=SSL\n")).is_ok(), "ssl is tls");
        assert!(cfg(&format!("{base}Port=465 ; SSL\n")).is_ok(), "comment after the value");
        let e = cfg(&format!("{base}Port=587\n")).unwrap_err();
        assert!(e.contains("Port 465") && e.contains("Port=587") && !e.contains("Geheim"), "{e}");
        let e = cfg(&format!("{base}TLS=starttls\n")).unwrap_err();
        assert!(e.contains("Verschlüsselung tls") && e.contains("TLS=starttls"), "{e}");
        let e = cfg(&format!("{base}TLS=none\n")).unwrap_err();
        assert!(e.contains("unverschlüsselt nie"), "{e}");
        let e = cfg(&format!("{base}Port=abc\n")).unwrap_err();
        assert!(e.contains("keine Portnummer"), "{e}");
        let (_d, i) = ini(&format!("{base}IMAPPort=143\n"));
        let e = account_imap(&account("blacksmith"), &i).unwrap_err().to_string();
        assert!(e.contains("IMAP-Port 993") && e.contains("IMAPPort=143"), "{e}");
        let (_d, i) = ini(&format!("{base}IMAPTLS=starttls\n"));
        assert!(account_imap(&account("blacksmith"), &i).unwrap_err().to_string().contains("IMAPTLS=starttls"));
        let (_d, i) = ini(&format!("{base}IMAPPort=993\nIMAPTLS=ssl\n"));
        assert!(account_imap(&account("blacksmith"), &i).is_ok());
        // status: configured, never the password
        let (_d, i) = ini("[Mail.blacksmith]\nServer=mail.example.org\nPasswort=Konto-Geheim\n");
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
        let (_d, i) = ini(&format!("[Mail.blacksmith]\nServer=mail.example.org\nPasswortDatei={}\n", pw.display()));
        assert_eq!(Config::from_account(&account("blacksmith"), &i, true).unwrap().password.as_deref(), Some("aus-datei"));
        assert!(status_account(&account("blacksmith"), &i).configured);
        let (_d, i) = ini("[Mail.blacksmith]\nServer=mail.example.org\nPasswortDatei=/nonexistent/elager-pw\n");
        assert!(status_account(&account("blacksmith"), &i).fehler.unwrap().contains("nicht gefunden"));
        // an unreadable password file: refused when SMTP logs in, only the copy is skipped otherwise
        assert!(Config::from_account(&account("blacksmith"), &i, true).is_err());
        let mut nologin = account("blacksmith");
        nologin.smtp_benutzer = None;
        nologin.smtp_sicherheit = "none".into();
        let c = Config::from_account(&nologin, &i, true).unwrap();
        assert!(c.sent_copy.is_none() && c.password.is_none());
        // an own CA: must exist, used for SMTP and IMAP
        let ca = dir.path().join("ca.pem");
        std::fs::write(&ca, "-----BEGIN CERTIFICATE-----\n").unwrap();
        let (_d, i) = ini(&format!("[Mail.blacksmith]\nServer=mail.example.org\nPasswort=x\nCA={}\n", ca.display()));
        assert_eq!(Config::from_account(&account("blacksmith"), &i, true).unwrap().ca.as_deref(), Some(ca.as_path()));
        let (_d, i) = ini("[Mail.blacksmith]\nServer=mail.example.org\nPasswort=x\nCA=/nonexistent/ca.pem\n");
        let e = Config::from_account(&account("blacksmith"), &i, true).unwrap_err().to_string();
        assert!(e.contains("CA") && e.contains("nicht gefunden"), "{e}");
        // the ini lines shown to the administrator carry no value
        assert_eq!(
            account_ini_lines(&account("blacksmith"))[..7],
            ["[Mail.blacksmith]", "Server=mail.example.org", "Port=465", "TLS=tls", "IMAPPort=993", "IMAPTLS=tls", "Passwort="].map(String::from)
        );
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

    /// With a copy into Gesendet "BCC an mich" is left out (no duplicate in
    /// the inbox), other BCC stay; when the copy fails the own BCC is sent
    /// after all.
    #[tokio::test]
    async fn own_bcc_replaced_by_the_sent_copy() {
        let (mut cfg, stub) = Config::stub("Werkstatt <rechnung@example.org>", true);
        cfg.bcc = Some(Mailbox::new(None, cfg.sender.email.clone()));
        // an IMAP port nobody listens on: the copy fails
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        cfg.sent_copy = Some((crate::imap::Settings::new("127.0.0.1", Some(port), Security::None, "u", "pw".into()), "Sent".into()));
        let to_of = |e: &lettre::address::Envelope| e.to().iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let out = Outgoing {
            to: mailboxes("kunde@example.com").unwrap(),
            bcc: mailboxes("RECHNUNG@example.org, buchhaltung@example.com").unwrap(),
            subject: "Rechnung".into(),
            body: "x".into(),
            attachments: vec![],
        };
        let (_, copy) = send_message(&cfg, &out).await.unwrap();
        assert!(copy.is_none(), "filed (or failed) before the answer, nothing left in the background");
        // the copy failed before send_message returned: the BCC went out at once
        let msgs = stub.messages().await;
        assert_eq!(msgs.len(), 2);
        assert_eq!(to_of(&msgs[0].0), ["kunde@example.com", "buchhaltung@example.com"], "own BCC left out, others stay");
        assert_eq!(to_of(&msgs[1].0), ["RECHNUNG@example.org"], "sent after all, to the own address only");
        assert_eq!(msgs[1].1, msgs[0].1, "the same message");
        // the own address in To stays; without a copy into Gesendet nothing is left out
        let visible = Outgoing { to: mailboxes("rechnung@example.org").unwrap(), bcc: vec![cfg.bcc.clone().unwrap()], ..out.clone() };
        let (_, c) = send_message(&cfg, &visible).await.unwrap();
        drop(c);
        assert!(to_of(&stub.messages().await[2].0).contains(&"rechnung@example.org".to_string()), "in To: never left out");
        // the copy filed: only the one message, without the own BCC
        let (iport, h) = crate::imap::tests::fake().await;
        cfg.sent_copy = Some((crate::imap::Settings::new("127.0.0.1", Some(iport), Security::None, "u", "geheim pw".into()), "Sent".into()));
        let (_, copy) = send_message(&cfg, &out).await.unwrap();
        assert!(copy.is_none());
        let (seen, appended) = h.await.unwrap();
        assert_eq!(seen, ["LOGIN", "APPEND", "LOGOUT"], "filed before the answer");
        assert_eq!(String::from_utf8_lossy(&appended), stub.messages().await[3].1);
        assert_eq!(stub.messages().await.len(), 4, "no BCC");
        assert_eq!(to_of(&stub.messages().await[3].0), ["kunde@example.com", "buchhaltung@example.com"]);
        cfg.sent_copy = None;
        send_message(&cfg, &out).await.unwrap();
        assert_eq!(to_of(&stub.messages().await[4].0), ["kunde@example.com", "RECHNUNG@example.org", "buchhaltung@example.com"]);
    }

    /// A personal mailbox (v45): its BCC to the company's archive address
    /// always goes out, also when the copy into its own Gesendet is filed.
    #[tokio::test]
    async fn archive_bcc_is_never_left_out() {
        let (mut cfg, stub) = Config::stub("Anna Muster <anna@example.org>", true);
        cfg.bcc = Some(mailbox("rechnung@example.org").unwrap());
        cfg.bcc_archive = true;
        let (iport, h) = crate::imap::tests::fake().await;
        cfg.sent_copy = Some((crate::imap::Settings::new("127.0.0.1", Some(iport), Security::None, "u", "geheim pw".into()), "Sent".into()));
        let out = Outgoing { to: mailboxes("kunde@example.com").unwrap(), bcc: vec![cfg.bcc.clone().unwrap()], subject: "Rechnung".into(), body: "x".into(), attachments: vec![] };
        let (_, copy) = send_message(&cfg, &out).await.unwrap();
        let to: Vec<String> = stub.messages().await[0].0.to().iter().map(|a| a.to_string()).collect();
        assert_eq!(to, ["kunde@example.com", "rechnung@example.org"], "the archive copy goes out");
        // the copy into anna's Gesendet is filed in the background as usual
        copy.unwrap().spawn_for(vec![], "rechnung", 1);
        let (seen, _) = h.await.unwrap();
        assert!(seen.contains(&"APPEND".to_string()), "{seen:?}");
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
