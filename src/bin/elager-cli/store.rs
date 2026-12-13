// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The local session (like a Kerberos ticket cache).
//!
//! Only the session secret the server handed out is kept, never the password.
//! The secret goes into the key store of the system when one answers, else
//! into the session file (mode 0600, in `$XDG_RUNTIME_DIR/elager-cli/`;
//! Windows: owner-only ACL). The session file always holds what is no secret:
//! server, user, end of the session. `ELAGER_CLI_STORE=file` never uses the
//! key store.
//!
//! - **Linux:** Secret Service through `secret-tool` (package libsecret-tools),
//!   the secret on its stdin.
//! - **macOS:** the login keychain through `/usr/bin/security`, generic
//!   password of service `elager-cli`. The secret never appears in an argument
//!   list (which `ps` shows every user): it is written as an
//!   `add-generic-password … -w <secret>` command line to the stdin of
//!   `security -i` (interactive mode). The item is created by `security`, so
//!   reading it back later needs no confirmation dialog, also after an update
//!   of elager-cli (an unsigned binary would be asked about again each time).
//! - **Windows:** the Credential Manager (generic credential
//!   `elager-cli:<server>|<user>`, persisted on this machine only, never
//!   roaming), through the Win32 API (`CredWriteW`/`CredReadW`/`CredDeleteW`).

use crate::paths::{private_dir, Paths};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the secret of a session lies.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    File,
    Keyring,
}

/// A session as the client keeps it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Session {
    pub server: String,
    pub user: String,
    #[serde(default)]
    pub rolle: Option<String>,
    /// workstation label sent with the login
    pub client: String,
    /// end of the session (UTC, RFC 3339)
    pub expires_at: String,
    /// renewable up to (UTC, RFC 3339)
    pub renew_until: String,
    /// lifetime the server granted at the last login or renewal (seconds)
    pub lifetime_s: u64,
    pub backend: Backend,
    /// the secret, only with [`Backend::File`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

pub fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

impl Session {
    /// Time left (zero when over or unreadable).
    pub fn left(&self) -> Duration {
        parse_time(&self.expires_at).and_then(|t| (t - Utc::now()).to_std().ok()).unwrap_or_default()
    }
    pub fn valid(&self) -> bool {
        !self.left().is_zero()
    }
    /// A renewal would extend the session (valid, and its renewal limit lies beyond its end).
    pub fn renewable(&self) -> bool {
        let (Some(end), Some(limit)) = (parse_time(&self.expires_at), parse_time(&self.renew_until)) else { return false };
        self.valid() && limit > end + chrono::Duration::seconds(60)
    }
    /// The same session as `o` (same login): server, user, workstation, end
    /// times and – in the file – the secret.
    pub fn same_as(&self, o: &Session) -> bool {
        self.server == o.server
            && self.user == o.user
            && self.client == o.client
            && self.expires_at == o.expires_at
            && self.renew_until == o.renew_until
            && self.backend == o.backend
            && (self.backend != Backend::File || self.token == o.token)
    }
    /// Time to renew: less than half the lifetime left (at most 2 h before the end).
    pub fn renew_due(&self) -> bool {
        let threshold = Duration::from_secs((self.lifetime_s / 2).clamp(60, 2 * 3600));
        self.renewable() && self.left() < threshold
    }
}

type Stamp = (std::time::SystemTime, u64);

/// The session and secret the daemon keeps between two looks.
#[derive(Clone, Debug)]
pub struct Cached {
    stamp: Stamp,
    session: Session,
    secret: String,
}

/// A key store for the secret (Secret Service, a mock in tests).
pub trait Secrets: Send + Sync {
    fn put(&self, s: &Session, secret: &str) -> Result<()>;
    fn get(&self, s: &Session) -> Result<Option<String>>;
    fn delete(&self, s: &Session) -> Result<()>;
}

/// The Secret Service through `secret-tool` (libsecret-tools): no D-Bus code in
/// this program, and a locked or missing key store simply fails (then the file is used).
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub struct SecretTool {
    program: PathBuf,
}

