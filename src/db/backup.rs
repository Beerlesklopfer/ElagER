// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Backup and restore of the whole database as a folder of CSV files
//! (`elager db backup`, `elager db restore`; procedure: `db::ddl_backup`).
//!
//! Folder layout, the same for all three backends:
//!
//! * `<table>.csv` – one per table (all EleLa and all `elager_*` tables except
//!   `elager_temp`), file name in lower case. UTF-8, first line the column
//!   names, records end with `\n`, fields separated by `,`. Every value is
//!   quoted (`"…"`, a `"` inside doubled); NULL is an empty field without
//!   quotes, so it differs from the empty string `""`. Binary values as
//!   `"\x<hex>"` (PostgreSQL's bytea format). Rows in primary key order
//!   (without key: by the row itself), so the same data gives the same file.
//! * `schema.txt` – the schema, one statement per line: `pre` or `post`, a tab,
//!   the statement with backslash, newline, CR and tab escaped as `\\`, `\n`,
//!   `\r`, `\t` (PostgreSQL's COPY text format). `pre` (sequences, functions,
//!   tables) runs before the data is loaded, `post` (constraints, indexes,
//!   foreign keys, views, triggers, sequence and AUTO_INCREMENT states) after,
//!   so no trigger fires on the restored rows. The statements are those of the
//!   backend the backup comes from: a backup is restored into the same kind of
//!   database.
//! * `MANIFEST` – `key=value` lines: `format`, `backend`, `elager_ddl`, `elela`
//!   (`param` ParNr 1), `database`, `created`, one `table=<name>;rows=<n>` per
//!   table, `schema`, and last `complete=1`. Written last: a folder without it
//!   is no complete backup.
//! * `SHA256SUMS` – SHA-256 of every file above (format of `sha256sum`, checked
//!   with `sha256sum -c SHA256SUMS`). SQL cannot compute it over the files the
//!   database server writes, so the CLI adds it after the procedure, when the
//!   folder is readable on its computer; `restore` checks it when present.
//! * SQLite only: `datenbank.sq3`, a consistent copy of the database file
//!   (`VACUUM INTO`); the CSV files are exported from that copy.

use super::{bind_all_my, bind_all_sqlite, Backend, Db, Pool, Value};
use anyhow::{anyhow, bail, Context, Result};
use futures_util::TryStreamExt;
use sha2::{Digest, Sha256};
use sqlx::{Row as _, TypeInfo as _, ValueRef as _};
use std::io::Write as _;
use std::path::{Path, PathBuf};

pub use super::ddl_backup::FORMAT;

pub const MANIFEST: &str = "MANIFEST";
pub const SCHEMA: &str = "schema.txt";
pub const SUMS: &str = "SHA256SUMS";
/// The consistent copy of an SQLite database.
pub const SQLITE_COPY: &str = "datenbank.sq3";
/// The table that is never backed up (upgrade markers, see `guard`).
const SKIP_TABLE: &str = "elager_temp";
/// Extension version that brings the procedure.
pub const PROCEDURE_DDL_VERSION: i64 = 42;

// ---------------------------------------------------------------------------
// Directory argument
// ---------------------------------------------------------------------------

/// Checks the backup folder as the procedure does and returns it without
/// trailing separators: absolute (`/…` or `C:\…`), at most 400 characters, no
/// quotes, backquote, semicolon, control characters or `..` component, not the
/// root folder.
pub fn check_dir(dir: &str) -> Result<String> {
    let bad = || {
        anyhow!(
            "Sicherungsordner „{}“ ist ungültig: nötig ist ein absoluter Pfad ohne Anführungszeichen, Semikolon, Steuerzeichen und „..“",
            dir.escape_debug()
        )
    };
    let b = dir.as_bytes();
    let absolute = dir.starts_with('/') || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\'));
    if !absolute || dir.chars().count() > 400 || dir.chars().any(|c| matches!(c, '\'' | '"' | ';' | '`') || c.is_control()) {
        return Err(bad());
    }
    if dir.split(['/', '\\']).any(|part| part == "..") {
        return Err(bad());
    }
    let d = dir.trim_end_matches(['/', '\\']);
    let db = d.as_bytes();
    if d.is_empty() || (db.len() == 2 && db[0].is_ascii_alphabetic() && db[1] == b':') {
        bail!("Das Wurzelverzeichnis ist kein Sicherungsordner");
    }
    Ok(d.to_string())
}

/// Table names the backup accepts (they become file names).
fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

// ---------------------------------------------------------------------------
// Line format of schema.txt and MANIFEST
// ---------------------------------------------------------------------------

/// Escapes a statement for one line of `schema.txt` (COPY text format).
pub fn escape_line(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c => o.push(c),
        }
    }
    o
}

/// Reverses [`escape_line`] and the other escapes of PostgreSQL's COPY text
/// format (`\b`, `\f`, `\v`); an unknown escape stands for the character itself.
pub fn unescape_line(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            o.push(c);
            continue;
        }
        match it.next() {
            Some('n') => o.push('\n'),
            Some('r') => o.push('\r'),
            Some('t') => o.push('\t'),
            Some('b') => o.push('\u{8}'),
            Some('f') => o.push('\u{c}'),
            Some('v') => o.push('\u{b}'),
            Some(x) => o.push(x),
            None => o.push('\\'),
        }
    }
    o
}

/// When a statement of `schema.txt` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Before the data (sequences, functions, tables).
    Pre,
    /// After the data (constraints, indexes, triggers, states).
    Post,
}

pub fn render_schema(stmts: &[(Phase, String)]) -> String {
    let mut s = String::new();
    for (p, st) in stmts {
        s.push_str(if *p == Phase::Pre { "pre\t" } else { "post\t" });
        s.push_str(&escape_line(st));
        s.push('\n');
    }
    s
}

pub fn parse_schema(text: &str) -> Result<Vec<(Phase, String)>> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (p, st) = line.split_once('\t').ok_or_else(|| anyhow!("{SCHEMA}, Zeile {}: Tabulator fehlt", i + 1))?;
        let phase = match p {
            "pre" => Phase::Pre,
            "post" => Phase::Post,
            other => bail!("{SCHEMA}, Zeile {}: unbekannte Phase „{other}“", i + 1),
        };
        out.push((phase, unescape_line(st)));
    }
    Ok(out)
}

