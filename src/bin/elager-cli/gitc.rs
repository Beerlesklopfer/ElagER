// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Running the system's `git` against the ElagER server with the elager-cli
//! session.
//!
//! Authentication is the session itself (bearer secret), never a password.
//! It reaches git only through the **environment of the one child process**:
//! `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_<n>`/`GIT_CONFIG_VALUE_<n>` set
//! `http.<server>/.extraHeader` to `Authorization: Bearer …` and
//! `X-ElageR-Workstation: …`, scoped to the logged-in server's address, so git
//! sends them to that server only. Nothing lands in argv (visible to every
//! user in `ps`), in `.git/config` or in a credential store; the environment of
//! a process is readable only by its user. Credential helpers are switched off
//! for these calls (an empty `credential.helper`), prompts too
//! (`GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS=false`), and git's trace variables are
//! removed, so no header is ever written to a log. Messages from git are passed
//! on as they are: git never prints extra headers.

use anyhow::{bail, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Limit of a local git call.
pub const LOCAL: Duration = Duration::from_secs(120);
/// Limit of a call over the network (clone of a big library over a slow line).
pub const NETWORK: Duration = Duration::from_secs(3600);

/// What a git call to the server needs: the session and where it goes.
#[derive(Clone)]
pub struct Creds {
    /// `https://host[:port]` of the session
    pub server: String,
    /// session secret (never logged, never in argv or a file)
    pub token: String,
    /// ElagER user (commit author)
    pub user: String,
    /// workstation label of the session (header `X-ElageR-Workstation`, commit e-mail)
    pub workstation: String,
    /// `[Server] CA` of the settings, when one is configured (also for git)
    pub ca: Option<PathBuf>,
    /// CA file for elager-cli's own HTTPS requests ([`crate::paths::Settings::ca_file`])
    pub ca_http: Option<PathBuf>,
}

impl std::fmt::Debug for Creds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Creds").field("server", &self.server).field("user", &self.user).field("workstation", &self.workstation).finish_non_exhaustive()
    }
}

impl Creds {
    /// The API client of these credentials.
    pub fn api(&self) -> crate::client::Server {
        let mut s = crate::client::Server::new(&self.server, self.ca_http.clone()).with_token(&self.token);
        s.workstation = Some(header_safe(&self.workstation));
        s
    }
}

/// Printable ASCII only (a header value must not carry line breaks or bytes
/// a server would reject); everything else becomes `_`.
pub fn header_safe(s: &str) -> String {
    let t: String = s.trim().chars().map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '_' }).collect();
    if t.is_empty() {
        "unbekannt".into()
    } else {
        t
    }
}

/// The configuration entries passed through the environment.
pub fn config_entries(creds: Option<&Creds>) -> Vec<(String, String)> {
    let mut cfg = vec![
        // no credential helper may store or offer anything for these calls
        ("credential.helper".to_string(), String::new()),
        // the daemon cannot answer a pinentry
        ("commit.gpgSign".to_string(), "false".to_string()),
    ];
    if let Some(c) = creds {
        let scope = format!("http.{}/", c.server.trim_end_matches('/'));
        cfg.push((format!("{scope}.extraHeader"), format!("Authorization: Bearer {}", c.token)));
        cfg.push((format!("{scope}.extraHeader"), format!("X-ElageR-Workstation: {}", header_safe(&c.workstation))));
        if let Some(ca) = &c.ca {
            cfg.push((format!("{scope}.sslCAInfo"), ca.display().to_string()));
        }
    }
    cfg
}

