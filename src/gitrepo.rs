// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Git repositories of project folders: revisions are annotated tags
//! `v<Version>-<Revision>` in the project's own repository.
//!
//! Runs the `git` program (Git for Windows on Windows; `ELAGER_GIT` overrides
//! the path). The folder comes from the database and may be writable by others
//! (shared or synced folders), so a repository there must not make ElagER run
//! programs it names: hooks and the file-system monitor are switched off for
//! every call, and repositories whose own configuration defines filter drivers
//! (clean/smudge/process commands) or whose `.git` points elsewhere are refused.

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// Longest a git call may take (network shares can be slow).
pub(crate) const TIMEOUT: Duration = Duration::from_secs(120);
/// Longest for calls that read every file (`add -A`, `archive`).
pub(crate) const TIMEOUT_LONG: Duration = Duration::from_secs(900);

/// `.gitignore` written into a new repository: KiCad's local and generated files.
pub const KICAD_GITIGNORE: &str = "\
# KiCad: local state, locks, backups and caches (written by ElagER)
*.lck
~*.lck
*.kicad_prl
*-backups/
_autosave-*
\\#auto_saved_files\\#
fp-info-cache
*.bak
*-bak
*.kicad_sch-bak
*.kicad_pcb-bak
.history/
# SolidCraft / FreeCAD backups
*.FCBak
# Never versioned (ElagER does not serve these files either)
*.ini
*.ini.bak
*.sq3
*.sqlite
*.sqlite3
*.db
*.env
*.pem
.env
.ssh/
.gnupg/
# Operating systems
.DS_Store
Thumbs.db
desktop.ini
";

pub(crate) fn program() -> String {
    std::env::var("ELAGER_GIT").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "git".into())
}

/// Output of one git call.
pub(crate) struct Out {
    pub(crate) ok: bool,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: String,
}

impl Out {
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim_end().to_string()
    }
    /// Last lines of stderr for an error message.
    pub(crate) fn reason(&self) -> String {
        let lines: Vec<&str> = self.stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        lines[lines.len().saturating_sub(2)..].join(" / ")
    }
}

/// Runs git in `dir`. `identity` supplies author/committer when the user has none configured.
async fn run(dir: &Path, args: &[&str], identity: Option<&(String, String)>) -> Result<Out> {
    run_t(dir, args, identity, TIMEOUT).await
}

/// Hooks directory nobody can create files in: no hook can run.
#[cfg(not(windows))]
pub(crate) const NO_HOOKS: &str = "/dev/null";
#[cfg(windows)]
pub(crate) const NO_HOOKS: &str = "NUL";

pub(crate) async fn run_t(dir: &Path, args: &[&str], identity: Option<&(String, String)>, timeout: Duration) -> Result<Out> {
    run_env(dir, args, identity, timeout, &[]).await
}

/// [`run_t`] with extra environment variables.
pub(crate) async fn run_env(dir: &Path, args: &[&str], identity: Option<&(String, String)>, timeout: Duration, env: &[(&str, &std::ffi::OsStr)]) -> Result<Out> {
    let mut cmd = tokio::process::Command::new(program());
    cmd.arg("-C")
        .arg(dir)
        .arg("-c")
        .arg(format!("core.hooksPath={NO_HOOKS}"))
        .args(["-c", "core.fsmonitor=false", "-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false"])
        // nested repositories and submodules have their own config (filters, …):
        // git must not start itself inside them
        .args(["-c", "diff.ignoreSubmodules=all", "-c", "submodule.recurse=false", "-c", "status.submoduleSummary=false"]);
    if let Some((name, mail)) = identity {
        cmd.arg("-c").arg(format!("user.name={name}")).arg("-c").arg(format!("user.email={mail}"));
    }
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    for (k, v) in env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = match tokio::time::timeout(timeout, cmd.output()).await {
        Err(_) => bail!("git hat nach {} Sekunden nicht geantwortet", timeout.as_secs()),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("git nicht gefunden (Git installieren oder ELAGER_GIT auf das Programm setzen)")
        }
        Ok(Err(e)) => bail!("git konnte nicht gestartet werden: {e}"),
        Ok(Ok(o)) => o,
    };
    Ok(Out { ok: out.status.success(), stdout: out.stdout, stderr: String::from_utf8_lossy(&out.stderr).into_owned() })
}