/// Contents of `MANIFEST`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Manifest {
    pub format: u32,
    /// `postgresql`, `mysql` or `sqlite`.
    pub backend: String,
    pub elager_ddl: Option<i64>,
    pub elela: String,
    pub database: String,
    pub created: String,
    /// Table name and number of rows, in file order.
    pub tables: Vec<(String, u64)>,
    pub complete: bool,
}

pub fn backend_key(b: Backend) -> &'static str {
    match b {
        Backend::Sqlite => "sqlite",
        Backend::Postgres => "postgresql",
        Backend::MySql => "mysql",
    }
}

fn backend_label(key: &str) -> &str {
    match key {
        "sqlite" => "SQLite",
        "postgresql" => "PostgreSQL",
        "mysql" => "MySQL/MariaDB",
        other => other,
    }
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest> {
        let mut m = Manifest::default();
        for raw in text.lines() {
            let line = unescape_line(raw.trim_end_matches('\r'));
            if line.trim().is_empty() {
                continue;
            }
            let (k, v) = line.split_once('=').ok_or_else(|| anyhow!("{MANIFEST}: Zeile ohne „=“: {line}"))?;
            match k {
                "format" => m.format = v.parse().with_context(|| format!("{MANIFEST}: format={v}"))?,
                "backend" => m.backend = v.to_string(),
                "elager_ddl" => m.elager_ddl = v.parse().ok(),
                "elela" => m.elela = v.to_string(),
                "database" => m.database = v.to_string(),
                "created" => m.created = v.to_string(),
                "schema" => {}
                "complete" => m.complete = v == "1",
                "table" => {
                    let (name, rows) = v
                        .split_once(";rows=")
                        .ok_or_else(|| anyhow!("{MANIFEST}: Tabellenzeile ohne Zeilenzahl: {line}"))?;
                    if !plain_name(name) {
                        bail!("{MANIFEST}: ungültiger Tabellenname „{name}“");
                    }
                    m.tables.push((name.to_string(), rows.parse().with_context(|| format!("{MANIFEST}: Zeilenzahl von {name}"))?));
                }
                // later format versions may add keys
                _ => {}
            }
        }
        Ok(m)
    }

    pub fn render(&self) -> String {
        let mut s = format!(
            "format={}\nbackend={}\nelager_ddl={}\nelela={}\ndatabase={}\ncreated={}\n",
            self.format,
            self.backend,
            self.elager_ddl.map(|v| v.to_string()).unwrap_or_default(),
            escape_line(&self.elela),
            escape_line(&self.database),
            self.created
        );
        for (t, n) in &self.tables {
            s.push_str(&format!("table={t};rows={n}\n"));
        }
        s.push_str(&format!("schema={SCHEMA}\n"));
        if self.complete {
            s.push_str("complete=1\n");
        }
        s
    }

    pub fn rows(&self) -> u64 {
        self.tables.iter().map(|(_, n)| n).sum()
    }
}

/// File of a table in the folder.
pub fn csv_name(table: &str) -> String {
    format!("{}.csv", table.to_lowercase())
}

// ---------------------------------------------------------------------------
// CSV
// ---------------------------------------------------------------------------

/// One CSV field: NULL empty, everything else quoted.
pub fn csv_field(v: Option<&str>) -> String {
    match v {
        None => String::new(),
        Some(s) => format!("\"{}\"", s.replace('"', "\"\"")),
    }
}

pub fn csv_line(fields: &[Option<String>]) -> String {
    let mut s = fields.iter().map(|f| csv_field(f.as_deref())).collect::<Vec<_>>().join(",");
    s.push('\n');
    s
}

/// Reader of the CSV files written by the backup (see the module docs): an
/// unquoted empty field is NULL. A `\r` right before the end of a record is
/// dropped. Reads record by record from `inner`: only the current record is in
/// memory, not the whole file.
pub struct CsvReader<R> {
    inner: R,
    line: Vec<u8>,
    record: usize,
}

impl<R: std::io::BufRead> CsvReader<R> {
    pub fn new(inner: R) -> Self {
        CsvReader { inner, line: Vec::new(), record: 0 }
    }

    /// Reads the next physical line (with its `\n`) into `self.line`; false at the end.
    fn read_line(&mut self) -> Result<bool> {
        self.line.clear();
        Ok(self.inner.read_until(b'\n', &mut self.line).with_context(|| format!("CSV-Datensatz {} nicht lesbar", self.record))? > 0)
    }

    fn text(&self, bytes: Vec<u8>) -> Result<String> {
        String::from_utf8(bytes).map_err(|_| anyhow!("CSV-Datensatz {}: kein gültiges UTF-8", self.record))
    }