/// A `git` command in `dir` with the session (when given) in its environment.
pub fn command(dir: &Path, creds: Option<&Creds>) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir);
    for v in ["GIT_CURL_VERBOSE", "GIT_TRACE_CURL_NO_DATA", "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        c.env_remove(v);
    }
    // set to 0 rather than removed: the variables win over trace2 targets in a
    // ~/.gitconfig, which could otherwise log the extra headers
    for v in ["GIT_TRACE", "GIT_TRACE_CURL", "GIT_TRACE_PACKET", "GIT_TRACE_SETUP", "GIT_TRACE2", "GIT_TRACE2_EVENT", "GIT_TRACE2_PERF"] {
        c.env(v, "0");
    }
    c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_ASKPASS", "false").env("LC_ALL", "C.UTF-8").env("LANGUAGE", "C");
    let cfg = config_entries(creds);
    c.env("GIT_CONFIG_COUNT", cfg.len().to_string());
    for (i, (k, v)) in cfg.iter().enumerate() {
        c.env(format!("GIT_CONFIG_KEY_{i}"), k).env(format!("GIT_CONFIG_VALUE_{i}"), v);
    }
    if let Some(cr) = creds {
        author(&mut c, cr);
    }
    c
}

/// Author and committer of the commits: the ElagER user, `<user>@<workstation>`.
fn author(c: &mut Command, cr: &Creds) {
    let email = format!("{}@{}", cr.user.replace([' ', '<', '>'], "_"), header_safe(&cr.workstation).replace([' ', '<', '>'], "_"));
    for (k, v) in [("GIT_AUTHOR_NAME", cr.user.as_str()), ("GIT_COMMITTER_NAME", cr.user.as_str()), ("GIT_AUTHOR_EMAIL", email.as_str()), ("GIT_COMMITTER_EMAIL", email.as_str())] {
        c.env(k, v);
    }
}

/// Result of one git call.
#[derive(Debug)]
pub struct Out {
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Out {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_string()
    }
    /// The last meaningful line of git's message.
    pub fn reason(&self) -> String {
        let lines: Vec<&str> = self.stderr.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("hint:")).collect();
        let remote: Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("remote:").map(str::trim)).filter(|l| !l.is_empty()).collect();
        // the server's own words (German) first
        if let Some(r) = remote.first() {
            return r.to_string();
        }
        lines.last().map(|l| l.to_string()).unwrap_or_else(|| "unbekannter Fehler".into())
    }
}

/// Runs `git args` in `dir` (stdin closed), killed after `limit`.
pub fn run(dir: &Path, creds: Option<&Creds>, args: &[&str], limit: Duration) -> Result<Out> {
    let mut c = command(dir, creds);
    c.args(args);
    match crate::linkhelper::run_limited(&mut c, limit) {
        crate::linkhelper::Ran::Done(o) => Ok(Out { ok: o.status.success(), stdout: o.stdout, stderr: String::from_utf8_lossy(&o.stderr).into_owned() }),
        crate::linkhelper::Ran::Timeout => bail!("git {} dauerte zu lange und wurde abgebrochen", args.first().copied().unwrap_or("")),
        crate::linkhelper::Ran::Failed(e) => bail!("git nicht startbar ({e}) – Paket git installieren"),
    }
}

/// A local call that may write commits (rebase): the user as author and
/// committer – a workstation need not have a git identity – but no session in
/// the environment.
pub fn run_as(dir: &Path, creds: &Creds, args: &[&str], limit: Duration) -> Result<Out> {
    let mut c = command(dir, None);
    author(&mut c, creds);
    c.args(args);
    match crate::linkhelper::run_limited(&mut c, limit) {
        crate::linkhelper::Ran::Done(o) => Ok(Out { ok: o.status.success(), stdout: o.stdout, stderr: String::from_utf8_lossy(&o.stderr).into_owned() }),
        crate::linkhelper::Ran::Timeout => bail!("git {} dauerte zu lange und wurde abgebrochen", args.first().copied().unwrap_or("")),
        crate::linkhelper::Ran::Failed(e) => bail!("git nicht startbar ({e}) – Paket git installieren"),
    }
}

/// Like [`run`], Err with git's message when it fails.
pub fn must(dir: &Path, creds: Option<&Creds>, args: &[&str], limit: Duration) -> Result<Out> {
    let o = run(dir, creds, args, limit)?;
    if !o.ok {
        bail!("git {}: {}", args.first().copied().unwrap_or(""), o.reason());
    }
    Ok(o)
}