const SECRET_TOOL_LIMIT: Duration = Duration::from_secs(10);

#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
impl SecretTool {
    /// `secret-tool` on PATH and a session bus to reach the key store.
    pub fn find() -> Option<SecretTool> {
        let bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
            || std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|d| Path::new(&d).join("bus").exists());
        if !bus {
            return None;
        }
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|d| d.join("secret-tool")).find(|p| p.is_file()).map(|program| SecretTool { program })
    }

    fn attrs(s: &Session) -> [String; 6] {
        ["service".into(), "elager-cli".into(), "server".into(), s.server.clone(), "user".into(), s.user.to_lowercase()]
    }

    /// Runs secret-tool with `input` on stdin, bounded in time.
    fn run(&self, args: &[String], input: Option<&str>) -> Result<std::process::Output> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new(&self.program)
            .args(args)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("secret-tool nicht startbar")?;
        if let (Some(i), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(i.as_bytes())?;
        }
        let until = std::time::Instant::now() + SECRET_TOOL_LIMIT;
        loop {
            if child.try_wait()?.is_some() {
                return Ok(child.wait_with_output()?);
            }
            if std::time::Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("Schlüsselbund antwortet nicht (gesperrt?)");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Secrets for SecretTool {
    fn put(&self, s: &Session, secret: &str) -> Result<()> {
        let mut args = vec!["store".to_string(), format!("--label=ElageR-Sitzung {}@{}", s.user, s.server)];
        args.extend(Self::attrs(s));
        let o = self.run(&args, Some(secret))?;
        if !o.status.success() {
            anyhow::bail!("Schlüsselbund: {}", String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(())
    }
    fn get(&self, s: &Session) -> Result<Option<String>> {
        let mut args = vec!["lookup".to_string()];
        args.extend(Self::attrs(s));
        let o = self.run(&args, None)?;
        let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
        Ok((o.status.success() && !v.is_empty()).then_some(v))
    }
    fn delete(&self, s: &Session) -> Result<()> {
        let mut args = vec!["clear".to_string()];
        args.extend(Self::attrs(s));
        self.run(&args, None)?;
        Ok(())
    }
}

/// The key-store name of a session: `<server>|<user in lower case>`.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn account(s: &Session) -> String {
    format!("{}|{}", s.server, s.user.to_lowercase())
}

/// The secrets the server hands out: hex. Anything else is not put into a
/// command line of `security -i` (no quoting needed, nothing to inject).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn plain_secret(secret: &str) -> bool {
    !secret.is_empty() && secret.len() <= 512 && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `text` with everything outside `[A-Za-z0-9._:/|@-]` percent-encoded – a
/// single word for the command line of `security -i`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn keychain_word(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b".:/|@-_".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The macOS keychain through `/usr/bin/security` (see the module documentation).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct Keychain {
    program: PathBuf,
    /// service name of the items (`elager-cli`; tests use their own)
    service: String,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Keychain {
    pub fn find(service: &str) -> Option<Keychain> {
        let program = PathBuf::from("/usr/bin/security");
        program.is_file().then(|| Keychain { program, service: service.to_string() })
    }

    fn run(&self, args: &[&str], input: Option<&str>) -> Result<std::process::Output> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new(&self.program)
            .args(args)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("security nicht startbar")?;
        if let (Some(i), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(i.as_bytes())?;
            // stdin closes here: `security -i` ends after the last line
        }
        let until = std::time::Instant::now() + SECRET_TOOL_LIMIT;
        loop {
            if child.try_wait()?.is_some() {
                return Ok(child.wait_with_output()?);
            }
            if std::time::Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("Schlüsselbund antwortet nicht (gesperrt?)");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn put_raw(&self, account: &str, secret: &str) -> Result<()> {
        if !plain_secret(secret) {
            anyhow::bail!("Geheimnis hat unerwartete Zeichen");
        }
        // -U: replace an existing item; the secret only on stdin
        let line = format!("add-generic-password -U -s {} -a {} -l {} -w {secret}\n", keychain_word(&self.service), keychain_word(account), keychain_word(&format!("ElageR-Sitzung:{account}")));
        let o = self.run(&["-i"], Some(&line))?;
        // interactive mode does not always fail with its commands: read back
        match self.get_raw(account)? {
            Some(v) if v == secret => Ok(()),
            _ => anyhow::bail!("Schlüsselbund: {}", String::from_utf8_lossy(&o.stderr).trim()),
        }
    }

    fn get_raw(&self, account: &str) -> Result<Option<String>> {
        let (svc, acc) = (keychain_word(&self.service), keychain_word(account));
        let o = self.run(&["find-generic-password", "-s", &svc, "-a", &acc, "-w"], None)?;
        let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
        Ok((o.status.success() && !v.is_empty()).then_some(v))
    }

    fn delete_raw(&self, account: &str) -> Result<()> {
        let (svc, acc) = (keychain_word(&self.service), keychain_word(account));
        self.run(&["delete-generic-password", "-s", &svc, "-a", &acc], None)?;
        Ok(())
    }
}

impl Secrets for Keychain {
    fn put(&self, s: &Session, secret: &str) -> Result<()> {
        self.put_raw(&account(s), secret)
    }
    fn get(&self, s: &Session) -> Result<Option<String>> {
        self.get_raw(&account(s))
    }
    fn delete(&self, s: &Session) -> Result<()> {
        self.delete_raw(&account(s))
    }
}

/// The Windows Credential Manager (see the module documentation).
#[cfg(windows)]
pub struct WinCred {
    /// prefix of the credential names (`elager-cli`; tests use their own)
    service: String,
}

#[cfg(windows)]
impl WinCred {
    pub fn new(service: &str) -> WinCred {
        WinCred { service: service.to_string() }
    }
    fn target(&self, s: &Session) -> String {
        format!("{}:{}", self.service, account(s))
    }
}

#[cfg(windows)]
impl Secrets for WinCred {
    fn put(&self, s: &Session, secret: &str) -> Result<()> {
        crate::win::cred_write(&self.target(s), &s.user, secret.as_bytes())
    }
    fn get(&self, s: &Session) -> Result<Option<String>> {
        Ok(crate::win::cred_read(&self.target(s))?.map(|b| String::from_utf8_lossy(&b).into_owned()).filter(|v| !v.is_empty()))
    }
    fn delete(&self, s: &Session) -> Result<()> {
        crate::win::cred_delete(&self.target(s))
    }
}

/// The key store of this system (None: none answers here).
fn system_secrets() -> Option<Box<dyn Secrets>> {
    #[cfg(windows)]
    return Some(Box::new(WinCred::new("elager-cli")));
    #[cfg(target_os = "macos")]
    return Keychain::find("elager-cli").map(|k| Box::new(k) as Box<dyn Secrets>);
    #[cfg(not(any(windows, target_os = "macos")))]
    return SecretTool::find().map(|s| Box::new(s) as Box<dyn Secrets>);
}

/// Last server and user (defaults of the next login; no secret).
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Last {
    pub server: Option<String>,
    pub user: Option<String>,
}

pub struct Store {
    paths: Paths,
    secrets: Option<Box<dyn Secrets>>,
}

/// Writes `bytes` to `path` through a temporary file created with mode 0600.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let dir = path.parent().context("Pfad ohne Ordner")?;
    private_dir(dir)?;
    let tmp = dir.join(format!(".{}.{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("x"), std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp).with_context(|| format!("{} nicht anlegbar", tmp.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path).with_context(|| format!("{} nicht schreibbar", path.display()))?;
    Ok(())
}

impl Store {
    /// The store of this user: key store unless `ELAGER_CLI_STORE=file`.
    pub fn open(paths: &Paths) -> Store {
        let file_only = std::env::var("ELAGER_CLI_STORE").is_ok_and(|v| v.eq_ignore_ascii_case("file"));
        let secrets: Option<Box<dyn Secrets>> = if file_only { None } else { system_secrets() };
        Store { paths: paths.clone(), secrets }
    }

    /// A store with the given key store (None: file only); tests.
    #[cfg(test)]
    pub fn with(paths: &Paths, secrets: Option<Box<dyn Secrets>>) -> Store {
        Store { paths: paths.clone(), secrets }
    }

    pub fn session_file(&self) -> PathBuf {
        self.paths.session_file()
    }

    /// Keeps `s` with `secret`: in the key store when it takes it, else in the file.
    /// Returns where the secret went.
    pub fn save(&self, s: &Session, secret: &str) -> Result<Backend> {
        let mut meta = s.clone();
        meta.token = None;
        meta.backend = Backend::File;
        if let Some(k) = &self.secrets {
            match k.put(s, secret) {
                Ok(()) => meta.backend = Backend::Keyring,
                Err(e) => eprintln!("Hinweis: Schlüsselbund nicht nutzbar ({e:#}) – Sitzung in {} (nur für diesen Benutzer lesbar)", self.session_file().display()),
            }
        }
        if meta.backend == Backend::File {
            meta.token = Some(secret.to_string());
        }
        write_private(&self.session_file(), serde_json::to_string_pretty(&meta)?.as_bytes())?;
        Ok(meta.backend)
    }

    /// The session without its secret (None: not logged in).
    pub fn meta(&self) -> Option<Session> {
        let b = std::fs::read(self.session_file()).ok()?;
        serde_json::from_slice(&b).ok()
    }

    /// The session and its secret; None when there is none or the secret is gone.
    pub fn load(&self) -> Option<(Session, String)> {
        let s = self.meta()?;
        let secret = match s.backend {
            Backend::File => s.token.clone(),
            Backend::Keyring => self.secrets.as_ref().and_then(|k| k.get(&s).ok().flatten()),
        }?;
        Some((s, secret))
    }

    /// Takes the times of a renewal of `renewed` over (the secret stays where it
    /// is) – only while the file still holds that session: a login or logout
    /// meanwhile wins. Ok(false): the session changed, nothing written.
    pub fn update_times(&self, renewed: &Session, expires_at: &str, renew_until: &str, lifetime_s: u64) -> Result<bool> {
        let Some(mut s) = self.meta() else { return Ok(false) };
        if !s.same_as(renewed) {
            return Ok(false);
        }
        s.expires_at = expires_at.into();
        s.renew_until = renew_until.into();
        s.lifetime_s = lifetime_s;
        write_private(&self.session_file(), serde_json::to_string_pretty(&s)?.as_bytes())?;
        Ok(true)
    }

    /// Modification time and file number of the session file (None: no
    /// session). Every write replaces the file, so the number changes even
    /// within one tick of the file system clock. Windows has no inode number
    /// in std: there a hash of the (small) file's content stands in, so two
    /// writes within one tick of the clock are told apart all the same.
    fn stamp(&self) -> Option<Stamp> {
        let m = std::fs::metadata(self.session_file()).ok()?;
        #[cfg(unix)]
        let ino = std::os::unix::fs::MetadataExt::ino(&m);
        #[cfg(not(unix))]
        let ino = {
            use sha2::Digest;
            let bytes = std::fs::read(self.session_file()).ok()?;
            let h = sha2::Sha256::digest(&bytes);
            u64::from_le_bytes(h[..8].try_into().ok()?)
        };
        Some((m.modified().ok()?, ino))
    }

    /// Like [`Store::load`], but asks the key store only when the session file
    /// changed since the last call or `force` is set (the daemon looks every
    /// minute; `secret-tool` is a process each time).
    pub fn load_cached(&self, cache: &mut Option<Cached>, force: bool) -> Option<(Session, String)> {
        let Some(stamp) = self.stamp() else {
            *cache = None;
            return None;
        };
        if let Some(c) = cache.as_ref().filter(|c| !force && c.stamp == stamp) {
            return Some((c.session.clone(), c.secret.clone()));
        }
        let loaded = self.load();
        *cache = loaded.as_ref().map(|(s, t)| Cached { stamp, session: s.clone(), secret: t.clone() });
        loaded
    }

    /// After the daemon itself rewrote the file (renewal): the cache follows
    /// without asking the key store again. (A login at that very moment sends
    /// the daemon a refresh, which reloads with `force`.)
    pub fn recache(&self, cache: &mut Option<Cached>) {
        match (cache.as_mut(), self.stamp(), self.meta()) {
            (Some(c), Some(stamp), Some(meta)) => {
                c.stamp = stamp;
                if meta.backend == Backend::File {
                    if let Some(t) = &meta.token {
                        c.secret = t.clone();
                    }
                }
                c.session = meta;
            }
            _ => *cache = None,
        }
    }

    /// Removes the session here (secret and file).
    pub fn clear(&self) -> Result<()> {
        if let Some(s) = self.meta() {
            if s.backend == Backend::Keyring {
                if let Some(k) = &self.secrets {
                    if let Err(e) = k.delete(&s) {
                        eprintln!("Hinweis: Eintrag im Schlüsselbund nicht gelöscht: {e:#}");
                    }
                }
            }
        }
        match std::fs::remove_file(self.session_file()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn last(&self) -> Last {
        std::fs::read(self.paths.last_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn set_last(&self, l: &Last) -> Result<()> {
        write_private(&self.paths.last_file(), serde_json::to_string_pretty(l)?.as_bytes())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// A key store in memory (never the user's real one).
    #[derive(Clone, Default)]
    pub struct Mem {
        pub map: Arc<Mutex<HashMap<String, String>>>,
        pub fail: bool,
        /// number of lookups
        pub gets: Arc<std::sync::atomic::AtomicUsize>,
    }

    fn key(s: &Session) -> String {
        format!("{}|{}", s.server, s.user)
    }

    impl Secrets for Mem {
        fn put(&self, s: &Session, secret: &str) -> Result<()> {
            if self.fail {
                anyhow::bail!("gesperrt");
            }
            self.map.lock().unwrap().insert(key(s), secret.into());
            Ok(())
        }
        fn get(&self, s: &Session) -> Result<Option<String>> {
            self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.map.lock().unwrap().get(&key(s)).cloned())
        }
        fn delete(&self, s: &Session) -> Result<()> {
            self.map.lock().unwrap().remove(&key(s));
            Ok(())
        }
    }

    pub fn session(left_s: i64, lifetime_s: u64) -> Session {
        let t = |s: i64| (Utc::now() + chrono::Duration::seconds(s)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        Session {
            server: "https://e.lan".into(),
            user: "Anna".into(),
            rolle: Some("admin".into()),
            client: "PC-A".into(),
            expires_at: t(left_s),
            renew_until: t(7 * 24 * 3600),
            lifetime_s,
            backend: Backend::File,
            token: None,
        }
    }

    #[test]
    fn file_store_keeps_the_secret_private() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        let st = Store::with(&p, None);
        assert!(st.load().is_none());
        assert_eq!(st.save(&session(3600, 36000), "geheim").unwrap(), Backend::File);
        let (s, t) = st.load().unwrap();
        assert_eq!((s.user.as_str(), t.as_str()), ("Anna", "geheim"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(p.session_file()).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&p.run_dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert!(st.update_times(&s, "2030-01-01T00:00:00Z", "2030-01-02T00:00:00Z", 60).unwrap());
        let (s2, t) = st.load().unwrap();
        assert_eq!((s2.expires_at.as_str(), s2.lifetime_s, t.as_str()), ("2030-01-01T00:00:00Z", 60, "geheim"));
        // a renewal of a session that was replaced meanwhile (new login) writes nothing
        let mut newer = session(7200, 36000);
        newer.renew_until = "2031-01-01T00:00:00Z".into();
        st.save(&newer, "neu").unwrap();
        assert!(!st.update_times(&s2, "2030-06-01T00:00:00Z", "2030-06-02T00:00:00Z", 60).unwrap());
        let (s3, t) = st.load().unwrap();
        assert_eq!((s3.renew_until.as_str(), t.as_str()), ("2031-01-01T00:00:00Z", "neu"));
        st.clear().unwrap();
        assert!(st.load().is_none() && !p.session_file().exists());
        st.clear().unwrap();
        // last server and user survive a logout
        st.set_last(&Last { server: Some("https://e.lan".into()), user: Some("Anna".into()) }).unwrap();
        assert_eq!(st.last().user.as_deref(), Some("Anna"));
    }

    #[test]
    fn keyring_store_keeps_only_metadata_in_the_file() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        let mem = Mem::default();
        let st = Store::with(&p, Some(Box::new(mem.clone())));
        assert_eq!(st.save(&session(3600, 36000), "geheim").unwrap(), Backend::Keyring);
        let file = std::fs::read_to_string(p.session_file()).unwrap();
        assert!(!file.contains("geheim") && file.contains("keyring"), "{file}");
        assert_eq!(st.load().unwrap().1, "geheim");
        st.clear().unwrap();
        assert!(mem.map.lock().unwrap().is_empty(), "removed from the key store");
        // a key store that refuses: the file takes the secret
        let st = Store::with(&p, Some(Box::new(Mem { fail: true, ..Default::default() })));
        assert_eq!(st.save(&session(3600, 36000), "geheim").unwrap(), Backend::File);
        assert_eq!(st.load().unwrap().1, "geheim");
        // the key store lost the entry: not logged in
        let st2 = Store::with(&p, Some(Box::new(Mem::default())));
        st2.save(&session(3600, 36000), "x").unwrap();
        let st3 = Store::with(&p, Some(Box::new(Mem::default())));
        assert!(st3.load().is_none());
    }

    #[test]
    fn the_daemon_cache_asks_the_key_store_only_after_changes() {
        use std::sync::atomic::Ordering::SeqCst;
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        let mem = Mem::default();
        let st = Store::with(&p, Some(Box::new(mem.clone())));
        let mut cache = None;
        assert!(st.load_cached(&mut cache, false).is_none());
        let s = session(3600, 36000);
        st.save(&s, "geheim").unwrap();
        assert_eq!(st.load_cached(&mut cache, false).unwrap().1, "geheim");
        for _ in 0..5 {
            assert_eq!(st.load_cached(&mut cache, false).unwrap().1, "geheim");
        }
        assert_eq!(mem.gets.load(SeqCst), 1, "one lookup for six looks");
        // own renewal: the cache follows without a lookup
        let s = st.meta().unwrap();
        assert!(st.update_times(&s, "2030-01-01T00:00:00Z", "2030-01-02T00:00:00Z", 60).unwrap());
        st.recache(&mut cache);
        assert_eq!(st.load_cached(&mut cache, false).unwrap().0.expires_at, "2030-01-01T00:00:00Z");
        assert_eq!(mem.gets.load(SeqCst), 1);
        // refresh (login told the daemon): looks again
        assert_eq!(st.load_cached(&mut cache, true).unwrap().1, "geheim");
        assert_eq!(mem.gets.load(SeqCst), 2);
        // logout: gone
        st.clear().unwrap();
        assert!(st.load_cached(&mut cache, false).is_none() && cache.is_none());
    }

    /// Two sessions written within the same tick of the file-system clock are
    /// still told apart (Unix: the inode of the replaced file, Windows: a hash
    /// of the content).
    #[test]
    fn a_change_within_one_clock_tick_is_noticed() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        let mem = Mem::default();
        let st = Store::with(&p, Some(Box::new(mem.clone())));
        let mut cache = None;
        let a = session(3600, 36000);
        st.save(&a, "eins").unwrap();
        let t = std::fs::metadata(p.session_file()).unwrap().modified().unwrap();
        assert_eq!(st.load_cached(&mut cache, false).unwrap().1, "eins");
        let mut b = a.clone();
        b.user = "Bert".into();
        st.save(&b, "zwei").unwrap();
        // same modification time as before, as within one clock tick
        std::fs::File::options().write(true).open(p.session_file()).unwrap().set_modified(t).unwrap();
        assert_eq!(std::fs::metadata(p.session_file()).unwrap().modified().unwrap(), t);
        let (s, secret) = st.load_cached(&mut cache, false).unwrap();
        assert_eq!((s.user.as_str(), secret.as_str()), ("Bert", "zwei"));
    }

    #[test]
    fn keychain_words_and_secrets() {
        assert_eq!(keychain_word("https://e.lan:8443|anna"), "https://e.lan:8443|anna");
        assert_eq!(keychain_word("https://e.lan|anna maria\"x"), "https://e.lan|anna%20maria%22x");
        assert_eq!(keychain_word("jörg\n-w"), "j%C3%B6rg%0A-w");
        assert!(plain_secret("0123abcdef") && plain_secret("A-b_9"));
        for bad in ["", "a b", "a\nb", "a\"b", "x;y", "-w x"] {
            assert!(!plain_secret(bad), "{bad:?}");
        }
    }

    /// The real key store of this system with its own service name (removed
    /// again): macOS keychain, Windows Credential Manager. Linux uses the
    /// Secret Service only through the desktop's `secret-tool`, which the tests
    /// leave alone (the user's real key ring).
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn the_system_key_store_round_trip() {
        let service = format!("elager-cli-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
        #[cfg(windows)]
        let k: Box<dyn Secrets> = Box::new(WinCred::new(&service));
        #[cfg(target_os = "macos")]
        let k: Box<dyn Secrets> = Box::new(Keychain::find(&service).expect("/usr/bin/security"));
        let mut s = session(3600, 36000);
        s.user = "Anna Maria".into();
        let _ = k.delete(&s);
        assert_eq!(k.get(&s).unwrap(), None);
        k.put(&s, "0123456789abcdef").unwrap();
        assert_eq!(k.get(&s).unwrap().as_deref(), Some("0123456789abcdef"));
        // a new login replaces it
        k.put(&s, "fedcba9876543210").unwrap();
        assert_eq!(k.get(&s).unwrap().as_deref(), Some("fedcba9876543210"));
        // another user on the same server is another entry
        let mut other = s.clone();
        other.user = "Bert".into();
        assert_eq!(k.get(&other).unwrap(), None);
        // through the store: only metadata in the file
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        let st = Store::with(&p, Some(k));
        assert_eq!(st.save(&s, "00ff00ff").unwrap(), Backend::Keyring);
        assert!(!std::fs::read_to_string(p.session_file()).unwrap().contains("00ff00ff"));
        assert_eq!(st.load().unwrap().1, "00ff00ff");
        st.clear().unwrap();
        assert!(st.load().is_none());
        #[cfg(windows)]
        let k = WinCred::new(&service);
        #[cfg(target_os = "macos")]
        let k = Keychain::find(&service).unwrap();
        assert_eq!(k.get(&s).unwrap(), None, "removed with the logout");
        // a secret with unexpected characters never reaches the keychain's command line
        #[cfg(target_os = "macos")]
        assert!(k.put(&s, "a b -w x").is_err());
        let _ = k.delete(&s);
    }

    #[test]
    fn expiry_and_renewal() {
        assert!(session(3600, 36000).valid());
        assert!(!session(-1, 36000).valid());
        assert!(!session(-1, 36000).renewable());
        // half the lifetime left, capped at 2 h before the end
        assert!(!session(5 * 3600, 36000).renew_due());
        assert!(session(3600, 36000).renew_due());
        assert!(session(3600, 4 * 3600).renew_due());
        assert!(!session(3 * 3600, 4 * 3600).renew_due());
        let mut s = session(600, 36000);
        s.renew_until = s.expires_at.clone();
        assert!(!s.renew_due(), "beyond the renewal limit");
        let mut bad = session(600, 36000);
        bad.expires_at = "kaputt".into();
        assert!(!bad.valid());
    }
}
