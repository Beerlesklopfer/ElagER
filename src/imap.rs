// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! IMAP of the mail accounts (`domain::mail_accounts`), with `async-imap` on
//! tokio and TLS through rustls (ring, webpki roots), like SMTP in
//! `crate::mail`.
//!
//! * [`test`]: connect, TLS (or STARTTLS), LOGIN, LIST of all folders,
//!   LOGOUT; reports whether the configured folders (Gesendet, Eingang)
//!   exist and which special folders (Entwürfe, Papierkorb, Gesendet) are
//!   missing. Nothing is read or changed.
//! * [`append_sent`]: puts a copy of a sent message into the account's
//!   Gesendet folder (flag `\Seen`), when that folder is configured; a
//!   missing folder is created first ([`create_folder`]).
//! * Unencrypted IMAP is refused for accounts (the login sends the password);
//!   only the tests talk plain IMAP to a fake server in this process.
//! * The password never appears in messages or logs.
//!
//! The project folders (create, rename, copies, replies) are in
//! `crate::projectmail`; fetching incoming invoices comes later (0.5). The
//! mail app (`crate::mailapp`) reads and changes mailboxes with [`login`].

use crate::mail::Security;
use crate::mailapp::store::{FolderInfo, Special};
use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use serde::Serialize;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

/// Seconds for the whole exchange of a test or an append.
pub(crate) const TIMEOUT_SECS: u64 = 30;

/// Most folder names reported by a test.
const MAX_FOLDERS: usize = 500;

/// Where and as whom to log in (the password is private).
#[derive(Clone)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub user: String,
    password: String,
    /// own CA (PEM) trusted besides the webpki roots
    ca: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("imap::Settings").field("host", &self.host).field("port", &self.port).field("security", &self.security).field("user", &self.user).finish()
    }
}

impl Settings {
    pub fn new(host: &str, port: Option<u16>, security: Security, user: &str, password: String) -> Settings {
        let port = port.unwrap_or(match security {
            Security::Tls => 993,
            _ => 143,
        });
        Settings { host: host.to_string(), port, security, user: user.to_string(), password, ca: None }
    }

    /// The password, only to keep it out of error texts ([`clean`]).
    pub(crate) fn secret(&self) -> &str {
        &self.password
    }

    /// Trusts the CA in `ca` (PEM) besides the webpki roots.
    pub fn with_ca(mut self, ca: Option<std::path::PathBuf>) -> Settings {
        self.ca = ca;
        self
    }
}

/// Result of a connection test.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Tested {
    pub meldung: String,
    /// all folders the server listed
    pub ordner: Vec<String>,
    /// configured folders the server does not have
    pub fehlende: Vec<String>,
    /// special folders the server does not have (created when first needed)
    pub fehlende_sonderordner: Vec<String>,
}

pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug> Io for T {}

pub(crate) type Session = async_imap::Session<Box<dyn Io>>;

/// Error text without the password (servers may echo the command).
pub(crate) fn clean(e: impl std::fmt::Display, password: &str) -> String {
    let mut s: String = format!("{e:#}").replace(['\r', '\n'], " ").chars().take(500).collect();
    if !password.is_empty() {
        s = s.replace(password, "***");
    }
    s
}

async fn tls(host: &str, ca: Option<&std::path::Path>, tcp: tokio::net::TcpStream) -> Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>> {
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|_| anyhow!("Ungültiger Rechnername: {host}"))?;
    tokio_rustls::TlsConnector::from(crate::httpc::tls_config(ca)?).connect(name, tcp).await.with_context(|| format!("TLS mit {host} fehlgeschlagen"))
}

/// Reads the server's greeting.
async fn greet<T: Io>(client: &mut async_imap::Client<T>, s: &Settings) -> Result<()> {
    client
        .read_response()
        .await
        .map_err(|e| anyhow!("IMAP-Server {}:{}: {}", s.host, s.port, clean(e, &s.password)))?
        .ok_or_else(|| anyhow!("IMAP-Server {}:{} hat die Verbindung beendet", s.host, s.port))?;
    Ok(())
}