async fn must(dir: &Path, args: &[&str], identity: Option<&(String, String)>) -> Result<Out> {
    must_t(dir, args, identity, TIMEOUT).await
}

pub(crate) async fn must_t(dir: &Path, args: &[&str], identity: Option<&(String, String)>, timeout: Duration) -> Result<Out> {
    let o = run_t(dir, args, identity, timeout).await?;
    if !o.ok {
        bail!("git {}: {}", args.first().unwrap_or(&""), o.reason());
    }
    Ok(o)
}

/// One revision tag.
#[derive(Debug, Clone, Serialize)]
pub struct Tag {
    pub name: String,
    /// Commit the tag points to.
    pub commit: String,
    /// Tag date (annotated) or commit date, ISO 8601.
    pub date: String,
    /// First line of the tag message.
    pub subject: String,
}

/// State of a project folder's repository.
#[derive(Debug, Serialize)]
pub struct RepoState {
    /// The folder is the top level of its own repository.
    pub repo: bool,
    /// Top level of an enclosing repository when the folder is not its own one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_repo: Option<String>,
    pub branch: Option<String>,
    pub head: Option<String>,
    /// Changed or untracked files (porcelain lines), at most 50.
    pub changes: Vec<String>,
    pub tags: Vec<Tag>,
}