/// Kind of a failed exchange with the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// not reached (network, server down): try again later
    Network,
    /// the server said no (session, right, lock, refused push)
    Refused,
    /// the server has newer commits (push not fast-forward)
    Behind,
}

/// Sorts git's message of a failed fetch/push.
pub fn classify(stderr: &str) -> Failure {
    let s = stderr.to_ascii_lowercase();
    if s.contains("non-fast-forward") || s.contains("fetch first") || s.contains("[rejected]") && s.contains("behind") {
        return Failure::Behind;
    }
    let network = [
        "could not resolve host",
        "failed to connect",
        "connection refused",
        "connection timed out",
        "operation timed out",
        "couldn't connect",
        "network is unreachable",
        "empty reply from server",
        "connection reset",
        "recv failure",
        "send failure",
        "ssl_connect",
        "unable to access",
        "remote end hung up unexpectedly",
        "the requested url returned error: 502",
        "the requested url returned error: 503",
        "the requested url returned error: 504",
    ];
    // "unable to access" alone also comes with 401/403: those are refusals
    if s.contains("returned error: 401") || s.contains("returned error: 403") || s.contains("returned error: 404") || s.contains("returned error: 423") || s.contains("returned error: 409") {
        return Failure::Refused;
    }
    if network.iter().any(|n| s.contains(n)) {
        return Failure::Network;
    }
    Failure::Refused
}

/// Paths changed in the working tree of `dir` that may be committed, staged:
/// `git add -A`, then the [`crate::gitpaths::withheld_import`] paths taken out
/// of the index again (they stay in the folder). Returns the staged paths.
pub fn stage(dir: &Path) -> Result<Vec<String>> {
    let u = unmerged(dir)?;
    if !u.is_empty() {
        bail!("{} Datei(en) mit ungelöstem Konflikt ({}) – erst bereinigen, nichts committet", u.len(), files_summary(&u));
    }
    must(dir, None, &["add", "-A"], LOCAL)?;
    let o = must(dir, None, &["diff", "--cached", "--name-status", "-z", "--no-renames"], LOCAL)?;
    let fields: Vec<String> = o.stdout.split(|b| *b == 0).filter(|f| !f.is_empty()).map(|f| String::from_utf8_lossy(f).into_owned()).collect();
    let (mut added_bad, mut other_bad, mut staged) = (Vec::new(), Vec::new(), Vec::new());
    for pair in fields.chunks(2) {
        let [status, path] = pair else { continue };
        if crate::gitpaths::withheld_import(path) {
            if status.starts_with('A') {
                added_bad.push(path.clone());
            } else {
                other_bad.push(path.clone());
            }
        } else {
            staged.push(path.clone());
        }
    }
    for chunk in added_bad.chunks(200) {
        let mut a = vec!["--literal-pathspecs", "rm", "-q", "--cached", "--ignore-unmatch", "--"];
        a.extend(chunk.iter().map(String::as_str));
        must(dir, None, &a, LOCAL)?;
    }
    for chunk in other_bad.chunks(200) {
        let mut a = vec!["--literal-pathspecs", "reset", "-q", "--"];
        a.extend(chunk.iter().map(String::as_str));
        must(dir, None, &a, LOCAL)?;
    }
    Ok(staged)
}

/// Paths with an unresolved conflict in the index (never committed as they are).
pub fn unmerged(dir: &Path) -> Result<Vec<String>> {
    let o = must(dir, None, &["diff", "--name-only", "-z", "--diff-filter=U"], LOCAL)?;
    Ok(o.stdout.split(|b| *b == 0).filter(|f| !f.is_empty()).map(|f| String::from_utf8_lossy(f).into_owned()).collect())
}

