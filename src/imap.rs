// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! IMAP of the mail accounts (`domain::mail_accounts`), with `async-imap` on
//! tokio and TLS through rustls (ring, webpki roots), like SMTP in
//! `crate::mail`.
//!
//! * [`test`]: connect, TLS (or STARTTLS), LOGIN, LIST of all folders,
//!   LOGOUT; reports whether the configured folders (Gesendet, Eingang)
//!   exist. Nothing is read or changed.
//! * [`append_sent`]: puts a copy of a sent message into the account's
//!   Gesendet folder (flag `\Seen`), when that folder is configured.
//! * Unencrypted IMAP is refused for accounts (the login sends the password);
//!   only the tests talk plain IMAP to a fake server in this process.
//! * The password never appears in messages or logs.
//!
//! The project folders (create, rename, copies, replies) are in
//! `crate::projectmail`; fetching incoming invoices comes later (0.5). The
//! mail app (`crate::mailapp`) reads and changes mailboxes with [`login`].

use crate::mail::Security;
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

/// Lists all folders (at most [`MAX_FOLDERS`]).
async fn folders(session: &mut Session, password: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut names = session.list(Some(""), Some("*")).await.map_err(|e| anyhow!("Ordnerliste: {}", clean(e, password)))?;
    while let Some(n) = names.next().await {
        let n = n.map_err(|e| anyhow!("Ordnerliste: {}", clean(e, password)))?;
        if out.len() < MAX_FOLDERS {
            out.push(n.name().to_string());
        }
    }
    Ok(out)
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
        let list = folders(&mut session, &s.password).await;
        let _ = session.logout().await;
        let list = list?;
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
        Ok(Tested { meldung, ordner: list, fehlende })
    };
    match tokio::time::timeout(Duration::from_secs(TIMEOUT_SECS), run).await {
        // the whole error chain (TLS cause included), never the password
        Ok(r) => r.map_err(|e: anyhow::Error| anyhow!(clean(e, &s.password))),
        Err(_) => bail!("IMAP-Server {}:{} antwortet nicht (Zeitüberschreitung nach {TIMEOUT_SECS} s)", s.host, s.port),
    }
}

/// Puts `message` (RFC 5322, CRLF) into `folder` with flag `\Seen`.
pub async fn append_sent(s: &Settings, folder: &str, message: &[u8]) -> Result<()> {
    let run = async {
        let mut session = login(s).await?;
        let r = session.append(wire_name(folder), Some("(\\Seen)"), None, message).await.map_err(|e| anyhow!("Ablage in „{folder}“ fehlgeschlagen: {}", clean(e, &s.password)));
        let _ = session.logout().await;
        r
    };
    match tokio::time::timeout(Duration::from_secs(TIMEOUT_SECS), run).await {
        // the whole error chain (TLS cause included), never the password
        Ok(r) => r.map_err(|e: anyhow::Error| anyhow!(clean(e, &s.password))),
        Err(_) => bail!("IMAP-Server {}:{} antwortet nicht (Zeitüberschreitung nach {TIMEOUT_SECS} s)", s.host, s.port),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    /// A minimal IMAP server in this process (plain, no TLS): greeting,
    /// LOGIN (user `u`, password `geheim pw`), LIST, APPEND, LOGOUT. Returns
    /// the port and the commands it saw (and appended bytes).
    async fn fake() -> (u16, tokio::task::JoinHandle<(Vec<String>, Vec<u8>)>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (sock, _) = l.accept().await.unwrap();
            let (r, mut w) = sock.into_split();
            let mut r = BufReader::new(r);
            w.write_all(b"* OK fake IMAP ready\r\n").await.unwrap();
            let (mut seen, mut appended) = (Vec::new(), Vec::new());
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
                        for f in ["INBOX", "Sent", "Archiv/2026"] {
                            w.write_all(format!("* LIST (\\HasNoChildren) \"/\" \"{f}\"\r\n").as_bytes()).await.unwrap();
                        }
                        w.write_all(format!("{tag} OK LIST completed\r\n").as_bytes()).await.unwrap();
                    }
                    "APPEND" => {
                        let n: usize = rest.rsplit('{').next().unwrap().trim_end_matches('}').parse().unwrap();
                        w.write_all(b"+ Ready for literal data\r\n").await.unwrap();
                        let mut buf = vec![0u8; n + 2];
                        r.read_exact(&mut buf).await.unwrap();
                        appended = buf[..n].to_vec();
                        w.write_all(format!("{tag} OK APPEND completed\r\n").as_bytes()).await.unwrap();
                    }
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