/// Connects, secures and logs in.
pub(crate) async fn login(s: &Settings) -> Result<Session> {
    let tcp = tokio::net::TcpStream::connect((s.host.as_str(), s.port)).await.with_context(|| format!("IMAP-Server {}:{} nicht erreichbar", s.host, s.port))?;
    let client: async_imap::Client<Box<dyn Io>> = match s.security {
        Security::StartTls => {
            // greeting and STARTTLS in plain text, then TLS on the same connection
            let mut plain = async_imap::Client::new(tcp);
            greet(&mut plain, s).await?;
            plain.run_command_and_check_ok("STARTTLS", None).await.map_err(|e| anyhow!("STARTTLS bei {}: {}", s.host, clean(e, &s.password)))?;
            async_imap::Client::new(Box::new(tls(&s.host, s.ca.as_deref(), plain.into_inner()).await?))
        }
        Security::Tls => {
            let mut c = async_imap::Client::new(Box::new(tls(&s.host, s.ca.as_deref(), tcp).await?) as Box<dyn Io>);
            greet(&mut c, s).await?;
            c
        }
        Security::None => {
            let mut c = async_imap::Client::new(Box::new(tcp) as Box<dyn Io>);
            greet(&mut c, s).await?;
            c
        }
    };
    client.login(&s.user, &s.password).await.map_err(|(e, _)| anyhow!("Anmeldung bei {}:{} fehlgeschlagen: {}", s.host, s.port, clean(e, &s.password)))
}

/// All folders with their attributes (at most `limit`).
pub(crate) async fn list_folders(session: &mut Session, password: &str, limit: usize) -> Result<Vec<FolderInfo>> {
    use async_imap::types::NameAttribute;
    let mut out = Vec::new();
    let mut names = session.list(Some(""), Some("*")).await.map_err(|e| anyhow!("Ordnerliste: {}", clean(e, password)))?;
    while let Some(n) = names.next().await {
        let n = n.map_err(|e| anyhow!("Ordnerliste: {}", clean(e, password)))?;
        let mut special = None;
        let mut noselect = false;
        for a in n.attributes() {
            match a {
                NameAttribute::NoSelect => noselect = true,
                NameAttribute::Sent => special = Some(Special::Sent),
                NameAttribute::Drafts => special = Some(Special::Drafts),
                NameAttribute::Trash => special = Some(Special::Trash),
                NameAttribute::Junk => special = Some(Special::Junk),
                NameAttribute::Archive => special = Some(Special::Archive),
                NameAttribute::All => special = Some(Special::All),
                NameAttribute::Flagged => special = Some(Special::Flagged),
                NameAttribute::Extension(x) if x.eq_ignore_ascii_case("\\NonExistent") => noselect = true,
                _ => {}
            }
        }
        if out.len() < limit {
            out.push(FolderInfo { name: n.name().to_string(), delimiter: n.delimiter().map(str::to_string), special, noselect, total: None, unseen: None });
        }
    }
    Ok(out)
}

/// An IMAP quoted string (the name was checked for line breaks).
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Creates folder `name` (wire name) – with the special-use attribute
/// `special_use` (e.g. `\Drafts`, RFC 6154 CREATE-SPECIAL-USE) when given –
/// and subscribes it; a refused SUBSCRIBE is only logged. Errors carry the
/// server's answer without the password.
pub(crate) async fn create_folder(session: &mut Session, name: &str, special_use: Option<&str>, password: &str) -> Result<()> {
    if name.is_empty() || name.len() > 1000 || name.chars().any(char::is_control) {
        bail!("Ungültiger Ordnername");
    }
    let shown = crate::imaputf7::display(name);
    let r = match special_use {
        Some(u) if u.starts_with('\\') && u[1..].chars().all(|c| c.is_ascii_alphabetic()) => session.run_command_and_check_ok(format!("CREATE {} (USE ({u}))", quote(name))).await,
        Some(_) => bail!("Ungültiges Sonderordner-Merkmal"),
        None => session.create(name).await,
    };
    r.map_err(|e| anyhow!("Ordner „{shown}“ anlegen: {}", clean(e, password)))?;
    if let Err(e) = session.subscribe(name).await {
        tracing::warn!("Ordner „{shown}“ angelegt, aber nicht abonniert: {}", clean(e, password));
    }
    tracing::info!("IMAP-Ordner „{shown}“ angelegt");
    Ok(())
}