    /// The next record, None at the end.
    pub fn next_record(&mut self) -> Result<Option<Vec<Option<String>>>> {
        if !self.read_line()? {
            return Ok(None);
        }
        self.record += 1;
        let mut fields = Vec::new();
        let mut pos = 0;
        loop {
            // one field
            if self.line.get(pos) == Some(&b'"') {
                pos += 1;
                let mut val = Vec::new();
                loop {
                    match self.line[pos..].iter().position(|&b| b == b'"') {
                        Some(q) => {
                            val.extend_from_slice(&self.line[pos..pos + q]);
                            pos += q + 1;
                            if self.line.get(pos) == Some(&b'"') {
                                val.push(b'"');
                                pos += 1;
                            } else {
                                break;
                            }
                        }
                        None => {
                            // the quoted value goes on in the next line
                            val.extend_from_slice(&self.line[pos..]);
                            pos = 0;
                            if !self.read_line()? {
                                bail!("CSV-Datensatz {}: schließendes Anführungszeichen fehlt", self.record);
                            }
                        }
                    }
                }
                fields.push(Some(self.text(val)?));
            } else {
                let rest = &self.line[pos..];
                let end = rest.iter().position(|&b| b == b',' || b == b'\n').unwrap_or(rest.len());
                let mut v = &rest[..end];
                while let [head @ .., b'\r'] = v {
                    v = head;
                }
                let v = v.to_vec();
                fields.push(if v.is_empty() { None } else { Some(self.text(v)?) });
                pos += end;
            }
            match self.line.get(pos) {
                Some(b',') => pos += 1,
                // read_until stops at the newline: it is the last byte of the line
                Some(b'\n') | None => return Ok(Some(fields)),
                Some(b'\r') if self.line.get(pos + 1) == Some(&b'\n') => return Ok(Some(fields)),
                Some(_) => bail!("CSV-Datensatz {}: Zeichen nach dem schließenden Anführungszeichen", self.record),
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(2 + bytes.len() * 2);
    s.push_str("\\x");
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// `\x<hex>` back to bytes (None if it is no such value).
fn unhex(s: &str) -> Option<Vec<u8>> {
    let h = s.strip_prefix("\\x")?;
    if h.len() % 2 != 0 {
        return None;
    }
    (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok()).collect()
}

// ---------------------------------------------------------------------------
// Checksums
// ---------------------------------------------------------------------------

fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path).with_context(|| format!("{} nicht lesbar", path.display()))?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).with_context(|| format!("{} nicht lesbar", path.display()))?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The files of a complete backup (as named in its manifest).
fn backup_files(m: &Manifest, sqlite_copy: bool) -> Vec<String> {
    let mut v: Vec<String> = m.tables.iter().map(|(t, _)| csv_name(t)).collect();
    v.push(SCHEMA.into());
    if sqlite_copy {
        v.push(SQLITE_COPY.into());
    }
    v.push(MANIFEST.into());
    v
}

/// Creates `path` as a new file, on Unix readable for this user only: never
/// overwrites one and never follows a symbolic link (`O_EXCL`).
fn create_new(path: &Path) -> Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
        .with_context(|| format!("{} nicht anlegbar (existiert die Datei schon?)", path.display()))
}

fn write_new(path: &Path, content: &[u8]) -> Result<()> {
    let mut f = create_new(path)?;
    f.write_all(content).and_then(|_| f.flush()).with_context(|| format!("{} nicht schreibbar", path.display()))
}

/// Writes `SHA256SUMS` over `files` in `dir`.
fn write_sums(dir: &Path, files: &[String]) -> Result<()> {
    let mut s = String::new();
    for f in files {
        s.push_str(&format!("{}  {f}\n", sha256_file(&dir.join(f))?));
    }
    write_new(&dir.join(SUMS), s.as_bytes())
}

/// A backup is read from or written into `path` (folder or file): no symbolic
/// link, and on Unix owned by this user or root and not writable for group or
/// others – otherwise another user could swap or plant files in it.
pub fn check_trusted(path: &Path) -> Result<()> {
    let md = std::fs::symlink_metadata(path).with_context(|| format!("{} nicht lesbar", path.display()))?;
    if md.file_type().is_symlink() {
        bail!("{} ist ein symbolischer Link: Sicherungen werden nur aus echten Ordnern und Dateien gelesen und geschrieben", path.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if md.uid() != 0 && md.uid() != me {
            bail!(
                "{} gehört einem anderen Benutzer (UID {}): nur eigene oder root gehörende Sicherungen werden verwendet, z. B. „chown -R $(id -un) {}“",
                path.display(),
                md.uid(),
                path.display()
            );
        }
        if md.mode() & 0o022 != 0 {
            bail!(
                "{} ist für Gruppe oder alle beschreibbar: so könnte ein anderer Benutzer Dateien unterschieben; „chmod -R go-w {}“",
                path.display(),
                path.display()
            );
        }
    }
    Ok(())
}

/// Checks `SHA256SUMS` (None: there is none).
fn verify_sums(dir: &Path) -> Result<Option<usize>> {
    let path = dir.join(SUMS);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => check_trusted(&path)?,
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("{} nicht lesbar", path.display())),
    };
    let mut n = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let (sum, file) = line.split_once("  ").ok_or_else(|| anyhow!("{SUMS}: Zeile nicht lesbar: {line}"))?;
        let file = file.trim_start_matches('*');
        if file.contains(['/', '\\']) || file == ".." {
            bail!("{SUMS}: Dateiname mit Pfad: {file}");
        }
        check_trusted(&dir.join(file))?;
        let got = sha256_file(&dir.join(file))?;
        if !got.eq_ignore_ascii_case(sum.trim()) {
            bail!("Prüfsumme von {file} stimmt nicht: die Sicherung ist beschädigt oder wurde verändert");
        }
        n += 1;
    }
    Ok(Some(n))
}

// ---------------------------------------------------------------------------
// The backup folder on this computer
// ---------------------------------------------------------------------------

/// The files `--replace` may remove: those the manifest of the earlier backup
/// lists, and the manifest, schema and checksums. Without a readable manifest
/// only the latter three.
fn replaceable_files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = [MANIFEST, SCHEMA, SUMS].map(String::from).to_vec();
    if let Some(m) = std::fs::read_to_string(dir.join(MANIFEST)).ok().and_then(|t| Manifest::parse(&t).ok()) {
        v.extend(backup_files(&m, m.backend == backend_key(Backend::Sqlite)));
    }
    v
}

/// The folder must be empty; with `replace` the files of an earlier backup in
/// it (as its manifest names them) are removed first, the manifest first; any
/// other file stops before anything is removed.
fn ensure_empty(dir: &Path, replace: bool) -> Result<()> {
    let mut names = Vec::new();
    for e in std::fs::read_dir(dir).with_context(|| format!("Sicherungsordner {} nicht lesbar", dir.display()))? {
        names.push(e?.file_name().to_string_lossy().into_owned());
    }
    if names.is_empty() {
        return Ok(());
    }
    if !replace {
        bail!(
            "Sicherungsordner {} ist nicht leer: einen leeren Ordner angeben oder mit --replace die frühere Sicherung darin ersetzen",
            dir.display()
        );
    }
    let known = replaceable_files(dir);
    let foreign: Vec<&String> = names.iter().filter(|n| !known.contains(n)).collect();
    if !foreign.is_empty() {
        bail!(
            "Im Sicherungsordner {} liegen Dateien, die nicht im {MANIFEST} der früheren Sicherung stehen ({}); nichts gelöscht. \
             Reste einer abgebrochenen Sicherung bitte von Hand entfernen",
            dir.display(),
            foreign.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        );
    }
    // the manifest first: an interrupted removal leaves no folder marked complete
    names.sort_by_key(|n| n != MANIFEST);
    for n in names {
        let p = dir.join(&n);
        std::fs::remove_file(&p).with_context(|| format!("{} nicht löschbar", p.display()))?;
    }
    Ok(())
}

/// Is the server's backup folder visible on this computer? A folder this user
/// may not read (e.g. 0750 postgres) counts as not visible: only the database
/// service writes there.
fn visible_here(dir: &Path) -> Result<bool> {
    if !dir.is_dir() {
        return Ok(false);
    }
    match std::fs::read_dir(dir) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Ok(false),
        Err(e) => Err(e).with_context(|| format!("Sicherungsordner {} nicht lesbar", dir.display())),
    }
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).with_context(|| format!("Sicherungsordner {} nicht anlegbar", dir.display()))
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("Sicherungsordner {} nicht anlegbar", dir.display()))
}