pub(crate) fn same_dir(a: &Path, b: &Path) -> bool {
    match (dunce_canon(a), dunce_canon(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Canonical path; on Windows without the `\\?\` prefix git does not print.
fn dunce_canon(p: &Path) -> Option<PathBuf> {
    let c = std::fs::canonicalize(p).ok()?;
    #[cfg(windows)]
    {
        let s = c.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return Some(PathBuf::from(format!(r"\\{rest}")));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return Some(PathBuf::from(rest));
        }
    }
    Some(c)
}

/// Top level of the repository `dir` belongs to, if any.
async fn toplevel(dir: &Path) -> Result<Option<PathBuf>> {
    let o = run(dir, &["rev-parse", "--show-toplevel"], None).await?;
    if o.ok {
        return Ok(Some(PathBuf::from(o.text())));
    }
    // "dubious ownership" must not read as "no repository": ElagER would offer git init.
    if o.stderr.contains("dubious ownership") {
        bail!(
            "git verweigert den Zugriff auf das Repository (gehört einem anderen Benutzer): {}",
            o.reason()
        );
    }
    Ok(None)
}

pub async fn state(dir: &Path) -> Result<RepoState> {
    let mut st = RepoState { repo: false, parent_repo: None, branch: None, head: None, changes: vec![], tags: vec![] };
    let Some(top) = toplevel(dir).await? else { return Ok(st) };
    if !same_dir(&top, dir) {
        st.parent_repo = Some(top.display().to_string());
        return Ok(st);
    }
    check_safe(dir).await?;
    st.repo = true;
    let b = run(dir, &["symbolic-ref", "--short", "-q", "HEAD"], None).await?;
    st.branch = b.ok.then(|| b.text()).filter(|s| !s.is_empty());
    let h = run(dir, &["rev-parse", "-q", "--verify", "HEAD"], None).await?;
    st.head = h.ok.then(|| h.text()).filter(|s| !s.is_empty());
    st.changes = changes(dir).await?;
    st.tags = tags(dir).await?;
    Ok(st)
}

/// Uncommitted changes (porcelain v1 lines, untracked files included, each file
/// of a new folder on its own line), at most 50.
/// Untracked files ElagER never commits ([`withheld_import`]: lock and backup
/// files, settings, hidden entries) do not count: they stay in the folder.
pub async fn changes(dir: &Path) -> Result<Vec<String>> {
    let o = must(dir, &["-c", "core.quotePath=false", "status", "--porcelain", "--untracked-files=all", "--ignore-submodules=all"], None).await?;
    Ok(o
        .text()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter(|l| !(l.starts_with("?? ") && withheld_import(l[3..].trim_matches('"').trim_end_matches('/'))))
        .take(50)
        .map(String::from)
        .collect())
}

/// Whether `dir` is the top of its own repository (`dir/.git`), checked
/// cheaply and without the system/global git configuration; refuses a `.git`
/// that git does not take or that points elsewhere, and unsafe repositories
/// ([`check_safe`]). Ok(false): no `.git` there.
pub(crate) async fn own_repo(dir: &Path, env: &[(&str, &std::ffi::OsStr)]) -> Result<bool> {
    if tokio::fs::symlink_metadata(dir.join(".git")).await.is_err() {
        return Ok(false);
    }
    let o = run_env(dir, &["rev-parse", "--absolute-git-dir"], None, TIMEOUT, env).await?;
    if !o.ok {
        bail!("{} enthält .git, Git erkennt es aber nicht als Repository ({}) – bitte von Hand prüfen", dir.display(), o.reason());
    }
    if !same_dir(Path::new(&o.text()), &dir.join(".git")) {
        bail!("Das Repository des Projektordners liegt woanders ({}); ElagER arbeitet nur mit einem eigenen .git-Ordner", o.text());
    }
    check_safe(dir).await?;
    Ok(true)
}

/// Revision tags `v*`, newest first.
pub async fn tags(dir: &Path) -> Result<Vec<Tag>> {
    let o = must(
        dir,
        &[
            "for-each-ref",
            "--sort=-creatordate",
            "--format=%(refname:short)%09%(*objectname)%09%(objectname)%09%(objecttype)%09%(creatordate:iso-strict)%09%(contents:subject)",
            "refs/tags/v*",
        ],
        None,
    )
    .await?;
    let mut out = Vec::new();
    for l in o.text().lines() {
        let f: Vec<&str> = l.splitn(6, '\t').collect();
        if f.len() < 6 {
            continue;
        }
        // annotated tag: the peeled commit; lightweight: the object itself
        let commit = if f[3] == "tag" { f[1] } else { f[2] };
        out.push(Tag { name: f[0].into(), commit: commit.into(), date: f[4].into(), subject: f[5].into() });
    }
    Ok(out)
}

/// Identity for commits and tags when git has none configured.
async fn identity_for(dir: &Path, user: &str, computer: &str) -> Result<Option<(String, String)>> {
    let name = run(dir, &["config", "user.name"], None).await?;
    let mail = run(dir, &["config", "user.email"], None).await?;
    if name.ok && mail.ok && !name.text().is_empty() && !mail.text().is_empty() {
        return Ok(None);
    }
    let user = if user.trim().is_empty() { "ElageR" } else { user.trim() };
    let host = if computer.trim().is_empty() { "localhost" } else { computer.trim() };
    let local: String = user.chars().map(|c| if c.is_ascii_alphanumeric() || ".-_".contains(c) { c } else { '_' }).collect();
    Ok(Some((user.to_string(), format!("{local}@{host}"))))
}

/// Creates a repository in `dir`: `.gitignore` for KiCad (unless present),
/// all files added except [`withheld_import`] ones, first commit. Refuses a folder inside another repository.
pub async fn init(dir: &Path, user: &str, computer: &str, message: &str) -> Result<String> {
    if !dir.is_dir() {
        bail!("Projektordner {} existiert nicht", dir.display());
    }
    if let Some(top) = toplevel(dir).await? {
        if same_dir(&top, dir) {
            bail!("{} ist bereits ein Git-Repository", dir.display());
        }
        bail!("{} liegt im Repository {}; ein eigenes Repository darin legt ElagER nicht an", dir.display(), top.display());
    }
    // A damaged repository looks like none to rev-parse; never re-init (and on
    // failure delete) a `.git` that is already there.
    if tokio::fs::symlink_metadata(dir.join(".git")).await.is_ok() {
        bail!("{} enthält bereits .git, Git erkennt es aber nicht als Repository (beschädigt?) – bitte von Hand prüfen", dir.display());
    }
    must(dir, &["init", "-q", "-b", "main"], None).await?;
    let gi = dir.join(".gitignore");
    let wrote_gi = !gi.exists();
    let done = async {
        if wrote_gi {
            tokio::fs::write(&gi, KICAD_GITIGNORE).await?;
        }
        must_t(dir, &["add", "-A"], None, TIMEOUT_LONG).await?;
        // hidden entries, lock/backup and settings/database files stay out (and in the folder)
        let skipped = unstage_withheld(dir, &[]).await?;
        if skipped > 0 {
            tracing::info!("Repository {}: {skipped} versteckte, Sperr-/Sicherungs- bzw. Einstellungs-/Datenbankdateien nicht übernommen (bleiben im Ordner)", dir.display());
        }
        let id = identity_for(dir, user, computer).await?;
        must_t(dir, &["commit", "-q", "--allow-empty", "-m", message], id.as_ref(), TIMEOUT_LONG).await?;
        Ok::<_, anyhow::Error>(must(dir, &["rev-parse", "HEAD"], None).await?.text())
    }
    .await;
    if done.is_err() {
        // leave the folder as it was: a half-made repository blocks the next attempt
        let _ = tokio::fs::remove_dir_all(dir.join(".git")).await;
        if wrote_gi {
            let _ = tokio::fs::remove_file(&gi).await;
        }
    }
    done
}

/// Tag name for a revision: `v<version>-<revision>`.
pub fn tag_name(version: &str, revision: &str) -> Result<String> {
    let ok = |s: &str| !s.is_empty() && s.len() <= 30 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
    let (v, r) = (version.trim(), revision.trim());
    // the database keeps the version as typed (with a leading v): 30 characters at most
    if v.chars().count() > 30 {
        bail!("Version „{version}“: höchstens 30 Zeichen");
    }
    let v = v.strip_prefix(['v', 'V']).filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit())).unwrap_or(v);
    if !ok(v) {
        bail!("Version „{version}“: nur Buchstaben, Ziffern, Punkt und Unterstrich, höchstens 30 Zeichen");
    }
    if !ok(r) {
        bail!("Revision „{revision}“: nur Buchstaben, Ziffern, Punkt und Unterstrich, höchstens 30 Zeichen");
    }
    if v.starts_with('.') || v.ends_with('.') || v.contains("..") || r.starts_with('.') || r.ends_with('.') || r.contains("..") {
        bail!("Version und Revision dürfen nicht mit einem Punkt beginnen oder enden");
    }
    Ok(format!("v{v}-{r}"))
}

/// Tag `name` on HEAD (annotated). The working tree must be clean and the tag new.
/// Returns the commit.
pub async fn create_tag(dir: &Path, name: &str, message: &str, user: &str, computer: &str) -> Result<String> {
    let head = check_taggable(dir, name).await?;
    let id = identity_for(dir, user, computer).await?;
    must(dir, &["tag", "-a", name, "-m", message, &head], id.as_ref()).await?;
    Ok(head)
}

/// What [`create_tag`] needs: the folder's own repository with a commit, a
/// clean working tree, tag `name` new and valid. Returns HEAD.
pub async fn check_taggable(dir: &Path, name: &str) -> Result<String> {
    let st = state(dir).await?;
    if !st.repo {
        return Err(match st.parent_repo {
            Some(p) => anyhow!("Der Projektordner liegt im Repository {p}; Revisionen brauchen ein eigenes Repository je Projekt"),
            None => anyhow!("Der Projektordner ist kein Git-Repository – zuerst „Repository anlegen“"),
        });
    }
    let Some(head) = st.head else { bail!("Das Repository hat noch keinen Commit") };
    if !st.changes.is_empty() {
        let n = st.changes.len();
        let list: Vec<&str> = st.changes.iter().take(5).map(|l| l.get(3..).unwrap_or(l)).collect();
        bail!(
            "Projektordner hat {}{} nicht eingecheckte Änderung(en): {}{} – erst committen",
            if n >= 50 { "mindestens " } else { "" },
            n,
            list.join(", "),
            if n > 5 { " …" } else { "" }
        );
    }
    if st.tags.iter().any(|t| t.name == name) || run(dir, &["rev-parse", "-q", "--verify", &format!("refs/tags/{name}")], None).await?.ok {
        bail!("Tag {name} gibt es im Repository schon");
    }
    must(dir, &["check-ref-format", &format!("refs/tags/{name}")], None).await?;
    Ok(head)
}

/// Checks that `dir` is the top of its own, safe repository ([`check_safe`]).
async fn ensure_own(dir: &Path) -> Result<()> {
    match toplevel(dir).await? {
        Some(top) if same_dir(&top, dir) => check_safe(dir).await,
        Some(top) => bail!("Der Projektordner liegt im Repository {}; Varianten brauchen ein eigenes Repository je Projekt", top.display()),
        None => bail!("Der Projektordner ist kein Git-Repository – zuerst „Repository anlegen“"),
    }
}

/// Commit of branch `branch` (`refs/heads/<branch>`), None when it does not exist.
pub async fn branch_commit(dir: &Path, branch: &str) -> Result<Option<String>> {
    let o = run(dir, &["rev-parse", "-q", "--verify", &format!("refs/heads/{branch}^{{commit}}")], None).await?;
    Ok(o.ok.then(|| o.text()).filter(|s| !s.is_empty()))
}

/// The branch checked out in `dir` (None: detached HEAD).
pub async fn checked_out_branch(dir: &Path) -> Result<Option<String>> {
    let b = run(dir, &["symbolic-ref", "--short", "-q", "HEAD"], None).await?;
    Ok(b.ok.then(|| b.text()).filter(|s| !s.is_empty()))
}

/// Creates branch `branch` at `commit` without touching the working tree;
/// refused when the branch exists already.
pub async fn create_branch(dir: &Path, branch: &str, commit: &str) -> Result<()> {
    ensure_own(dir).await?;
    let r = format!("refs/heads/{branch}");
    must(dir, &["check-ref-format", &r], None).await?;
    if branch_commit(dir, branch).await?.is_some() {
        bail!("Den Zweig {branch} gibt es im Repository schon");
    }
    // empty old value: the ref must not exist (no race with a second request)
    must(dir, &["update-ref", "-m", "ElagER: Variante angelegt", &r, commit, ""], None).await?;
    Ok(())
}

/// Takes branch `branch` away without losing a commit: its head is kept under
/// `keep` (a ref outside `refs/heads` and `refs/tags`, never served), then the
/// branch is deleted. Returns the head it had.
pub async fn retire_branch(dir: &Path, branch: &str, keep: &str) -> Result<Option<String>> {
    ensure_own(dir).await?;
    let Some(head) = branch_commit(dir, branch).await? else { return Ok(None) };
    must(dir, &["check-ref-format", keep], None).await?;
    must(dir, &["update-ref", "-m", "ElagER: Variante gelöscht", keep, &head, ""], None).await?;
    must(dir, &["update-ref", "-d", &format!("refs/heads/{branch}"), &head], None).await?;
    Ok(Some(head))
}

/// Annotated tag `name` on `commit` (the head of a variant branch): unlike
/// [`create_tag`] the working tree does not matter (it belongs to the main line).
pub async fn create_tag_on(dir: &Path, name: &str, commit: &str, message: &str, user: &str, computer: &str) -> Result<()> {
    ensure_own(dir).await?;
    if tag_commit(dir, name).await?.is_some() {
        bail!("Tag {name} gibt es im Repository schon");
    }
    must(dir, &["check-ref-format", &format!("refs/tags/{name}")], None).await?;
    let id = identity_for(dir, user, computer).await?;
    must(dir, &["tag", "-a", name, "-m", message, commit], id.as_ref()).await?;
    Ok(())
}

/// Removes a tag again (rollback when the database step fails).
pub async fn delete_tag(dir: &Path, name: &str) -> Result<()> {
    must(dir, &["tag", "-d", name], None).await.map(|_| ())
}

/// Commit a tag points to, if the tag exists.
pub async fn tag_commit(dir: &Path, name: &str) -> Result<Option<String>> {
    let o = run(dir, &["rev-parse", "-q", "--verify", &format!("refs/tags/{name}^{{commit}}")], None).await?;
    Ok(o.ok.then(|| o.text()))
}

/// ZIP of the files of a tag (`git archive`), with the folder `<prefix>/` inside.
pub async fn archive_zip(dir: &Path, tag: &str, prefix: &str) -> Result<Vec<u8>> {
    if tag_commit(dir, tag).await?.is_none() {
        bail!("Tag {tag} gibt es im Repository nicht");
    }
    archive_rev_zip(dir, &format!("refs/tags/{tag}"), prefix).await
}

/// ZIP of the files of `rev` (a commit or a full ref name, `git archive`),
/// with the folder `<prefix>/` inside; the files ElagER never serves stay out.
pub async fn archive_rev_zip(dir: &Path, rev: &str, prefix: &str) -> Result<Vec<u8>> {
    if rev.starts_with('-') || rev.is_empty() {
        bail!("Ungültiger Stand {rev}");
    }
    check_safe(dir).await?;
    let rev = rev.to_string();
    // the same files ElagER never serves stay out of the archive
    let files = must_t(dir, &["-c", "core.quotePath=false", "ls-tree", "-r", "-z", "--name-only", &rev], None, TIMEOUT_LONG).await?;
    let hidden: Vec<String> = files
        .stdout
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .map(|f| String::from_utf8_lossy(f).into_owned())
        .filter(|f| withheld(f))
        .map(|f| format!(":(exclude,literal){f}"))
        .collect();
    let pre = format!("--prefix={prefix}/");
    let mut args = vec!["archive", "--format=zip", pre.as_str(), rev.as_str(), "--", "."];
    args.extend(hidden.iter().map(String::as_str));
    // many excludes would not fit on a command line
    if hidden.len() > 2000 {
        bail!("Revision enthält zu viele gesperrte Dateien für ein Archiv");
    }
    let o = must_t(dir, &args, None, TIMEOUT_LONG).await?;
    Ok(o.stdout)
}

/// Regular files of commit or tag `rev` (paths relative to the repository top,
/// sizes in bytes), read from the git objects (`git ls-tree -r -l`), never from
/// the working tree. Left out: files ElagER never hands out, symlinks and
/// names that are not valid UTF-8.
pub async fn tree_files(dir: &Path, rev: &str) -> Result<Vec<(String, u64)>> {
    check_safe(dir).await?;
    let o = must_t(dir, &["-c", "core.quotePath=false", "ls-tree", "-r", "-z", "-l", "--full-tree", rev], None, TIMEOUT_LONG).await?;
    let mut out = Vec::new();
    for entry in o.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        // a name that is not valid UTF-8 could not be named exactly again: skipped
        let Ok(e) = std::str::from_utf8(entry) else { continue };
        // "<mode> <type> <object> <size>\t<path>"
        let Some((meta, path)) = e.split_once('\t') else { continue };
        let mut it = meta.split_whitespace();
        let (mode, kind, _obj, size) = (it.next(), it.next(), it.next(), it.next());
        // regular files only: no symlinks (120000), no submodules
        if kind != Some("blob") || !matches!(mode, Some("100644" | "100755")) || withheld(path) {
            continue;
        }
        out.push((path.to_string(), size.and_then(|s| s.parse().ok()).unwrap_or(0)));
    }
    Ok(out)
}

/// ZIP of exactly the files `paths` of `rev` (`git archive`, no prefix): read
/// from the git objects, the working tree is not touched.
pub async fn archive_paths_zip(dir: &Path, rev: &str, paths: &[String]) -> Result<Vec<u8>> {
    if paths.is_empty() {
        bail!("Keine Dateien für das Archiv");
    }
    // many paths would not fit on a command line
    if paths.len() > 2000 {
        bail!("Zu viele Dateien für ein Archiv");
    }
    if paths.iter().any(|p| withheld(p)) {
        bail!("Gesperrte Datei im Archiv");
    }
    check_safe(dir).await?;
    let specs: Vec<String> = paths.iter().map(|p| format!(":(literal){p}")).collect();
    let mut args = vec!["archive", "--format=zip", rev, "--"];
    args.extend(specs.iter().map(String::as_str));
    Ok(must_t(dir, &args, None, TIMEOUT_LONG).await?.stdout)
}

/// A file of the repository ElagER does not hand out ([`crate::gitpaths::withheld`]).
fn withheld(path: &str) -> bool {
    crate::gitpaths::withheld(path)
}

/// A path never committed on import ([`crate::gitpaths::withheld_import`]).
pub(crate) fn withheld_import(path: &str) -> bool {
    crate::gitpaths::withheld_import(path)
}

/// Takes the [`withheld_import`] paths out of the index of `dir` again after
/// `git add -A` (they stay in the folder); returns how many.
pub(crate) async fn unstage_withheld(dir: &Path, env: &[(&str, &std::ffi::OsStr)]) -> Result<usize> {
    let listed = run_env(dir, &["ls-files", "-z"], None, TIMEOUT_LONG, env).await?;
    if !listed.ok {
        bail!("git ls-files: {}", listed.reason());
    }
    let skip: Vec<String> = listed
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .filter(|p| withheld_import(p))
        .collect();
    for chunk in skip.chunks(200) {
        let mut args = vec!["--literal-pathspecs", "rm", "-q", "--cached", "--ignore-unmatch", "--"];
        args.extend(chunk.iter().map(String::as_str));
        let o = run_env(dir, &args, None, TIMEOUT_LONG, env).await?;
        if !o.ok {
            bail!("git rm --cached: {}", o.reason());
        }
    }
    Ok(skip.len())
}

/// Refuses repositories that could make git run programs or act on another
/// repository: filter drivers in the repository's own configuration, a `.git`
/// that is not the folder's own directory. The user's global configuration is trusted.
pub(crate) async fn check_safe(dir: &Path) -> Result<()> {
    let gd = must(dir, &["rev-parse", "--absolute-git-dir"], None).await?.text();
    if !same_dir(Path::new(&gd), &dir.join(".git")) {
        bail!("Das Repository des Projektordners liegt woanders ({gd}); ElagER arbeitet nur mit einem eigenen .git-Ordner");
    }
    let o = run(dir, &["config", "--show-scope", "--includes", "--name-only", "--get-regexp", r"^filter\..*\.(clean|smudge|process)$"], None).await?;
    let local: Vec<String> = o
        .text()
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(scope, _)| matches!(*scope, "local" | "worktree"))
        .map(|(_, k)| k.to_string())
        .collect();
    if !local.is_empty() {
        bail!(
            "Das Repository definiert eigene Git-Filter ({}); aus Sicherheitsgründen arbeitet ElagER damit nicht",
            local.join(", ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(tag_name("1.0", "A").unwrap(), "v1.0-A");
        assert_eq!(tag_name("v2.1", "B").unwrap(), "v2.1-B");
        assert_eq!(tag_name(" 3 ", " c ").unwrap(), "v3-c");
        assert!(tag_name("1.0", "").is_err());
        assert!(tag_name("1 0", "A").is_err());
        assert!(tag_name("1..0", "A").is_err());
        assert!(tag_name("1.0", "A/B").is_err());
        assert!(tag_name("1.0.", "A").is_err());
        // the version is stored with its v: 30 characters in all
        assert!(tag_name(&format!("v{}", "1".repeat(30)), "A").is_err());
        assert!(tag_name(&"1".repeat(30), "A").is_ok());
    }

    fn git_available() -> bool {
        std::process::Command::new(program()).arg("--version").output().is_ok_and(|o| o.status.success())
    }

    #[tokio::test]
    async fn init_tag_archive() {
        if !git_available() {
            eprintln!("git fehlt – Test übersprungen");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("Board");
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("Board.kicad_pro"), "{}").unwrap();
        std::fs::write(d.join("Board.kicad_prl"), "{}").unwrap();
        // isolated from the user's git config
        std::env::set_var("GIT_CONFIG_GLOBAL", tmp.path().join("gitconfig"));
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");

        assert!(!state(&d).await.unwrap().repo);
        let first = init(&d, "Tester", "pc", "Ausgangsstand").await.unwrap();
        assert!(init(&d, "Tester", "pc", "x").await.is_err(), "zweites init");
        let st = state(&d).await.unwrap();
        assert!(st.repo && st.changes.is_empty(), "{st:?}");
        assert_eq!(st.head.as_deref(), Some(first.as_str()));
        // the KiCad local state file is ignored
        let files = must(&d, &["ls-files"], None).await.unwrap().text();
        assert!(files.contains("Board.kicad_pro") && !files.contains("kicad_prl"), "{files}");

        // subfolder of a repository: no own repository, no tag
        let sub = d.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let s = state(&sub).await.unwrap();
        assert!(!s.repo && s.parent_repo.is_some());
        assert!(init(&sub, "T", "pc", "x").await.is_err());

        // a damaged .git is neither re-initialised nor deleted
        let broken = tmp.path().join("Kaputt");
        std::fs::create_dir_all(broken.join(".git")).unwrap();
        std::fs::write(broken.join(".git/HEAD"), "Unsinn").unwrap();
        std::fs::write(broken.join(".git/objekt"), "Geschichte").unwrap();
        let e = init(&broken, "T", "pc", "x").await.unwrap_err().to_string();
        assert!(e.contains("beschädigt"), "{e}");
        assert!(broken.join(".git/objekt").is_file());

        // a nested repository's filter driver never runs (git status would recurse)
        let nested = d.join("nested");
        std::fs::create_dir(&nested).unwrap();
        must(&nested, &["init", "-q"], None).await.unwrap();
        let marker = tmp.path().join("RAN");
        must(&nested, &["config", "filter.x.clean", &format!("touch {}", marker.display())], None).await.unwrap();
        std::fs::write(nested.join(".gitattributes"), "* filter=x\n").unwrap();
        std::fs::write(nested.join("f.txt"), "x").unwrap();
        let id = Some(("T".to_string(), "t@pc".to_string()));
        must(&nested, &["-c", "filter.x.clean=cat", "add", "-A"], None).await.unwrap();
        must(&nested, &["-c", "filter.x.clean=cat", "commit", "-q", "-m", "n"], id.as_ref()).await.unwrap();
        // committed in the outer repository as a gitlink, as `init` does with `add -A`
        must(&d, &["add", "nested"], None).await.unwrap();
        must(&d, &["commit", "-q", "-m", "gitlink"], id.as_ref()).await.unwrap();
        std::fs::write(nested.join("f.txt"), "y").unwrap();
        let _ = changes(&d).await;
        let _ = state(&d).await;
        assert!(!marker.exists(), "Filter im verschachtelten Repository ausgeführt");
        must(&d, &["rm", "-q", "--cached", "nested"], None).await.unwrap();
        must(&d, &["commit", "-q", "-m", "ohne gitlink"], id.as_ref()).await.unwrap();
        std::fs::remove_dir_all(&nested).unwrap();

        // dirty tree blocks the tag
        std::fs::write(d.join("neu.txt"), "x").unwrap();
        let e = create_tag(&d, "v1.0-A", "Rev A", "T", "pc").await.unwrap_err().to_string();
        assert!(e.contains("neu.txt"), "{e}");
        std::fs::remove_file(d.join("neu.txt")).unwrap();
        std::fs::remove_dir(&sub).unwrap();

        // sensitive files committed by force never leave through the archive
        std::fs::write(d.join(".env"), "SECRET=1").unwrap();
        std::fs::write(d.join("EleLa.ini"), "Password=x").unwrap();
        must(&d, &["add", "-f", ".env", "EleLa.ini"], None).await.unwrap();
        let id = Some(("T".to_string(), "t@pc".to_string()));
        must(&d, &["commit", "-q", "-m", "secrets"], id.as_ref()).await.unwrap();
        let first = must(&d, &["rev-parse", "HEAD"], None).await.unwrap().text();

        let c = create_tag(&d, "v1.0-A", "Rev A\n\nDetails", "T", "pc").await.unwrap();
        assert_eq!(c, first);
        assert!(create_tag(&d, "v1.0-A", "nochmal", "T", "pc").await.is_err());
        let t = tags(&d).await.unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].name.as_str(), t[0].commit.as_str(), t[0].subject.as_str()), ("v1.0-A", first.as_str(), "Rev A"));
        assert_eq!(tag_commit(&d, "v1.0-A").await.unwrap().as_deref(), Some(first.as_str()));

        let zip = archive_zip(&d, "v1.0-A", "Board-v1.0-A").await.unwrap();
        assert!(zip.starts_with(b"PK"));
        let want: &[u8] = b"Board-v1.0-A/Board.kicad_pro";
        assert!(zip.windows(want.len()).any(|w| w == want));
        assert!(!zip.windows(4).any(|w| w == b".env") && !zip.windows(9).any(|w| w == b"EleLa.ini"), "sensitive files in archive");
        let gi: &[u8] = b"Board-v1.0-A/.gitignore";
        assert!(zip.windows(gi.len()).any(|w| w == gi));
        assert!(archive_zip(&d, "v9-Z", "x").await.is_err());

        // a filter driver in the repository's own config: refused before git could run it
        let marker = tmp.path().join("ran");
        must(&d, &["config", "filter.x.clean", &format!("touch {}", marker.display())], None).await.unwrap();
        std::fs::write(d.join(".gitattributes"), "* filter=x\n").unwrap();
        let e = state(&d).await.unwrap_err().to_string();
        assert!(e.contains("filter.x.clean"), "{e}");
        assert!(archive_zip(&d, "v1.0-A", "x").await.is_err());
        assert!(!marker.exists(), "filter ran");
        must(&d, &["config", "--unset", "filter.x.clean"], None).await.unwrap();
        std::fs::remove_file(d.join(".gitattributes")).unwrap();

        delete_tag(&d, "v1.0-A").await.unwrap();
        assert!(tags(&d).await.unwrap().is_empty());
    }
}