/// Whether the working tree has changes that may be committed (after a commit:
/// something was saved meanwhile).
pub fn dirty(dir: &Path) -> Result<bool> {
    let o = must(dir, None, &["status", "--porcelain", "-z", "--untracked-files=all"], LOCAL)?;
    Ok(o.stdout.split(|b| *b == 0).any(|l| l.len() > 3 && !crate::gitpaths::withheld_import(&String::from_utf8_lossy(&l[3..]))))
}

/// "a.kicad_sym, b.kicad_mod und 3 weitere"
pub fn files_summary(paths: &[String]) -> String {
    let names: Vec<&str> = paths.iter().map(|p| p.rsplit('/').next().unwrap_or(p)).collect();
    match names.len() {
        0 => "keine Dateien".into(),
        1..=3 => names.join(", "),
        n => format!("{} und {} weitere", names[..2].join(", "), n - 2),
    }
}

/// Commits what [`stage`] staged, with `message`; Ok(false) when nothing was staged.
pub fn commit(dir: &Path, creds: &Creds, message: &str) -> Result<bool> {
    let quiet = run(dir, None, &["diff", "--cached", "--quiet"], LOCAL)?;
    if quiet.ok {
        return Ok(false);
    }
    // a local call: the author, but no session in the environment
    let mut c = command(dir, None);
    author(&mut c, creds);
    c.args(["commit", "-q", "--no-verify", "-m", message]);
    match crate::linkhelper::run_limited(&mut c, LOCAL) {
        crate::linkhelper::Ran::Done(o) if o.status.success() => Ok(true),
        crate::linkhelper::Ran::Done(o) => {
            let out = Out { ok: false, stdout: o.stdout, stderr: String::from_utf8_lossy(&o.stderr).into_owned() };
            bail!("git commit: {}", out.reason())
        }
        crate::linkhelper::Ran::Timeout => bail!("git commit dauerte zu lange"),
        crate::linkhelper::Ran::Failed(e) => bail!("git nicht startbar ({e})"),
    }
}

/// The checked-out branch; None with a detached HEAD.
pub fn branch(dir: &Path) -> Option<String> {
    run(dir, None, &["symbolic-ref", "--short", "-q", "HEAD"], LOCAL).ok().filter(|o| o.ok).map(|o| o.text()).filter(|b| !b.is_empty())
}

/// (ahead, behind) of HEAD against `upstream`; None when `upstream` does not exist.
pub fn ahead_behind(dir: &Path, upstream: &str) -> Option<(u64, u64)> {
    let range = format!("HEAD...{upstream}");
    let o = run(dir, None, &["rev-list", "--left-right", "--count", &range], LOCAL).ok().filter(|o| o.ok)?;
    let t = o.text();
    let mut it = t.split_whitespace().map(|n| n.parse::<u64>().unwrap_or(0));
    Some((it.next().unwrap_or(0), it.next().unwrap_or(0)))
}

/// A rebase or merge is unfinished in `dir`.
pub fn operation_in_progress(dir: &Path) -> bool {
    let g = dir.join(".git");
    ["rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD"].iter().any(|n| g.join(n).exists())
}

/// Holds an exclusive lock on `<dir>/.git/elager-cli.lock` (one sync at a time
/// across the daemon and the commands). `wait`: block until free, else Ok(None)
/// when someone else holds it.
#[cfg(unix)]
pub fn lock_repo(dir: &Path, wait: bool) -> Result<Option<std::fs::File>> {
    use std::os::unix::io::AsRawFd;
    let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(".git").join("elager-cli.lock"))?;
    let op = if wait { libc::LOCK_EX } else { libc::LOCK_EX | libc::LOCK_NB };
    // SAFETY: valid open file descriptor.
    if unsafe { libc::flock(f.as_raw_fd(), op) } != 0 {
        return Ok(None);
    }
    Ok(Some(f))
}