// ---------------------------------------------------------------------------
// Backup
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct BackupSummary {
    pub dir: String,
    pub backend: Backend,
    /// The manifest, if the folder is readable here.
    pub manifest: Option<Manifest>,
    /// What the procedure answered (PostgreSQL/MySQL).
    pub answer: Option<String>,
    /// SHA256SUMS written.
    pub sums: bool,
    pub notes: Vec<String>,
}

impl BackupSummary {
    /// The German report for the terminal.
    pub fn report(&self) -> String {
        let mut s = match &self.manifest {
            Some(m) => format!(
                "Sicherung nach {}: {} Tabellen, {} Zeilen ({}, ElagER-Erweiterung {}, EleLa {}).",
                self.dir,
                m.tables.len(),
                m.rows(),
                self.backend.name(),
                m.elager_ddl.map(|v| format!("v{v}")).unwrap_or_else(|| "nicht installiert".into()),
                if m.elela.is_empty() { "?" } else { &m.elela }
            ),
            None => format!("Sicherung auf dem Datenbankserver: {}.", self.answer.as_deref().unwrap_or("fertig")),
        };
        if self.sums {
            s.push_str(&format!("\nPrüfsummen in {SUMS} geschrieben."));
        }
        for n in &self.notes {
            s.push('\n');
            s.push_str(n);
        }
        s
    }
}

/// `elager db backup`: on PostgreSQL and MySQL/MariaDB through the procedure
/// into `dir` on the database server, on SQLite by this process. Read-only:
/// works on a database opened with `--readonly` and while the server runs.
pub async fn backup(db: &Db, dir: &str, replace: bool) -> Result<BackupSummary> {
    let d = check_dir(dir)?;
    let local = PathBuf::from(&d);
    let mut sum = BackupSummary { dir: d.clone(), backend: db.backend, manifest: None, answer: None, sums: false, notes: Vec::new() };
    if db.backend == Backend::Sqlite {
        if std::fs::symlink_metadata(&local).is_ok() {
            check_trusted(&local)?;
            ensure_empty(&local, replace)?;
        }
        create_private_dir(&local)?;
        check_trusted(&local)?;
        let m = sqlite_backup(db, &local).await?;
        write_sums(&local, &backup_files(&m, true))?;
        sum.sums = true;
        sum.manifest = Some(m);
        return Ok(sum);
    }
    match db.schema().await.elager_ddl_version {
        Some(v) if v >= PROCEDURE_DDL_VERSION => {}
        Some(v) => bail!(
            "Die Sicherungsprozedur elager_backup kommt mit der ElagER-Erweiterung v{PROCEDURE_DDL_VERSION}, installiert ist v{v}: \
             ElagER einmal mit Schreibrecht starten oder „elager db install“ ausführen"
        ),
        None => bail!("Die ElagER-Erweiterung ist nicht installiert, damit fehlt die Sicherungsprozedur elager_backup: zuerst „elager db install“"),
    }
    // the folder is on the database server; if it is visible here too, it must be empty
    let visible = visible_here(&local)?;
    if visible {
        ensure_empty(&local, replace)?;
    } else if replace {
        sum.notes.push(format!("--replace: {d} ist auf diesem Rechner nicht sichtbar, dort wurde nichts gelöscht."));
    }
    sum.answer = Some(call_procedure(db, &d).await.map_err(|e| explain(e, db.backend, &d))?);
    match std::fs::read_to_string(local.join(MANIFEST)) {
        Ok(text) => {
            let m = Manifest::parse(&text)?;
            if !m.complete {
                bail!("{MANIFEST} in {d} ist unvollständig: die Sicherung ist nicht fertig geworden");
            }
            match write_sums(&local, &backup_files(&m, false)) {
                Ok(()) => sum.sums = true,
                Err(e) => sum.notes.push(format!("Prüfsummen ({SUMS}) nicht geschrieben: {e:#}")),
            }
            sum.manifest = Some(m);
        }
        Err(_) => sum.notes.push(format!(
            "Der Ordner {d} ist auf diesem Rechner nicht lesbar (anderer Rechner oder nur für den Datenbankdienst lesbar): \
             keine Prüfsummen geschrieben. Auf dem Datenbankserver nachholen mit: cd {d} && sha256sum *.csv {SCHEMA} {MANIFEST} > {SUMS}"
        )),
    }
    Ok(sum)
}