/// Connection test: login and folder list; `wanted` are the configured
/// folders (label, name) that must exist.
/// A folder name as entered (Ordner Gesendet/Eingang) as the server names
/// it: names with non-ASCII characters in modified UTF-7; ASCII names as they
/// are (they may already be encoded, e.g. `Entw&APw-rfe`).
pub(crate) fn wire_name(folder: &str) -> String {
    match folder.is_ascii() {
        true => folder.to_string(),
        false => crate::imaputf7::encode(folder),
    }
}

pub async fn test(s: &Settings, wanted: &[(&str, &str)]) -> Result<Tested> {
    let run = async {
        let mut session = login(s).await?;
        let infos = list_folders(&mut session, &s.password, MAX_FOLDERS).await;
        let _ = session.logout().await;
        let infos = infos?;
        let list: Vec<String> = infos.iter().map(|f| f.name.clone()).collect();
        // the configured folder Gesendet stands for Sent
        let sent = wanted.iter().find(|(label, _)| *label == "Gesendet").map(|(_, n)| wire_name(n));
        let fehlende_sonderordner = crate::mailapp::service::missing_specials(&infos, sent.as_deref());
        let fehlende: Vec<String> = wanted
            .iter()
            .filter(|(_, name)| !list.iter().any(|f| *f == wire_name(name) || (f.eq_ignore_ascii_case("INBOX") && name.eq_ignore_ascii_case("INBOX"))))
            .map(|(label, name)| format!("{label} „{name}“"))
            .collect();
        let sec = match s.security {
            Security::Tls => "TLS",
            Security::StartTls => "STARTTLS",
            Security::None => "unverschlüsselt",
        };
        let mut meldung = format!("IMAP-Anmeldung bei {}:{} ({sec}) erfolgreich, {} Ordner", s.host, s.port, list.len());
        if !fehlende.is_empty() {
            meldung.push_str(&format!(" – nicht gefunden: {}", fehlende.join(", ")));
        }
        if !fehlende_sonderordner.is_empty() {
            meldung.push_str(&format!(" – Sonderordner fehlen: {} (ElagER legt sie beim ersten Bedarf an)", fehlende_sonderordner.join(", ")));
        }
        Ok(Tested { meldung, ordner: list, fehlende, fehlende_sonderordner })
    };
    match tokio::time::timeout(Duration::from_secs(TIMEOUT_SECS), run).await {
        // the whole error chain (TLS cause included), never the password
        Ok(r) => r.map_err(|e: anyhow::Error| anyhow!(clean(e, &s.password))),
        Err(_) => bail!("IMAP-Server {}:{} antwortet nicht (Zeitüberschreitung nach {TIMEOUT_SECS} s)", s.host, s.port),
    }
}

/// Puts `message` (RFC 5322, CRLF) into `folder` with flag `\Seen`. When
/// the server refuses because the folder is missing, it is created (with
/// `\Sent` where the server can set it and no other folder carries it) and
/// subscribed, then appended again; an existing folder is never touched.
pub async fn append_sent(s: &Settings, folder: &str, message: &[u8]) -> Result<()> {
    let run = async {
        let mut session = login(s).await?;
        let r = append_or_create(&mut session, &s.password, folder, message).await;
        let _ = session.logout().await;
        r
    };
    match tokio::time::timeout(Duration::from_secs(TIMEOUT_SECS), run).await {
        // the whole error chain (TLS cause included), never the password
        Ok(r) => r.map_err(|e: anyhow::Error| anyhow!(clean(e, &s.password))),
        Err(_) => bail!("IMAP-Server {}:{} antwortet nicht (Zeitüberschreitung nach {TIMEOUT_SECS} s)", s.host, s.port),
    }
}