/// [`lock_repo`] elsewhere (Windows: `LockFileEx`, a real exclusive lock
/// that ends with the handle, also when the process dies).
#[cfg(not(unix))]
pub fn lock_repo(dir: &Path, wait: bool) -> Result<Option<std::fs::File>> {
    let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(".git").join("elager-cli.lock"))?;
    if wait {
        f.lock()?;
        return Ok(Some(f));
    }
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds() -> Creds {
        Creds { server: "https://e.lan:8443".into(), token: "GEHEIM".into(), user: "Anna".into(), workstation: "PC\n3".into(), ca: Some("/etc/ca.pem".into()), ca_http: None }
    }

    #[test]
    fn secret_only_in_the_environment() {
        let c = creds();
        let cmd = command(Path::new("/"), Some(&c));
        // argv: nothing but the program
        assert!(cmd.get_args().next().is_none());
        let envs: Vec<(String, String)> = cmd.get_envs().filter_map(|(k, v)| Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned()))).collect();
        let get = |k: &str| envs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("GIT_CONFIG_COUNT").as_deref(), Some("5"));
        assert_eq!(get("GIT_CONFIG_KEY_2").as_deref(), Some("http.https://e.lan:8443/.extraHeader"));
        assert_eq!(get("GIT_CONFIG_VALUE_2").as_deref(), Some("Authorization: Bearer GEHEIM"));
        // no line break can reach a header
        assert_eq!(get("GIT_CONFIG_VALUE_3").as_deref(), Some("X-ElageR-Workstation: PC_3"));
        assert_eq!(get("GIT_CONFIG_KEY_4").as_deref(), Some("http.https://e.lan:8443/.sslCAInfo"));
        assert_eq!(get("GIT_CONFIG_KEY_0").as_deref(), Some("credential.helper"));
        assert_eq!(get("GIT_AUTHOR_EMAIL").as_deref(), Some("Anna@PC_3"));
        assert_eq!(get("GIT_TRACE2_EVENT").as_deref(), Some("0"));
        assert_eq!(get("GIT_TRACE_CURL").as_deref(), Some("0"));
        assert!(format!("{c:?}").find("GEHEIM").is_none());
        // without a session: no header at all
        assert_eq!(config_entries(None).len(), 2);
    }

    /// One sync at a time: a second lock is refused while the first is held,
    /// waits for it with `wait`, and is free again after the first is dropped
    /// (Linux and macOS: flock, Windows: LockFileEx).
    #[test]
    fn repo_lock_is_exclusive() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        let first = lock_repo(d.path(), false).unwrap().expect("free");
        assert!(lock_repo(d.path(), false).unwrap().is_none(), "held");
        // another thread waits until the first is released
        let dir = d.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let l = lock_repo(&dir, true).unwrap();
            tx.send(()).unwrap();
            l.is_some()
        });
        assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "still waiting");
        drop(first);
        rx.recv_timeout(std::time::Duration::from_secs(10)).expect("got the lock after the release");
        assert!(waiter.join().unwrap());
        assert!(lock_repo(d.path(), false).unwrap().is_some());
    }

    #[test]
    fn failures_and_summaries() {
        assert_eq!(classify("fatal: unable to access 'https://e/': Failed to connect to e port 443"), Failure::Network);
        assert_eq!(classify("fatal: unable to access 'https://e/': The requested URL returned error: 403"), Failure::Refused);
        assert_eq!(classify(" ! [rejected] main -> main (fetch first)"), Failure::Behind);
        assert_eq!(classify("remote: Projekt #3 ist nicht gesperrt"), Failure::Refused);
        assert_eq!(files_summary(&["a/x.kicad_sym".into()]), "x.kicad_sym");
        assert_eq!(files_summary(&["a".into(), "b".into(), "c".into(), "d".into()]), "a, b und 2 weitere");
        let o = Out { ok: false, stdout: vec![], stderr: "remote: Projekt #3 ist nicht gesperrt\nerror: failed to push\nhint: x".into() };
        assert_eq!(o.reason(), "Projekt #3 ist nicht gesperrt");
    }
}