/// Calls the procedure: PostgreSQL in a REPEATABLE READ, READ ONLY transaction
/// (one snapshot, no locks), MySQL/MariaDB outside a transaction (the procedure
/// opens its consistent snapshot itself).
async fn call_procedure(db: &Db, dir: &str) -> Result<String> {
    match &db.pool {
        Pool::Pg(p) => {
            let mut tx = p.begin().await?;
            sqlx::raw_sql("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
            let r: Option<String> = sqlx::query_scalar("SELECT elager_backup($1)").bind(dir).fetch_one(&mut *tx).await?;
            tx.commit().await?;
            Ok(r.unwrap_or_default())
        }
        Pool::My(p) => {
            // detached: the session keeps the procedure's settings, it is closed afterwards
            let mut conn = p.acquire().await?.detach();
            let rows = sqlx::query("CALL elager_backup(?)").bind(dir).fetch_all(&mut conn).await;
            let _ = sqlx::Connection::close(conn).await;
            let rows = rows?;
            Ok(rows
                .first()
                .and_then(|r| r.try_get::<String, _>(0).ok().or_else(|| r.try_get::<Vec<u8>, _>(0).ok().map(|b| String::from_utf8_lossy(&b).into_owned())))
                .unwrap_or_default())
        }
        Pool::Sqlite(_) => unreachable!("SQLite is backed up by the CLI"),
    }
}

/// German explanation of the usual failures of the procedure.
fn explain(e: anyhow::Error, backend: Backend, dir: &str) -> anyhow::Error {
    let (code, number, msg) = e
        .chain()
        .find_map(|c| match c.downcast_ref::<sqlx::Error>() {
            Some(sqlx::Error::Database(d)) => Some((
                d.code().map(|c| c.into_owned()).unwrap_or_default(),
                d.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>().map(|m| m.number()),
                d.message().to_string(),
            )),
            _ => None,
        })
        .unwrap_or_default();
    let lower = msg.to_lowercase();
    let hint = match backend {
        Backend::Postgres => {
            if code == "42883" {
                Some("Die Funktion elager_backup fehlt: „elager db install“ ausführen".to_string())
            } else if lower.contains("pg_write_server_files") || lower.contains("superuser") || lower.contains("permission denied for function") {
                Some("Dem Datenbankbenutzer fehlt das Recht, Dateien auf dem Datenbankserver zu schreiben: als Superuser „GRANT pg_write_server_files TO <benutzer>;“ ausführen (bzw. EXECUTE auf elager_backup)".to_string())
            } else if lower.contains("could not open file") || code == "58P01" {
                Some(format!(
                    "Der Ordner {dir} fehlt auf dem Datenbankserver oder der Datenbankdienst (Benutzer postgres) darf dort nicht schreiben: \
                     anlegen z. B. mit „install -d -o postgres -g postgres -m 0750 {dir}“"
                ))
            } else {
                None
            }
        }
        Backend::MySql => match number {
            _ if lower.contains("max_allowed_packet") => Some(
                "Eine Zeile ist zu lang für max_allowed_packet des Servers (Binärdaten werden als Hex doppelt so lang): \
                 den Wert in der Serverkonfiguration erhöhen (Abschnitt [mysqld], z. B. max_allowed_packet = 1G) und die Sicherung wiederholen"
                    .to_string(),
            ),
            Some(1305) => Some("Die Prozedur elager_backup fehlt: „elager db install“ ausführen".to_string()),
            Some(1045) | Some(1227) | Some(1142) | Some(1370) => Some(
                "Dem Datenbankbenutzer fehlt das Recht FILE (bzw. EXECUTE auf elager_backup): als Administrator „GRANT FILE ON *.* TO '<benutzer>'@'<rechner>';“ ausführen".to_string(),
            ),
            Some(1290) => Some(format!(
                "Der Server schreibt wegen secure_file_priv nur in einen bestimmten Ordner („SELECT @@secure_file_priv;“): {dir} muss dieser Ordner sein oder darin liegen"
            )),
            Some(1086) => Some(format!("In {dir} liegt schon eine Sicherung: MySQL/MariaDB überschreibt keine Dateien, einen leeren Ordner angeben")),
            Some(1) | Some(1004) => Some(format!(
                "Der Ordner {dir} fehlt auf dem Datenbankserver oder der Datenbankdienst (Benutzer mysql) darf dort nicht schreiben: \
                 anlegen z. B. mit „install -d -o mysql -g mysql -m 0750 {dir}“"
            )),
            Some(1568) => Some("CALL elager_backup nicht innerhalb einer offenen Transaktion aufrufen".to_string()),
            _ if lower.contains("errcode: 2") || lower.contains("errcode: 13") => Some(format!(
                "Der Ordner {dir} fehlt auf dem Datenbankserver oder der Datenbankdienst darf dort nicht schreiben"
            )),
            _ => None,
        },
        Backend::Sqlite => None,
    };
    let e = e.context("Sicherung fehlgeschlagen, sie ist unvollständig (kein MANIFEST mit complete=1)");
    match hint {
        Some(h) => e.context(h),
        None => e,
    }
}

/// SQLite: consistent copy with `VACUUM INTO`, then the CSV files, schema and
/// manifest from that copy (one snapshot, the live database is only read once).
async fn sqlite_backup(db: &Db, dir: &Path) -> Result<Manifest> {
    let Pool::Sqlite(p) = &db.pool else { unreachable!() };
    let copy = dir.join(SQLITE_COPY);
    let target = copy.to_str().ok_or_else(|| anyhow!("Pfad {} ist kein UTF-8", copy.display()))?.replace('\'', "''");
    sqlx::raw_sql(&format!("VACUUM INTO '{target}'"))
        .execute(p)
        .await
        .with_context(|| format!("Kopie der SQLite-Datenbank nach {} fehlgeschlagen", copy.display()))?;
    let o = sqlx::sqlite::SqliteConnectOptions::new().filename(&copy).read_only(true);
    let src = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect_with(o).await?;
    let res = sqlite_export(&src, dir).await;
    src.close().await;
    let mut m = res?;
    m.database = db.display_url.clone();
    // the manifest last
    write_new(&dir.join(MANIFEST), m.render().as_bytes())?;
    Ok(m)
}

async fn sqlite_export(src: &sqlx::SqlitePool, dir: &Path) -> Result<Manifest> {
    let objects: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND tbl_name <> ?1 ORDER BY CASE type WHEN 'table' THEN 0 WHEN 'index' THEN 1 WHEN 'view' THEN 2 ELSE 3 END, name",
    )
    .bind(SKIP_TABLE)
    .fetch_all(src)
    .await?;
    let mut schema = Vec::new();
    let mut m = Manifest { format: FORMAT, backend: backend_key(Backend::Sqlite).into(), created: now(), complete: true, ..Default::default() };
    let mut converted = 0usize;
    for (ty, name, _, sql) in &objects {
        let Some(sql) = sql else { continue }; // automatic indexes
        if ty == "table" {
            if !plain_name(name) {
                bail!("Tabellenname „{name}“ wird von der Sicherung nicht unterstützt (nur A-Z, a-z, 0-9 und _)");
            }
            schema.push((Phase::Pre, sql.clone()));
            let (rows, conv) = sqlite_table_csv(src, name, &dir.join(csv_name(name))).await?;
            converted += conv;
            m.tables.push((name.clone(), rows));
        } else {
            schema.push((Phase::Post, sql.clone()));
        }
    }
    let has_seq: Option<(String,)> = sqlx::query_as("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'sqlite_sequence'").fetch_optional(src).await?;
    if has_seq.is_some() {
        let seqs: Vec<(String, i64)> = sqlx::query_as("SELECT name, seq FROM sqlite_sequence ORDER BY name").fetch_all(src).await?;
        for (t, n) in seqs.into_iter().filter(|(t, _)| plain_name(t) && t != SKIP_TABLE) {
            schema.push((Phase::Post, format!("UPDATE sqlite_sequence SET seq = {n} WHERE name = '{t}'")));
            schema.push((Phase::Post, format!("INSERT INTO sqlite_sequence (name, seq) SELECT '{t}', {n} WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = '{t}')")));
        }
    }
    write_new(&dir.join(SCHEMA), render_schema(&schema).as_bytes())?;
    if m.tables.iter().any(|(t, _)| t.eq_ignore_ascii_case("param")) {
        m.elela = sqlx::query_scalar::<_, Option<String>>("SELECT CAST(ValText AS TEXT) FROM param WHERE ParNr = 1").fetch_optional(src).await.ok().flatten().flatten().unwrap_or_default();
    }
    if m.tables.iter().any(|(t, _)| t == "elager_meta") {
        m.elager_ddl = sqlx::query_scalar::<_, Option<i64>>("SELECT val FROM elager_meta WHERE name = 'ddl_version'").fetch_optional(src).await?.flatten();
    }
    if converted > 0 {
        tracing::warn!(
            "{converted} Textwerte waren kein gültiges UTF-8 und stehen in den CSV-Dateien als Windows-1252 gelesen; {SQLITE_COPY} enthält sie unverändert"
        );
    }
    Ok(m)
}

