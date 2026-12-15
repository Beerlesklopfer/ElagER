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
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "starttls" => Ok(Security::StartTls),
            "tls" | "ssl" | "smtps" => Ok(Security::Tls),
            "none" | "keine" | "aus" => Ok(Security::None),
            o => bail!("[Mail] Sicherheit „{o}“ unbekannt: starttls, tls oder none"),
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
        let password = match (ini.get(SECTION, "Passwort").filter(|p| !p.is_empty()), value(ini, "PasswortDatei")) {
            (Some(p), _) => Some(p),
            (None, Some(file)) if !read_secret => match std::path::Path::new(&file).is_file() {
                true => Some(String::new()),
                false => bail!("[Mail] PasswortDatei {file} nicht gefunden"),
            },
            (None, Some(file)) => {
                let raw = std::fs::read_to_string(&file).map_err(|e| anyhow!("[Mail] PasswortDatei {file} nicht lesbar: {}", e.kind()))?;
                Some(raw.trim_end_matches(['\r', '\n']).to_string()).filter(|p| !p.is_empty())
            }
            (None, None) => None,
        };
        if password.is_some() && user.is_none() {
            bail!("[Mail] Passwort ohne Benutzer: Benutzer eintragen");
        }
        if user.is_some() && password.is_none() {
            bail!("[Mail] Benutzer ohne Passwort: Passwort oder PasswortDatei eintragen");
        }
        if security == Security::None && user.is_some() {
            bail!("[Mail] Anmeldung nur verschlüsselt: Sicherheit starttls oder tls wählen (sonst ginge das Passwort im Klartext)");
        }
        Ok(Config { server, port, security, user, password, sender, reply_to, relay, via: Via::Smtp })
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
        Ok(c) => Status { configured: true, relay: c.relay, absender: Some(c.sender.to_string()), fehler: None },
        Err(e) => Status { configured: false, relay: value(ini, "Server").is_none(), absender: value(ini, "Absender"), fehler: Some(e.to_string()) },
    }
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

/// Sends `out`; returns the Message-ID.
pub async fn send(cfg: &Config, out: &Outgoing) -> Result<String> {
    let built = build(cfg, out)?;
    match &cfg.via {
        #[cfg(test)]
        Via::Stub(t) => t.send(built.message).await.map_err(|e| anyhow!("Versand fehlgeschlagen: {e}"))?,
        Via::Smtp => {
            let t = cfg.transport()?;
            t.send(built.message).await.map(|_| ()).map_err(|e| anyhow!("Versand über {}:{} fehlgeschlagen: {}", cfg.server, cfg.port, clean(&e.to_string())))?
        }
    };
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