async fn append_or_create(session: &mut Session, password: &str, folder: &str, message: &[u8]) -> Result<()> {
    let wire = wire_name(folder);
    let Err(first) = session.append(&wire, Some("(\\Seen)"), None, message).await else { return Ok(()) };
    let first = clean(first, password);
    let list = list_folders(session, password, 5000).await?;
    if list.iter().any(|f| f.name == wire) {
        bail!("Ablage in „{folder}“ fehlgeschlagen: {first}");
    }
    let caps = session.capabilities().await.map_err(|e| anyhow!("CAPABILITY: {}", clean(e, password)))?;
    let mark = (caps.has_str("CREATE-SPECIAL-USE") && !list.iter().any(|f| f.special == Some(Special::Sent))).then_some("\\Sent");
    create_folder(session, &wire, mark, password).await.map_err(|e| anyhow!("Ordner Gesendet „{folder}“ fehlt und ließ sich nicht anlegen – {e:#}"))?;
    session.append(&wire, Some("(\\Seen)"), None, message).await.map_err(|e| anyhow!("Ablage in „{folder}“ fehlgeschlagen: {}", clean(e, password)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    /// A minimal IMAP server in this process (plain, no TLS): greeting,
    /// LOGIN (user `u`, password `geheim pw`), LIST, APPEND, LOGOUT. Returns
    /// the port and the commands it saw (and appended bytes).
    pub(crate) async fn fake() -> (u16, tokio::task::JoinHandle<(Vec<String>, Vec<u8>)>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (sock, _) = l.accept().await.unwrap();
            let (r, mut w) = sock.into_split();
            let mut r = BufReader::new(r);
            w.write_all(b"* OK fake IMAP ready\r\n").await.unwrap();
            let (mut seen, mut appended) = (Vec::new(), Vec::new());
            let mut known: Vec<String> = ["INBOX", "Sent", "Archiv/2026"].map(String::from).to_vec();
            let mut line = String::new();
            while r.read_line(&mut line).await.unwrap() > 0 {
                let l = line.trim_end().to_string();
                line.clear();
                let (tag, rest) = l.split_once(' ').unwrap_or((&l, ""));
                let cmd = rest.split(' ').next().unwrap_or("").to_ascii_uppercase();
                seen.push(cmd.clone());
                match cmd.as_str() {
                    "LOGIN" if rest == "LOGIN \"u\" \"geheim pw\"" => w.write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes()).await.unwrap(),
                    "LOGIN" => w.write_all(format!("{tag} NO [AUTHENTICATIONFAILED] Invalid credentials\r\n").as_bytes()).await.unwrap(),
                    "LIST" => {
                        for f in &known {
                            w.write_all(format!("* LIST (\\HasNoChildren) \"/\" \"{f}\"\r\n").as_bytes()).await.unwrap();
                        }
                        w.write_all(format!("{tag} OK LIST completed\r\n").as_bytes()).await.unwrap();
                    }
                    "APPEND" => {
                        let n: usize = rest.rsplit('{').next().unwrap().trim_end_matches('}').parse().unwrap();
                        w.write_all(b"+ Ready for literal data\r\n").await.unwrap();
                        let mut buf = vec![0u8; n + 2];
                        r.read_exact(&mut buf).await.unwrap();
                        let name = rest.split('"').nth(1).unwrap_or("").to_string();
                        match known.contains(&name) {
                            true => {
                                appended = buf[..n].to_vec();
                                w.write_all(format!("{tag} OK APPEND completed\r\n").as_bytes()).await.unwrap();
                            }
                            false => w.write_all(format!("{tag} NO [TRYCREATE] Mailbox doesn't exist\r\n").as_bytes()).await.unwrap(),
                        }
                    }
                    "CAPABILITY" => w.write_all(format!("* CAPABILITY IMAP4rev1 CREATE-SPECIAL-USE\r\n{tag} OK done\r\n").as_bytes()).await.unwrap(),
                    "CREATE" => {
                        let name = rest.split('"').nth(1).unwrap_or("").to_string();
                        seen.push(rest.to_string());
                        known.push(name);
                        w.write_all(format!("{tag} OK CREATE completed\r\n").as_bytes()).await.unwrap();
                    }
                    "SUBSCRIBE" => w.write_all(format!("{tag} OK SUBSCRIBE completed\r\n").as_bytes()).await.unwrap(),
                    "LOGOUT" => {
                        w.write_all(format!("* BYE\r\n{tag} OK LOGOUT completed\r\n").as_bytes()).await.unwrap();
                        break;
                    }
                    _ => w.write_all(format!("{tag} BAD unknown\r\n").as_bytes()).await.unwrap(),
                }
            }
            (seen, appended)
        });
        (port, h)
    }

    #[tokio::test]
    async fn login_and_list_against_fake_server() {
        let (port, h) = fake().await;
        let s = Settings::new("127.0.0.1", Some(port), Security::None, "u", "geheim pw".into());
        let t = test(&s, &[("Gesendet", "Sent"), ("Eingang", "Rechnungen")]).await.unwrap();
        assert_eq!(t.ordner, ["INBOX", "Sent", "Archiv/2026"]);
        assert_eq!(t.fehlende, ["Eingang „Rechnungen“"]);
        // Sent is the configured Gesendet; Drafts and Trash are missing
        assert_eq!(t.fehlende_sonderordner, ["Entwürfe", "Papierkorb"]);
        assert!(t.meldung.contains("Sonderordner fehlen: Entwürfe, Papierkorb (ElagER legt sie beim ersten Bedarf an)"), "{}", t.meldung);
        assert!(t.meldung.contains("erfolgreich") && t.meldung.contains("3 Ordner") && !t.meldung.contains("geheim"), "{}", t.meldung);
        let (seen, _) = h.await.unwrap();
        assert_eq!(seen, ["LOGIN", "LIST", "LOGOUT"]);
        assert!(!format!("{s:?}").contains("geheim"));
    }

    #[tokio::test]
    async fn wrong_password_is_reported_without_it() {
        let (port, h) = fake().await;
        let s = Settings::new("127.0.0.1", Some(port), Security::None, "u", "falsch-123".into());
        let e = test(&s, &[]).await.unwrap_err().to_string();
        assert!(e.contains("Anmeldung") && !e.contains("falsch-123"), "{e}");
        h.abort();
    }

    #[tokio::test]
    async fn append_to_sent_folder() {
        let (port, h) = fake().await;
        let s = Settings::new("127.0.0.1", Some(port), Security::None, "u", "geheim pw".into());
        let msg = b"From: a@example.org\r\nSubject: x\r\n\r\nHallo\r\n";
        append_sent(&s, "Sent", msg).await.unwrap();
        let (seen, appended) = h.await.unwrap();
        assert_eq!(seen, ["LOGIN", "APPEND", "LOGOUT"]);
        assert_eq!(appended, msg);
    }

    /// The configured folder Gesendet is missing: created (marked \Sent,
    /// subscribed), then the copy is appended.
    #[tokio::test]
    async fn append_creates_a_missing_sent_folder() {
        let (port, h) = fake().await;
        let s = Settings::new("127.0.0.1", Some(port), Security::None, "u", "geheim pw".into());
        let msg = b"From: a@example.org\r\nSubject: x\r\n\r\nHallo\r\n";
        append_sent(&s, "Gesendet", msg).await.unwrap();
        let (seen, appended) = h.await.unwrap();
        assert_eq!(seen, ["LOGIN", "APPEND", "LIST", "CAPABILITY", "CREATE", "CREATE \"Gesendet\" (USE (\\Sent))", "SUBSCRIBE", "APPEND", "LOGOUT"]);
        assert_eq!(appended, msg);
    }

    #[test]
    fn folder_names_on_the_wire() {
        assert_eq!(wire_name("Sent"), "Sent");
        assert_eq!(wire_name("Entw&APw-rfe"), "Entw&APw-rfe", "ASCII (maybe encoded already) as is");
        assert_eq!(wire_name("Gesendete Elemente – ä"), "Gesendete Elemente &IBM- &AOQ-");
    }

    #[test]
    fn default_ports() {
        assert_eq!(Settings::new("h", None, Security::Tls, "u", String::new()).port, 993);
        assert_eq!(Settings::new("h", None, Security::StartTls, "u", String::new()).port, 143);
    }
}