/// One table of the SQLite copy as CSV; returns rows written and texts that
/// were no UTF-8 (read as Windows-1252).
async fn sqlite_table_csv(src: &sqlx::SqlitePool, table: &str, file: &Path) -> Result<(u64, usize)> {
    let info: Vec<(String, i64)> = sqlx::query_as(&format!("SELECT name, pk FROM pragma_table_info('{table}') ORDER BY cid")).fetch_all(src).await?;
    let mut pk: Vec<&(String, i64)> = info.iter().filter(|(_, k)| *k > 0).collect();
    pk.sort_by_key(|(_, k)| *k);
    let quote = |c: &str| format!("\"{}\"", c.replace('"', "\"\""));
    let order = if pk.is_empty() { "rowid".to_string() } else { pk.iter().map(|(c, _)| quote(c)).collect::<Vec<_>>().join(", ") };
    let cols = info.iter().map(|(c, _)| quote(c)).collect::<Vec<_>>().join(", ");
    let mut out = std::io::BufWriter::new(create_new(file)?);
    out.write_all(info.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>().join(",").as_bytes())?;
    out.write_all(b"\n")?;
    let sql = format!("SELECT {cols} FROM \"{table}\" ORDER BY {order}");
    let mut rows = sqlx::query(&sql).fetch(src);
    let (mut n, mut converted) = (0u64, 0usize);
    while let Some(row) = rows.try_next().await? {
        let mut fields: Vec<Option<String>> = Vec::with_capacity(row.columns().len());
        for i in 0..row.columns().len() {
            let raw = row.try_get_raw(i)?;
            if raw.is_null() {
                fields.push(None);
                continue;
            }
            let ty = raw.type_info().name().to_uppercase();
            fields.push(Some(match ty.as_str() {
                "INTEGER" => row.try_get::<i64, _>(i)?.to_string(),
                "REAL" => format!("{:?}", row.try_get::<f64, _>(i)?),
                "BLOB" => hex(&row.try_get::<Vec<u8>, _>(i)?),
                _ => match row.try_get::<String, _>(i) {
                    Ok(s) => s,
                    Err(_) => {
                        // EleLa with "Codierung=ANSI" may have stored Windows-1252
                        converted += 1;
                        let bytes: Vec<u8> = row.try_get_unchecked::<Vec<u8>, _>(i)?;
                        encoding_rs::WINDOWS_1252.decode(&bytes).0.into_owned()
                    }
                },
            }));
        }
        out.write_all(csv_line(&fields).as_bytes())?;
        n += 1;
    }
    out.flush()?;
    Ok((n, converted))
}

fn now() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

// ---------------------------------------------------------------------------
// Restore
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct RestoreSummary {
    pub manifest: Manifest,
    /// Files checked against SHA256SUMS (None: there was none).
    pub checked: Option<usize>,
}

impl RestoreSummary {
    pub fn report(&self, dir: &Path) -> String {
        let m = &self.manifest;
        let mut s = format!(
            "Rücksicherung aus {} abgeschlossen: {} Tabellen, {} Zeilen; alle Zeilenzahlen stimmen mit dem Manifest überein.\n\
             Sicherung vom {} ({}, Datenbank {}, ElagER-Erweiterung {}, EleLa {}).",
            dir.display(),
            m.tables.len(),
            m.rows(),
            m.created,
            backend_label(&m.backend),
            m.database,
            m.elager_ddl.map(|v| format!("v{v}")).unwrap_or_else(|| "nicht installiert".into()),
            if m.elela.is_empty() { "?" } else { &m.elela }
        );
        match self.checked {
            Some(n) => s.push_str(&format!("\nPrüfsummen: {n} Dateien geprüft, alle in Ordnung.")),
            None => s.push_str(&format!("\nKeine Prüfsummen ({SUMS}) in der Sicherung: nur die Zeilenzahlen wurden geprüft.")),
        }
        s
    }
}

/// Reads and checks the manifest of a backup folder.
pub fn read_manifest(dir: &Path) -> Result<Manifest> {
    let path = dir.join(MANIFEST);
    if std::fs::symlink_metadata(&path).is_ok() {
        check_trusted(&path)?;
    }
    let text = std::fs::read_to_string(&path).with_context(|| {
        format!("{} fehlt oder ist nicht lesbar: {} ist keine vollständige ElagER-Sicherung", path.display(), dir.display())
    })?;
    let m = Manifest::parse(&text)?;
    if !m.complete {
        bail!("Die Sicherung in {} ist unvollständig ({MANIFEST} ohne complete=1)", dir.display());
    }
    if m.format != FORMAT {
        bail!("Sicherungsformat {} wird nicht unterstützt (diese ElagER-Version liest Format {FORMAT})", m.format);
    }
    Ok(m)
}

/// `elager db restore`: into an empty database of the same kind only (no
/// table of the backup may exist). Checks the checksums first and the row
/// counts last, before the commit. PostgreSQL and SQLite restore in one
/// transaction; MySQL/MariaDB commits DDL implicitly, so after a failure (also
/// a wrong row count) the database has to be emptied (dropped and created
/// anew) before the next try. The folder and its files must be trusted
/// ([`check_trusted`]).
pub async fn restore(db: &Db, dir: &Path) -> Result<RestoreSummary> {
    if db.readonly {
        bail!("Datenbank ist schreibgeschützt geöffnet (--readonly): Rücksicherung nicht möglich");
    }
    check_trusted(dir)?;
    let m = read_manifest(dir)?;
    if m.backend != backend_key(db.backend) {
        bail!(
            "Die Sicherung stammt aus {}, die Zieldatenbank ist {}: zurückgesichert wird nur in dieselbe Datenbankart",
            backend_label(&m.backend),
            db.backend.name()
        );
    }
    let checked = verify_sums(dir)?;
    for (t, _) in &m.tables {
        let f = dir.join(csv_name(t));
        if std::fs::symlink_metadata(&f).is_err() {
            bail!("{} fehlt: die Sicherung ist unvollständig", f.display());
        }
        check_trusted(&f)?;
        if !f.is_file() {
            bail!("{} ist keine Datei: die Sicherung ist unvollständig", f.display());
        }
    }
    let schema_file = dir.join(SCHEMA);
    if std::fs::symlink_metadata(&schema_file).is_ok() {
        check_trusted(&schema_file)?;
    }
    let schema = parse_schema(&std::fs::read_to_string(&schema_file).with_context(|| format!("{SCHEMA} fehlt in {}", dir.display()))?)?;
    db.reload_schema().await?;
    {
        let s = db.schema().await;
        let existing: Vec<&str> = m.tables.iter().filter(|(t, _)| s.has_table(t)).map(|(t, _)| t.as_str()).collect();
        if !existing.is_empty() {
            bail!(
                "Die Zieldatenbank {} ist nicht leer (vorhanden: {}{}): zurückgesichert wird nur in eine leere, neu angelegte Datenbank",
                db.display_url,
                existing.iter().take(5).copied().collect::<Vec<_>>().join(", "),
                if existing.len() > 5 { ", …" } else { "" }
            );
        }
    }
    let pre: Vec<&str> = schema.iter().filter(|(p, _)| *p == Phase::Pre).map(|(_, s)| s.as_str()).collect();
    let post: Vec<&str> = schema.iter().filter(|(p, _)| *p == Phase::Post).map(|(_, s)| s.as_str()).collect();
    match &db.pool {
        Pool::Pg(p) => restore_pg(p, dir, &m, &pre, &post).await?,
        Pool::My(p) => restore_my(p, dir, &m, &pre, &post).await?,
        Pool::Sqlite(p) => restore_sqlite(p, dir, &m, &pre, &post).await?,
    }
    db.reload_schema().await?;
    Ok(RestoreSummary { manifest: m, checked })
}

fn quote_ident(b: Backend, name: &str) -> String {
    match b {
        Backend::MySql => format!("`{}`", name.replace('`', "``")),
        Backend::Postgres if name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') => name.to_string(),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// A table's CSV file, read record by record.
fn open_csv(dir: &Path, table: &str) -> Result<CsvReader<std::io::BufReader<std::fs::File>>> {
    let f = dir.join(csv_name(table));
    let file = std::fs::File::open(&f).with_context(|| format!("{} nicht lesbar", f.display()))?;
    Ok(CsvReader::new(std::io::BufReader::with_capacity(1 << 16, file)))
}

/// The row count of a restored table against the manifest (before the commit).
fn check_count(table: &str, got: i64, want: u64) -> Result<()> {
    if got != want as i64 {
        bail!("Tabelle {table}: {got} Zeilen zurückgesichert, laut Manifest {want}");
    }
    Ok(())
}

fn count_sql(b: Backend, table: &str) -> String {
    format!("SELECT COUNT(*) FROM {}", quote_ident(b, table))
}

async fn restore_pg(p: &sqlx::PgPool, dir: &Path, m: &Manifest, pre: &[&str], post: &[&str]) -> Result<()> {
    let mut tx = p.begin().await?;
    for s in pre {
        sqlx::raw_sql(s).execute(&mut *tx).await.with_context(|| format!("Schema: {}", first_line(s)))?;
    }
    for (t, want) in &m.tables {
        let header = open_csv(dir, t)?.next_record().with_context(|| csv_name(t))?.unwrap_or_default();
        let cols = header.iter().map(|c| quote_ident(Backend::Postgres, c.as_deref().unwrap_or(""))).collect::<Vec<_>>().join(", ");
        let sql = format!("COPY {} ({cols}) FROM STDIN WITH (FORMAT csv, HEADER true, ENCODING 'UTF8')", quote_ident(Backend::Postgres, t));
        // the file goes to the server in pieces of 1 MiB, never whole in memory
        let path = dir.join(csv_name(t));
        let mut file = std::fs::File::open(&path).with_context(|| format!("{} nicht lesbar", path.display()))?;
        let mut copy = tx.copy_in_raw(&sql).await.with_context(|| format!("Tabelle {t}"))?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = match std::io::Read::read(&mut file, &mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let _ = copy.abort("Rücksicherung abgebrochen").await;
                    return Err(e).with_context(|| format!("{} nicht lesbar", path.display()));
                }
            };
            if let Err(e) = copy.send(&buf[..n]).await {
                let _ = copy.abort("Rücksicherung abgebrochen").await;
                return Err(e).with_context(|| format!("Tabelle {t}"));
            }
        }
        copy.finish().await.with_context(|| format!("Tabelle {t}"))?;
        // the row count inside the transaction: a mismatch commits nothing
        let got: i64 = sqlx::query_scalar(&count_sql(Backend::Postgres, t)).fetch_one(&mut *tx).await?;
        check_count(t, got, *want)?;
    }
    for s in post {
        sqlx::raw_sql(s).execute(&mut *tx).await.with_context(|| format!("Schema: {}", first_line(s)))?;
    }
    // rights are not part of the backup: the procedure stays closed to PUBLIC
    sqlx::raw_sql("DO $d$ BEGIN IF to_regprocedure('elager_backup(text)') IS NOT NULL THEN REVOKE ALL ON FUNCTION elager_backup(text) FROM PUBLIC; END IF; END $d$")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

fn first_line(s: &str) -> String {
    let l = s.lines().next().unwrap_or("");
    if l.chars().count() > 120 {
        format!("{}…", l.chars().take(120).collect::<String>())
    } else {
        l.to_string()
    }
}

/// A connection data rows are inserted on (SQLite in its transaction, MySQL).
enum Conn<'a> {
    Lite(&'a mut sqlx::SqliteConnection),
    My(&'a mut sqlx::MySqlConnection),
}

impl Conn<'_> {
    async fn raw(&mut self, sql: &str) -> Result<()> {
        match self {
            Conn::Lite(c) => sqlx::raw_sql(sql).execute(&mut **c).await.map(|_| ()),
            Conn::My(c) => sqlx::raw_sql(sql).execute(&mut **c).await.map(|_| ()),
        }
        .with_context(|| format!("Schema: {}", first_line(sql)))
    }

    async fn count(&mut self, sql: &str) -> Result<i64> {
        Ok(match self {
            Conn::Lite(c) => sqlx::query_scalar(sql).fetch_one(&mut **c).await?,
            Conn::My(c) => sqlx::query_scalar(sql).fetch_one(&mut **c).await?,
        })
    }

    async fn insert(&mut self, sql: &str, params: Vec<Value>) -> Result<()> {
        match self {
            Conn::Lite(c) => bind_all_sqlite(sqlx::query(sql), params).execute(&mut **c).await.map(|_| ()),
            Conn::My(c) => bind_all_my(sqlx::query(sql), params).execute(&mut **c).await.map(|_| ()),
        }
        .map_err(Into::into)
    }

    /// Columns of `table` that hold bytes (`\x…` in the CSV becomes bytes).
    async fn binary_columns(&mut self, table: &str) -> Result<Vec<String>> {
        Ok(match self {
            Conn::Lite(c) => {
                let cols: Vec<(String, String)> = sqlx::query_as(&format!("SELECT name, type FROM pragma_table_info('{table}')")).fetch_all(&mut **c).await?;
                // BLOB affinity: declared BLOB or no type at all
                cols.into_iter().filter(|(_, t)| t.trim().is_empty() || t.to_uppercase().contains("BLOB")).map(|(n, _)| n.to_lowercase()).collect()
            }
            Conn::My(c) => {
                let cols: Vec<(String,)> = sqlx::query_as(
                    "SELECT CAST(COLUMN_NAME AS CHAR) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? \
                     AND DATA_TYPE IN ('tinyblob', 'blob', 'mediumblob', 'longblob', 'binary', 'varbinary')",
                )
                .bind(table)
                .fetch_all(&mut **c)
                .await?;
                cols.into_iter().map(|(n,)| n.to_lowercase()).collect()
            }
        })
    }
}

/// Loads every table's CSV file with multi-row INSERTs, record by record, and
/// checks its row count against the manifest (SQLite: before the commit).
async fn load_rows(conn: &mut Conn<'_>, backend: Backend, dir: &Path, m: &Manifest) -> Result<()> {
    // SQLite allows 32766 parameters (older versions 999), MySQL 65535
    let max_params = if backend == Backend::Sqlite { 999 } else { 20_000 };
    for (t, want) in &m.tables {
        let file = csv_name(t);
        let mut rd = open_csv(dir, t)?;
        let header: Vec<String> = rd.next_record().with_context(|| file.clone())?.unwrap_or_default().into_iter().map(|c| c.unwrap_or_default()).collect();
        if header.is_empty() {
            check_count(t, conn.count(&count_sql(backend, t)).await?, *want)?;
            continue;
        }
        let binary = conn.binary_columns(t).await?;
        let is_bin: Vec<bool> = header.iter().map(|c| binary.contains(&c.to_lowercase())).collect();
        let head = format!(
            "INSERT INTO {} ({}) VALUES ",
            quote_ident(backend, t),
            header.iter().map(|c| quote_ident(backend, c)).collect::<Vec<_>>().join(", ")
        );
        let one = format!("({})", vec!["?"; header.len()].join(", "));
        let per_batch = (max_params / header.len()).clamp(1, 500);
        let mut params: Vec<Value> = Vec::new();
        let mut rows = 0usize;
        let mut bytes = 0usize;
        let mut line = 1usize;
        loop {
            let rec = rd.next_record().with_context(|| file.clone())?;
            let flush = match &rec {
                None => rows > 0,
                Some(_) => rows >= per_batch || bytes > 4 << 20,
            };
            if flush {
                let sql = format!("{head}{}", vec![one.as_str(); rows].join(", "));
                conn.insert(&sql, std::mem::take(&mut params)).await.with_context(|| format!("Tabelle {t}, Daten bis Zeile {line}"))?;
                rows = 0;
                bytes = 0;
            }
            let Some(rec) = rec else { break };
            line += 1;
            if rec.len() != header.len() {
                bail!("{}: Zeile {line} hat {} statt {} Felder", csv_name(t), rec.len(), header.len());
            }
            for (v, bin) in rec.into_iter().zip(&is_bin) {
                params.push(match v {
                    None => Value::Null,
                    Some(s) => {
                        bytes += s.len();
                        match (*bin).then(|| unhex(&s)).flatten() {
                            Some(b) => Value::Blob(b),
                            None => Value::Text(s),
                        }
                    }
                });
            }
            rows += 1;
        }
        check_count(t, conn.count(&count_sql(backend, t)).await?, *want)?;
    }
    Ok(())
}

async fn restore_sqlite(p: &sqlx::SqlitePool, dir: &Path, m: &Manifest, pre: &[&str], post: &[&str]) -> Result<()> {
    let mut tx = p.begin_with("BEGIN IMMEDIATE").await?;
    {
        let mut c = Conn::Lite(&mut *tx);
        for s in pre {
            c.raw(s).await?;
        }
        load_rows(&mut c, Backend::Sqlite, dir, m).await?;
        for s in post {
            c.raw(s).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn restore_my(p: &sqlx::MySqlPool, dir: &Path, m: &Manifest, pre: &[&str], post: &[&str]) -> Result<()> {
    // own session: foreign keys come after the data, an ID 0 stays 0, the
    // triggers and routines get their sql_mode from schema.txt
    let mut conn = p.acquire().await?.detach();
    let res = async {
        sqlx::raw_sql("SET SESSION FOREIGN_KEY_CHECKS = 0").execute(&mut conn).await?;
        sqlx::raw_sql("SET SESSION sql_mode = 'NO_AUTO_VALUE_ON_ZERO,NO_ENGINE_SUBSTITUTION'").execute(&mut conn).await?;
        let mut c = Conn::My(&mut conn);
        for s in pre {
            c.raw(s).await?;
        }
        load_rows(&mut c, Backend::MySql, dir, m).await?;
        for s in post {
            c.raw(s).await?;
        }
        Ok::<_, anyhow::Error>(())
    }
    .await;
    let _ = sqlx::Connection::close(conn).await;
    // MySQL/MariaDB: the row counts are checked before the end too, but the
    // tables (DDL) are committed already
    res.map_err(|e| {
        e.context("Rücksicherung abgebrochen; MySQL/MariaDB übernimmt Tabellen sofort: die Zieldatenbank löschen, neu anlegen und den Befehl wiederholen")
    })
}

#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
