// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Datasheets of a part or a variant (ElagER extension v11, table
//! `elager_datenblatt`, 1:n).
//!
//! An entry belongs either to a part (valid for all its variants) or to one
//! variant, never both; the owner's IDGUID is stored next to its ID, so an
//! entry left behind by an owner deleted elsewhere never shows up at a new row
//! with the same ID (triggers on `bauteil`/`bauteilvariante` remove them anyway).
//! An entry is either a file stored in the database (`Daten` with name, MIME
//! type, size and SHA-256) or a reference (`Url`: http(s) URL or a path as
//! EleLa stores it). A file downloaded from an http(s) address ([`fetch`])
//! keeps that address in `Url` as its source; it still counts as a file.
//!
//! EleLa's own single datasheet field (`Handbuch` of `bauteil` and
//! `bauteilvariante`) stays as it is: [`import_handbuch`] copies the files it
//! names into the database and never changes the field.

use super::{conflict, invalid, not_found, Actor};
use crate::db::{crud, Db, Row, RowExt, Tx, Value};
use crate::files::{FileAccess, Placeholders};
use anyhow::Result;
use serde::Serialize;
use std::path::PathBuf;

pub const TABLE: &str = "elager_datenblatt";

/// Largest file stored (bytes), the same as an upload into the manuals folder.
pub const MAX_BYTES: usize = crate::files::UPLOAD_MAX;

/// Longest reference (`Url`).
const URL_MAX: usize = 1000;

/// Metadata columns of a list (never `Daten`).
const META: &str = "d.ID, d.Bauteil_ID, d.Variante_ID, d.Bezeichnung, d.Dateiname, d.Mime, d.Groesse, d.Sha256, d.Url, d.Info, d.AendDatum";

/// An entry whose owner still exists (same ID and, where stored, same IDGUID).
pub(crate) const LIVE: &str = "((d.Variante_ID IS NULL AND EXISTS (SELECT 1 FROM bauteil o WHERE o.ID = d.Bauteil_ID \
    AND (d.Bauteil_GUID IS NULL OR d.Bauteil_GUID = o.IDGUID))) \
    OR (d.Variante_ID IS NOT NULL AND d.Bauteil_ID IS NULL AND EXISTS (SELECT 1 FROM bauteilvariante o WHERE o.ID = d.Variante_ID \
    AND (d.Variante_GUID IS NULL OR d.Variante_GUID = o.IDGUID))))";

/// What a datasheet belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// a part: valid for all its variants
    Part(i64),
    Variant(i64),
}

impl Owner {
    /// Exactly one of the two.
    pub fn from_ids(part: Option<i64>, variant: Option<i64>) -> Result<Owner> {
        match (part, variant) {
            (Some(p), None) => Ok(Owner::Part(p)),
            (None, Some(v)) => Ok(Owner::Variant(v)),
            _ => Err(invalid("Genau eines von part_id oder variant_id angeben (Datenblatt des Bauteils oder einer Variante)")),
        }
    }
    fn id(self) -> i64 {
        match self {
            Owner::Part(i) | Owner::Variant(i) => i,
        }
    }
    fn table(self) -> &'static str {
        match self {
            Owner::Part(_) => "bauteil",
            Owner::Variant(_) => "bauteilvariante",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Owner::Part(_) => "Bauteil",
            Owner::Variant(_) => "Variante",
        }
    }
    /// (ID column, GUID column, the other owner's ID column)
    fn cols(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Owner::Part(_) => ("Bauteil_ID", "Bauteil_GUID", "Variante_ID"),
            Owner::Variant(_) => ("Variante_ID", "Variante_GUID", "Bauteil_ID"),
        }
    }
    /// Condition (alias `d`) selecting this owner's entries, with its parameters.
    fn cond(self, guid: &Option<String>) -> (String, Vec<Value>) {
        let (ic, gc, other) = self.cols();
        let mut p = vec![Value::Int(self.id())];
        let g = match guid {
            Some(g) => {
                p.push(Value::Text(g.clone()));
                format!(" AND (d.{gc} IS NULL OR d.{gc} = ?)")
            }
            None => format!(" AND d.{gc} IS NULL"),
        };
        (format!("d.{ic} = ? AND d.{other} IS NULL{g}"), p)
    }
}

/// Extension version that brings the table and its cleanup triggers.
pub const MIN_DDL_VERSION: i64 = 11;

fn require(schema: &crate::db::Schema) -> Result<()> {
    if !available(schema) {
        return Err(conflict(format!("Die Tabelle {TABLE} fehlt (ElagER-Erweiterung v11 nicht installiert)")));
    }
    Ok(())
}

/// Whether the datasheet table exists (extension v11).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.elager_ddl_version.is_some_and(|v| v >= MIN_DDL_VERSION) && schema.has_table(TABLE)
}

/// MIME type from the content (magic bytes) and, for container and text
/// formats, the file name's extension. Never trusts what a client claims; HTML,
/// SVG and other active content end up as `application/octet-stream`.
pub fn detect_mime(b: &[u8], name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if b.starts_with(b"%PDF-") {
        "application/pdf"
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        "image/gif"
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        "image/webp"
    } else if b.starts_with(b"PK\x03\x04") {
        match ext.as_str() {
            "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "odt" => "application/vnd.oasis.opendocument.text",
            "ods" => "application/vnd.oasis.opendocument.spreadsheet",
            _ => "application/zip",
        }
    } else if b.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        match ext.as_str() {
            "xls" => "application/vnd.ms-excel",
            _ => "application/msword",
        }
    } else if matches!(ext.as_str(), "txt" | "md" | "log") && std::str::from_utf8(b).is_ok() && !b.contains(&0) {
        "text/plain"
    } else if ext == "csv" && std::str::from_utf8(b).is_ok() && !b.contains(&0) {
        "text/csv"
    } else {
        "application/octet-stream"
    }
}

/// How a stored file is served.
#[derive(Debug, PartialEq, Eq)]
pub struct Delivery {
    pub content_type: String,
    pub disposition: String,
    /// `Content-Security-Policy: sandbox`: for everything but PDF, whose
    /// built-in viewer (Chrome) does not open in a sandboxed document
    pub sandbox: bool,
}

/// Content-Type and Content-Disposition for serving a stored file: shown in
/// the browser only for PDF, PNG/JPEG/GIF/WebP and plain text, everything else
/// as download (`application/octet-stream`). The file name is RFC 5987 encoded.
pub fn delivery(mime: &str, name: &str) -> Delivery {
    let enc = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC).to_string();
    let (ctype, disp) = match mime {
        "application/pdf" | "image/png" | "image/jpeg" | "image/gif" | "image/webp" => (mime.to_string(), "inline"),
        "text/plain" => ("text/plain; charset=utf-8".to_string(), "inline"),
        _ => ("application/octet-stream".to_string(), "attachment"),
    };
    Delivery { sandbox: ctype != "application/pdf", content_type: ctype, disposition: format!("{disp}; filename*=UTF-8''{enc}") }
}

/// SHA-256 of `b` as lower-case hex.
pub fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// The last segment of a file name as the browser or EleLa gives it, without
/// control characters, at most 255 characters.
fn clean_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = last.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(255).collect();
    if s.is_empty() || s == "." || s == ".." {
        "Datenblatt".into()
    } else {
        s
    }
}

/// A caption from a name: trimmed, empty = None, at most 255 characters.
fn caption(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().chars().take(255).collect::<String>()).filter(|s| !s.is_empty())
}

/// An http(s) URL (else a path).
pub fn is_url(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// Checks a reference: an http(s) URL or a path (`($H)\…`, `\\PDC\…`, `H:\…`,
/// `/…`, `file://…`); no other scheme (`javascript:` …).
fn check_link(raw: &str) -> Result<String> {
    let u = raw.trim().trim_matches('"').trim().to_string();
    if u.is_empty() {
        return Err(invalid("Verweis fehlt: URL oder Pfad angeben"));
    }
    if u.chars().count() > URL_MAX {
        return Err(invalid(format!("Verweis zu lang (höchstens {URL_MAX} Zeichen)")));
    }
    if u.chars().any(|c| c.is_control()) {
        return Err(invalid("Verweis enthält Steuerzeichen"));
    }
    if let Some((scheme, _)) = u.split_once(':') {
        let s = scheme.to_ascii_lowercase();
        let is_scheme = s.len() > 1
            && s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if is_scheme && !matches!(s.as_str(), "http" | "https" | "file") {
            return Err(invalid(format!("Verweis mit „{s}:“ nicht erlaubt: nur http(s)-Adressen oder Dateipfade")));
        }
    }
    Ok(u)
}

/// Datasheets of part `part_id`: its own and those of its variants (variant
/// name in `variante`), metadata only. `art` is `datei` or `link`; a file has
/// its download path in `download`.
pub async fn list(db: &Db, part_id: i64) -> Result<Vec<Row>> {
    if crud::get(db, "bauteil", part_id).await?.is_none() {
        return Err(not_found(format!("Bauteil #{part_id} nicht gefunden")));
    }
    list_of(db, part_id).await
}

/// [`list`] without the check of the part (empty without the table).
pub async fn list_of(db: &Db, part_id: i64) -> Result<Vec<Row>> {
    if !available(&*db.schema().await) {
        return Ok(vec![]);
    }
    let mut rows = db
        .query(
            &format!(
                "SELECT {META}, v.Bezeichnung AS variante FROM {TABLE} d LEFT JOIN bauteilvariante v ON v.ID = d.Variante_ID \
                 WHERE {LIVE} AND ((d.Bauteil_ID = ? AND d.Variante_ID IS NULL) OR v.Bauteil_ID = ?) \
                 ORDER BY CASE WHEN d.Variante_ID IS NULL THEN 0 ELSE 1 END, v.Bezeichnung, d.Variante_ID, d.Bezeichnung, d.ID"
            ),
            &[Value::Int(part_id), Value::Int(part_id)],
        )
        .await?;
    for r in &mut rows {
        decorate(r);
    }
    Ok(rows)
}

/// Adds to each variant row how many datasheets apply to it, from the part's
/// list ([`list_of`]): `datenblaetter_eigen` (its own), `datenblaetter_bauteil`
/// (the part's, valid for all variants) and `datenblaetter` (both together).
pub fn count_per_variant(variants: &mut [Row], sheets: &[Row]) {
    let part_wide = sheets.iter().filter(|s| s.int("variante_id").is_none()).count() as i64;
    for v in variants {
        let id = v.int("id");
        let own = sheets.iter().filter(|s| id.is_some() && s.int("variante_id") == id).count() as i64;
        v.insert("datenblaetter_eigen".into(), Value::Int(own));
        v.insert("datenblaetter_bauteil".into(), Value::Int(part_wide));
        v.insert("datenblaetter".into(), Value::Int(own + part_wide));
    }
}

fn decorate(r: &mut Row) {
    // a stored file has a file name; its Url, if any, is the address it was downloaded from
    let file = r.text("dateiname").is_some();
    r.insert("art".into(), Value::Text(if file { "datei" } else { "link" }.into()));
    let shown = r.text("dateiname").or_else(|| r.text("url")).unwrap_or_default();
    r.insert("kind".into(), Value::Text(crate::files::classify(&shown).into()));
    if file {
        if let Some(id) = r.int("id") {
            r.insert("download".into(), Value::Text(format!("/api/datasheets/{id}/file")));
        }
    }
}

/// One entry (metadata) if its owner still exists.
pub async fn get(db: &Db, id: i64) -> Result<Row> {
    require(&*db.schema().await)?;
    let mut r = db
        .query_one(&format!("SELECT {META} FROM {TABLE} d WHERE d.ID = ? AND {LIVE}"), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Datenblatt #{id} nicht gefunden")))?;
    decorate(&mut r);
    Ok(r)
}

/// A stored file with its MIME type and name.
pub struct FileData {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub name: String,
}

/// The file of entry `id`. A reference has no file (error naming it).
pub async fn get_file(db: &Db, id: i64) -> Result<FileData> {
    require(&*db.schema().await)?;
    let mut r = db
        .query_one(&format!("SELECT d.Daten, d.Mime, d.Dateiname, d.Url FROM {TABLE} d WHERE d.ID = ? AND {LIVE}"), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Datenblatt #{id} nicht gefunden")))?;
    // taken out of the row, not copied: the file may be large
    match r.shift_remove("daten") {
        Some(Value::Blob(b)) => Ok(FileData {
            bytes: b,
            mime: r.text("mime").unwrap_or_else(|| "application/octet-stream".into()),
            name: r.text("dateiname").unwrap_or_else(|| format!("datenblatt-{id}")),
        }),
        _ => Err(invalid(format!("Datenblatt #{id} ist ein Verweis, keine Datei: {}", r.text("url").unwrap_or_default()))),
    }
}

/// Opens a transaction with the owner locked for update: it cannot be deleted
/// meanwhile, and two additions to the same owner run one after the other, so
/// the duplicate check that follows cannot be raced. Returns its IDGUID.
async fn begin_owner(db: &Db, actor: &Actor, owner: Owner) -> Result<(Tx, Option<String>)> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    let row = crud::lock_row(&mut tx, owner.table(), owner.id())
        .await?
        .ok_or_else(|| not_found(format!("{} #{} nicht gefunden", owner.label(), owner.id())))?;
    Ok((tx, row.text("idguid")))
}

/// An entry of this owner with the same content (`Sha256`) or reference (`Url`).
async fn existing(tx: &mut Tx, owner: Owner, guid: &Option<String>, col: &str, val: &str) -> Result<Option<Row>> {
    let (cond, mut p) = owner.cond(guid);
    p.push(Value::Text(val.to_string()));
    tx.query_one(&format!("SELECT d.ID, d.Bezeichnung, d.Dateiname, d.Url FROM {TABLE} d WHERE {cond} AND d.{col} = ?"), &p).await
}

fn owner_data(owner: Owner, guid: Option<String>) -> crud::Data {
    let (ic, gc, _) = owner.cols();
    let mut d = crud::Data::new();
    d.insert(ic.to_lowercase(), Value::Int(owner.id()));
    d.insert(gc.to_lowercase(), guid.map(Value::Text).unwrap_or(Value::Null));
    d
}

fn check_lengths(tx: &Tx, d: &crud::Data) -> Result<()> {
    if let Some(col) = d.iter().find_map(|(k, v)| super::misc::too_long(&tx.schema, TABLE, k, v)) {
        return Err(invalid(format!("Feld {}: höchstens {} Zeichen", col.0, col.1)));
    }
    Ok(())
}

/// Stores a file as datasheet of `owner`. The MIME type is taken from the
/// content; the same file at the same owner is refused. Returns the new ID.
pub async fn add_file(db: &Db, actor: &Actor, owner: Owner, name: &str, bytes: Vec<u8>, bezeichnung: Option<String>) -> Result<i64> {
    if bytes.is_empty() {
        return Err(invalid("Die Datei ist leer"));
    }
    if bytes.len() > MAX_BYTES {
        return Err(invalid(format!("Die Datei ist zu groß ({} MB, höchstens {} MB)", bytes.len() >> 20, MAX_BYTES >> 20)));
    }
    let name = clean_name(name);
    let sha = sha256_hex(&bytes);
    let (mut tx, guid) = begin_owner(db, actor, owner).await?;
    if let Some(r) = existing(&mut tx, owner, &guid, "Sha256", &sha).await? {
        let n = r.text("bezeichnung").or_else(|| r.text("dateiname")).unwrap_or_default();
        return Err(conflict(format!("Diese Datei ist bei {} #{} schon als Datenblatt hinterlegt: „{n}“", owner.label(), owner.id())));
    }
    let id = insert_file(&mut tx, owner, guid, &name, bytes, sha, FileMeta { bezeichnung, ..FileMeta::default() }).await?;
    tx.commit().await?;
    Ok(id)
}

/// Caption, note and source address of a stored file.
#[derive(Default)]
struct FileMeta {
    bezeichnung: Option<String>,
    info: Option<String>,
    /// the http(s) address a downloaded file came from
    source: Option<String>,
}

async fn insert_file(
    tx: &mut Tx,
    owner: Owner,
    guid: Option<String>,
    name: &str,
    bytes: Vec<u8>,
    sha: String,
    meta: FileMeta,
) -> Result<i64> {
    let stem = name.rsplit_once('.').map(|(s, _)| s).filter(|s| !s.is_empty()).unwrap_or(name).to_string();
    let mut d = owner_data(owner, guid);
    d.insert("bezeichnung".into(), Value::Text(caption(meta.bezeichnung).unwrap_or(stem)));
    d.insert("dateiname".into(), Value::Text(name.to_string()));
    d.insert("mime".into(), Value::Text(detect_mime(&bytes, name).into()));
    d.insert("groesse".into(), Value::Int(bytes.len() as i64));
    d.insert("sha256".into(), Value::Text(sha));
    if let Some(u) = meta.source {
        d.insert("url".into(), Value::Text(u));
    }
    if let Some(i) = caption(meta.info) {
        d.insert("info".into(), Value::Text(i));
    }
    check_lengths(tx, &d)?;
    d.insert("daten".into(), Value::Blob(bytes));
    // moved into the statement, not copied
    crud::insert_owned(tx, TABLE, d).await
}

/// Adds a reference (http(s) URL or path) as datasheet of `owner`. The same
/// reference at the same owner is refused. Returns the new ID.
pub async fn add_link(db: &Db, actor: &Actor, owner: Owner, url: &str, bezeichnung: Option<String>, info: Option<String>) -> Result<i64> {
    let url = check_link(url)?;
    let (mut tx, guid) = begin_owner(db, actor, owner).await?;
    if existing(&mut tx, owner, &guid, "Url", &url).await?.is_some() {
        return Err(conflict(format!("Dieser Verweis ist bei {} #{} schon eingetragen", owner.label(), owner.id())));
    }
    let id = insert_link(&mut tx, owner, guid, &url, bezeichnung, info).await?;
    tx.commit().await?;
    Ok(id)
}

async fn insert_link(tx: &mut Tx, owner: Owner, guid: Option<String>, url: &str, bezeichnung: Option<String>, info: Option<String>) -> Result<i64> {
    let last = url.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().filter(|s| !s.is_empty() && !s.ends_with(':')).unwrap_or(url);
    let mut d = owner_data(owner, guid);
    d.insert("bezeichnung".into(), Value::Text(caption(bezeichnung).unwrap_or_else(|| last.chars().take(255).collect())));
    d.insert("url".into(), Value::Text(url.to_string()));
    if let Some(i) = caption(info) {
        d.insert("info".into(), Value::Text(i));
    }
    check_lengths(tx, &d)?;
    crud::insert(tx, TABLE, &d).await
}

// ---------------------------------------------------------------------------
// Download from an http(s) address
// ---------------------------------------------------------------------------

/// Time limit of a whole download (all redirects included).
pub const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// A datasheet file fetched from an address, checked, not yet stored.
#[derive(Debug)]
pub struct Fetched {
    /// the address as given (normalised): stored as source in `Url`
    pub url: String,
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Fetches the file at `url` (http/https only, at most `max` bytes, 5 redirects,
/// [`FETCH_TIMEOUT`] in all) and checks it: a web page (bot block, login page)
/// is refused with its own message, as is anything that is not a datasheet type
/// that would be shown or offered as download (PDF, picture, Office, ZIP, text).
/// Without `allow_internal` (callers without the administration right) targets
/// in internal networks are refused, also after a redirect.
pub async fn fetch(url: &str, max: usize, timeout: std::time::Duration, allow_internal: bool) -> Result<Fetched> {
    let raw = url.trim();
    if raw.chars().count() > URL_MAX {
        return Err(invalid(format!("Adresse zu lang (höchstens {URL_MAX} Zeichen)")));
    }
    let src = crate::httpc::download_url(raw).map_err(|e| invalid(e.to_string()))?;
    // percent-encoding may make it longer: it must still fit into `Url`
    if src.as_str().chars().count() > URL_MAX {
        return Err(invalid(format!("Adresse zu lang (höchstens {URL_MAX} Zeichen, kodiert)")));
    }
    let d = crate::httpc::download(src.as_str(), max, crate::httpc::Opts::timeout(timeout), allow_internal).await.map_err(|e| {
        if e.downcast_ref::<crate::httpc::Internal>().is_some() {
            super::DomainError::Forbidden(e.to_string()).into()
        } else if e.downcast_ref::<crate::httpc::TooLarge>().is_some() {
            invalid(e.to_string())
        } else {
            invalid(format!("Download fehlgeschlagen: {e:#}"))
        }
    })?;
    if d.bytes.is_empty() {
        return Err(invalid("Die Adresse liefert eine leere Datei"));
    }
    if looks_like_html(d.content_type.as_deref(), &d.bytes) {
        return Err(invalid("Die Adresse liefert kein PDF, sondern eine Webseite (vermutlich eine Download-Sperre des Anbieters)"));
    }
    let mut name = d
        .disposition
        .as_deref()
        .and_then(disposition_name)
        .or_else(|| url_name(&d.url))
        .map(|n| clean_name(&n))
        .unwrap_or_else(|| "Datenblatt".into());
    let mime = detect_mime(&d.bytes, &name);
    if mime == "application/octet-stream" {
        return Err(invalid(format!(
            "Die Adresse liefert keine Datenblatt-Datei (PDF, Bild, Office-Dokument, ZIP oder Text erwartet, erhalten: {})",
            d.content_type.as_deref().unwrap_or("unbekannter Typ")
        )));
    }
    if mime == "application/pdf" && !name.to_ascii_lowercase().ends_with(".pdf") {
        // shorten the stem first: the name stays within 255 characters with its extension
        name = name.chars().take(251).collect::<String>() + ".pdf";
    }
    Ok(Fetched { url: src.to_string(), name: clean_name(&name), bytes: d.bytes })
}

/// A web page instead of a file: declared as HTML/XHTML, or its start looks
/// like markup (some servers send pages as `application/octet-stream`).
fn looks_like_html(content_type: Option<&str>, b: &[u8]) -> bool {
    if matches!(content_type, Some("text/html" | "application/xhtml+xml")) && !b.starts_with(b"%PDF-") {
        return true;
    }
    let head = &b[..b.len().min(512)];
    let text = String::from_utf8_lossy(head);
    let t = text.trim_start_matches('\u{feff}').trim_start().to_ascii_lowercase();
    ["<!doctype html", "<html", "<head", "<body", "<script", "<meta", "<title"].iter().any(|p| t.starts_with(p))
        || (t.starts_with("<?xml") && t.contains("<html"))
}

/// The file name of a `Content-Disposition` header: `filename*=UTF-8''…` wins
/// over `filename="…"`.
fn disposition_name(h: &str) -> Option<String> {
    let mut plain = None;
    for part in h.split(';').map(str::trim) {
        let Some((k, v)) = part.split_once('=') else { continue };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        if k == "filename*" {
            // charset'language'percent-encoded
            let enc = v.splitn(3, '\'').nth(2).unwrap_or(v);
            if let Ok(s) = percent_encoding::percent_decode_str(enc).decode_utf8() {
                let s = s.trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        } else if k == "filename" {
            let s = v.trim_matches('"').trim().to_string();
            if !s.is_empty() {
                plain = Some(s);
            }
        }
    }
    plain
}

/// The last path segment of an address, percent-decoded (None without one).
fn url_name(u: &str) -> Option<String> {
    let u = url::Url::parse(u).ok()?;
    let last = u.path_segments()?.rev().find(|s| !s.is_empty())?;
    let s = percent_encoding::percent_decode_str(last).decode_utf8_lossy().trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Search words for the datasheet of part `part_id`: its name, the
/// manufacturer article numbers of its variants (at most three, each once) and
/// `datasheet pdf`.
pub async fn search_query(db: &Db, part_id: i64) -> Result<String> {
    let part = crud::get(db, "bauteil", part_id).await?.ok_or_else(|| not_found(format!("Bauteil #{part_id} nicht gefunden")))?;
    let mut words: Vec<String> = Vec::new();
    if let Some(b) = part.text("bezeichnung").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        words.push(b);
    }
    let rows = db.query("SELECT ArtikelNr FROM bauteilvariante WHERE Bauteil_ID = ? ORDER BY ID", &[Value::Int(part_id)]).await?;
    for nr in rows.iter().filter_map(|r| r.text("artikelnr")).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        let have = words.iter().any(|w| w.to_lowercase().contains(&nr.to_lowercase()));
        if !have && words.len() < 4 {
            words.push(nr);
        }
    }
    if words.is_empty() {
        return Err(invalid(format!("Bauteil #{part_id} hat keine Bezeichnung zum Suchen")));
    }
    words.push("datasheet pdf".into());
    Ok(words.join(" "))
}

/// Candidates tried at most by [`find_pdf`].
pub const FIND_TRIES: usize = 5;
/// Time limit of [`find_pdf`] for all its tries together.
pub const FIND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// The first search hit that downloads as a PDF: the hits (PDF addresses
/// first) go one after the other through [`fetch`]; web pages (download
/// blocks), errors and files that are not PDF are skipped, at most
/// [`FIND_TRIES`] of them and `total` time for all (each try gets what is
/// left, at most [`FETCH_TIMEOUT`]). Each try takes a slot of `slots` only
/// while it runs. Returns the file and the addresses skipped with their reason.
pub async fn find_pdf(
    hits: &[crate::websearch::Hit],
    max: usize,
    total: std::time::Duration,
    allow_internal: bool,
    slots: &tokio::sync::Semaphore,
) -> Result<(Fetched, Vec<(String, String)>)> {
    let deadline = tokio::time::Instant::now() + total;
    let mut skipped = Vec::new();
    for h in hits.iter().take(FIND_TRIES) {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            skipped.push((h.url.clone(), "Zeitlimit der Suche erreicht".to_string()));
            break;
        }
        let r = {
            let _slot = slots.acquire().await?;
            fetch(&h.url, max, left.min(FETCH_TIMEOUT), allow_internal).await
        };
        match r {
            Ok(f) if f.bytes.starts_with(b"%PDF-") => return Ok((f, skipped)),
            Ok(_) => skipped.push((h.url.clone(), "kein PDF".to_string())),
            Err(e) => skipped.push((h.url.clone(), e.to_string())),
        }
    }
    let why = skipped.iter().map(|(u, e)| format!("{u}: {e}")).collect::<Vec<_>>().join("; ");
    Err(invalid(if hits.is_empty() {
        "Die Suche fand keine Treffer".to_string()
    } else {
        format!("Kein herunterladbares PDF unter den ersten {} Treffern ({why})", skipped.len())
    }))
}

/// Stores a fetched file as datasheet of `owner` (as [`add_file`]: MIME type
/// from the content, the same file at the same owner refused); `Url` keeps the
/// address it came from. Returns the new ID.
pub async fn add_fetched(db: &Db, actor: &Actor, owner: Owner, f: Fetched, bezeichnung: Option<String>, info: Option<String>) -> Result<i64> {
    if f.bytes.len() > MAX_BYTES {
        return Err(invalid(format!("Die Datei ist zu groß ({} MB, höchstens {} MB)", f.bytes.len() >> 20, MAX_BYTES >> 20)));
    }
    let name = clean_name(&f.name);
    let sha = sha256_hex(&f.bytes);
    let (mut tx, guid) = begin_owner(db, actor, owner).await?;
    if let Some(r) = existing(&mut tx, owner, &guid, "Sha256", &sha).await? {
        let n = r.text("bezeichnung").or_else(|| r.text("dateiname")).unwrap_or_default();
        return Err(conflict(format!("Diese Datei ist bei {} #{} schon als Datenblatt hinterlegt: „{n}“", owner.label(), owner.id())));
    }
    let meta = FileMeta { bezeichnung, info, source: Some(f.url) };
    let id = insert_file(&mut tx, owner, guid, &name, f.bytes, sha, meta).await?;
    tx.commit().await?;
    Ok(id)
}

/// Locks entry `id` (its owner must still exist).
async fn lock_live(tx: &mut Tx, id: i64) -> Result<()> {
    let live = tx.query_one(&format!("SELECT d.ID FROM {TABLE} d WHERE d.ID = ? AND {LIVE}"), &[Value::Int(id)]).await?;
    // the ID only: the row may hold a large file
    let lock = tx.for_update();
    if live.is_none() || tx.query_one(&format!("SELECT ID FROM {TABLE} WHERE ID = ?{lock}"), &[Value::Int(id)]).await?.is_none() {
        return Err(not_found(format!("Datenblatt #{id} nicht gefunden")));
    }
    Ok(())
}

/// Changes caption and note of entry `id` (None keeps, empty clears).
pub async fn update(db: &Db, actor: &Actor, id: i64, bezeichnung: Option<String>, info: Option<String>) -> Result<()> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    lock_live(&mut tx, id).await?;
    let mut d = crud::Data::new();
    for (col, v) in [("bezeichnung", bezeichnung), ("info", info)] {
        if let Some(s) = v {
            d.insert(col.into(), caption(Some(s)).map(Value::Text).unwrap_or(Value::Null));
        }
    }
    if d.is_empty() {
        return Ok(());
    }
    check_lengths(&tx, &d)?;
    crud::update(&mut tx, TABLE, id, &d).await?;
    tx.commit().await?;
    Ok(())
}

/// Deletes entry `id`.
pub async fn delete(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    lock_live(&mut tx, id).await?;
    crud::delete(&mut tx, TABLE, id).await?;
    tx.commit().await?;
    Ok(())
}

/// Moves the part's own datasheets of `from` to `to` (merging parts).
pub(crate) async fn move_part_entries(tx: &mut Tx, from: i64, to: i64) -> Result<()> {
    if !tx.schema.has_table(TABLE) {
        return Ok(());
    }
    let src = crud::get_tx(tx, "bauteil", from).await?.and_then(|r| r.text("idguid"));
    let dst = crud::get_tx(tx, "bauteil", to).await?.and_then(|r| r.text("idguid"));
    let (cond, p) = Owner::Part(from).cond(&src);
    let ids: Vec<i64> = tx.query(&format!("SELECT d.ID FROM {TABLE} d WHERE {cond}"), &p).await?.iter().filter_map(|r| r.int("id")).collect();
    let set = owner_data(Owner::Part(to), dst);
    for id in ids {
        crud::update(tx, TABLE, id, &set).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Import of EleLa's `Handbuch` files
// ---------------------------------------------------------------------------

/// One row of an import report.
#[derive(Debug, Clone, Serialize)]
pub struct ImportItem {
    /// `bauteil` or `bauteilvariante`
    pub tabelle: &'static str,
    pub id: i64,
    pub bauteil_id: Option<i64>,
    /// part (and variant) name
    pub name: String,
    /// EleLa's `Handbuch` as stored
    pub handbuch: String,
    /// `datei` or `link`
    pub art: &'static str,
    pub groesse: Option<u64>,
    /// why it is not imported
    pub meldung: Option<String>,
}

/// Result of [`import_handbuch`].
#[derive(Debug, Default, Serialize)]
pub struct ImportReport {
    pub dry_run: bool,
    /// rows with a `Handbuch` entry
    pub geprueft: usize,
    /// files stored (dry run: would be stored)
    pub dateien: usize,
    /// references added (dry run: would be added)
    pub links: usize,
    /// bytes of the files stored
    pub bytes: u64,
    /// already in the database (same owner and content or reference)
    pub vorhanden: usize,
    /// what is (or would be) imported
    pub eintraege: Vec<ImportItem>,
    /// what cannot be imported, with the reason
    pub probleme: Vec<ImportItem>,
}

/// Local file of a `Handbuch` path, a regular, non-empty file not too large:
/// (path, size), or the reason why not. Local paths are named only inside the
/// document roots (the rest of the server's file system stays unseen).
fn locate(fa: &FileAccess, raw: &str, ph: &Placeholders) -> std::result::Result<(PathBuf, u64), String> {
    let Some(p) = fa.translate(raw, ph) else {
        return Err("Pfad nicht auflösbar (Platzhalter ohne Wert in EleLa oder keine Pfad-Zuordnung)".into());
    };
    let Ok(c) = std::fs::canonicalize(&p) else {
        return Err("Datei nicht gefunden (Pfad und Pfad-Zuordnungen prüfen)".into());
    };
    if !fa.allowed(&c) {
        return Err(if fa.enabled() {
            "Nicht freigegeben (außerhalb der Dokumentordner)".into()
        } else {
            "Dateizugriff nicht eingerichtet (kein Dokument- oder Handbuch-Ordner)".into()
        });
    }
    let m = std::fs::metadata(&c).map_err(|e| format!("Nicht lesbar: {e}"))?;
    if m.is_dir() {
        return Err(format!("Ist ein Ordner, keine Datei: {}", c.display()));
    }
    // no FIFO, socket or device: reading one could block or never end
    if !m.is_file() {
        return Err(format!("Keine gewöhnliche Datei: {}", c.display()));
    }
    if m.len() == 0 {
        return Err(format!("Datei ist leer: {}", c.display()));
    }
    if m.len() > MAX_BYTES as u64 {
        return Err(format!("Zu groß ({} MB, höchstens {} MB): {}", m.len() >> 20, MAX_BYTES >> 20, c.display()));
    }
    Ok((c, m.len()))
}

/// Copies the datasheets EleLa's `Handbuch` fields name into the database:
/// an http(s) URL becomes a reference, a path is resolved to a local file
/// (placeholders, path maps, document roots as for serving files) and stored.
/// Entries already there (same owner and content or URL) are skipped. The
/// `Handbuch` fields stay unchanged. `dry_run` writes nothing.
pub async fn import_handbuch(db: &Db, actor: &Actor, fa: &FileAccess, dry_run: bool) -> Result<ImportReport> {
    let schema = db.schema().await.clone();
    require(&schema)?;
    if !dry_run && db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – es wird nichts eingelagert"));
    }
    let ph = super::projects::placeholders(db).await?;
    let mut rows: Vec<(Owner, Option<i64>, String, String)> = Vec::new();
    if schema.has_col("bauteil", "handbuch") {
        for r in db.query("SELECT ID, Bezeichnung, Handbuch FROM bauteil WHERE Handbuch IS NOT NULL ORDER BY Bezeichnung, ID", &[]).await? {
            let (Some(id), Some(h)) = (r.int("id"), r.text("handbuch")) else { continue };
            rows.push((Owner::Part(id), Some(id), r.text("bezeichnung").unwrap_or_default(), h));
        }
    }
    if schema.has_col("bauteilvariante", "handbuch") {
        let sql = "SELECT v.ID, v.Bauteil_ID, v.Bezeichnung, v.Handbuch, b.Bezeichnung AS bauteil FROM bauteilvariante v \
                   LEFT JOIN bauteil b ON b.ID = v.Bauteil_ID WHERE v.Handbuch IS NOT NULL ORDER BY b.Bezeichnung, v.Bezeichnung, v.ID";
        for r in db.query(sql, &[]).await? {
            let (Some(id), Some(h)) = (r.int("id"), r.text("handbuch")) else { continue };
            let name = [r.text("bauteil"), r.text("bezeichnung")].into_iter().flatten().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" · ");
            rows.push((Owner::Variant(id), r.int("bauteil_id"), name, h));
        }
    }
    let mut rep = ImportReport { dry_run, ..Default::default() };
    for (owner, bauteil_id, name, raw) in rows {
        let h = raw.trim().to_string();
        if h.is_empty() {
            continue;
        }
        rep.geprueft += 1;
        let mut item = ImportItem {
            tabelle: owner.table(),
            id: owner.id(),
            bauteil_id,
            name,
            handbuch: h.clone(),
            art: if is_url(&h) { "link" } else { "datei" },
            groesse: None,
            meldung: None,
        };
        match import_one(db, actor, fa, &ph, owner, &h, dry_run, &mut item).await {
            Ok(Step::Added) => {
                if item.art == "link" {
                    rep.links += 1;
                } else {
                    rep.dateien += 1;
                    rep.bytes += item.groesse.unwrap_or(0);
                }
                rep.eintraege.push(item);
            }
            Ok(Step::Present) => rep.vorhanden += 1,
            Err(e) => {
                item.meldung = Some(crate::db::user_error(e).to_string());
                rep.probleme.push(item);
            }
        }
    }
    Ok(rep)
}

enum Step {
    Added,
    Present,
}

#[allow(clippy::too_many_arguments)]
async fn import_one(db: &Db, actor: &Actor, fa: &FileAccess, ph: &Placeholders, owner: Owner, h: &str, dry_run: bool, item: &mut ImportItem) -> Result<Step> {
    let guid = crud::get(db, owner.table(), owner.id()).await?.and_then(|r| r.text("idguid"));
    let (cond, p) = owner.cond(&guid);
    if is_url(h) {
        let url = check_link(h)?;
        let mut q = p.clone();
        q.push(Value::Text(url.clone()));
        if db.query_one(&format!("SELECT d.ID FROM {TABLE} d WHERE {cond} AND d.Url = ?"), &q).await?.is_some() {
            return Ok(Step::Present);
        }
        if !dry_run {
            let (mut tx, guid) = begin_owner(db, actor, owner).await?;
            if existing(&mut tx, owner, &guid, "Url", &url).await?.is_some() {
                return Ok(Step::Present);
            }
            insert_link(&mut tx, owner, guid, &url, None, Some("aus EleLa-Handbuch".into())).await?;
            tx.commit().await?;
        }
        return Ok(Step::Added);
    }
    let (fa2, raw, ph2) = (fa.clone(), h.to_string(), ph.clone());
    let (path, size) = tokio::task::spawn_blocking(move || locate(&fa2, &raw, &ph2)).await?.map_err(invalid)?;
    item.groesse = Some(size);
    // the same content has the same size: only then the file must be read to compare
    let mut q = p.clone();
    q.push(Value::Int(size as i64));
    let same_size: Vec<String> = db
        .query(&format!("SELECT d.Sha256 FROM {TABLE} d WHERE {cond} AND d.Groesse = ?"), &q)
        .await?
        .iter()
        .filter_map(|r| r.text("sha256"))
        .collect();
    if dry_run && same_size.is_empty() {
        return Ok(Step::Added);
    }
    let p2 = path.clone();
    // never more than the cap, even if the file grew since it was checked
    let bytes = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
        use std::io::Read;
        let mut b = Vec::new();
        std::fs::File::open(&p2)?.take(MAX_BYTES as u64 + 1).read_to_end(&mut b)?;
        Ok(b)
    })
    .await?
    .map_err(|e| invalid(format!("Nicht lesbar: {e}")))?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid(format!("Zu groß ({} MB, höchstens {} MB)", bytes.len() >> 20, MAX_BYTES >> 20)));
    }
    if bytes.is_empty() {
        return Err(invalid(format!("Datei ist leer: {}", path.display())));
    }
    let sha = sha256_hex(&bytes);
    if same_size.contains(&sha) {
        return Ok(Step::Present);
    }
    if dry_run {
        return Ok(Step::Added);
    }
    let (mut tx, guid) = begin_owner(db, actor, owner).await?;
    if existing(&mut tx, owner, &guid, "Sha256", &sha).await?.is_some() {
        return Ok(Step::Present);
    }
    let name = clean_name(&path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let id = insert_file(&mut tx, owner, guid, &name, bytes, sha, FileMeta::default()).await?;
    crud::update(&mut tx, TABLE, id, &crate::data! {"info" => "aus EleLa-Handbuch"}).await?;
    tx.commit().await?;
    Ok(Step::Added)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";

    pub(crate) async fn part_with_variants(db: &Db, name: &str) -> (i64, i64, i64) {
        let mut tx = db.begin("test").await.unwrap();
        let typ = crud::insert(&mut tx, "tree_typ", &crate::data! {"bezeichnung" => format!("ICs {name}")}).await.unwrap();
        let b = crud::insert(&mut tx, "bauteil", &crate::data! {"bezeichnung" => name, "tree_typ_id" => typ}).await.unwrap();
        let v1 = crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "bezeichnung" => "DIP-8", "smd" => 0, "status" => 0}).await.unwrap();
        let v2 = crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "bezeichnung" => "SO-8", "smd" => 1, "status" => 0}).await.unwrap();
        tx.commit().await.unwrap();
        (b, v1, v2)
    }

    #[test]
    fn mime_and_delivery() {
        assert_eq!(detect_mime(PDF, "x.bin"), "application/pdf");
        assert_eq!(detect_mime(b"\x89PNG\r\n\x1a\n....", "a.pdf"), "image/png");
        assert_eq!(detect_mime(b"RIFF\0\0\0\0WEBPVP8 ", "a"), "image/webp");
        assert_eq!(detect_mime(b"PK\x03\x04rest", "a.docx"), "application/vnd.openxmlformats-officedocument.wordprocessingml.document");
        assert_eq!(detect_mime(b"PK\x03\x04rest", "a.pdf"), "application/zip");
        assert_eq!(detect_mime(b"hallo welt", "liesmich.txt"), "text/plain");
        // a name claiming PDF or text does not make active content harmless
        assert_eq!(detect_mime(b"<html><script>alert(1)</script>", "x.pdf"), "application/octet-stream");
        assert_eq!(detect_mime(b"<svg onload=alert(1)/>", "x.svg"), "application/octet-stream");
        assert_eq!(detect_mime(b"<html>", "x.html"), "application/octet-stream");
        assert_eq!(detect_mime(b"a\0b", "x.txt"), "application/octet-stream");

        let d = delivery("application/pdf", "NE555 Datenblatt.pdf");
        assert_eq!(d.content_type, "application/pdf");
        assert_eq!(d.disposition, "inline; filename*=UTF-8''NE555%20Datenblatt%2Epdf");
        assert!(!d.sandbox, "the PDF viewer does not run in a sandboxed document");
        let txt = delivery("text/plain", "a.txt");
        assert_eq!(txt.content_type, "text/plain; charset=utf-8");
        assert!(txt.sandbox);
        for m in ["image/png", "image/jpeg", "image/gif", "image/webp"] {
            let d = delivery(m, "x");
            assert!(d.disposition.starts_with("inline;") && d.sandbox, "{m}");
        }
        for m in ["text/html", "image/svg+xml", "application/zip", "application/octet-stream", "text/csv", "application/msword"] {
            let d = delivery(m, "x");
            assert_eq!(d.content_type, "application/octet-stream", "{m}");
            assert!(d.disposition.starts_with("attachment;") && d.sandbox, "{m}");
        }
        // quotes, separators and umlauts cannot break out of the header
        assert_eq!(delivery("application/pdf", "a\"b;ä.pdf").disposition, "inline; filename*=UTF-8''a%22b%3B%C3%A4%2Epdf");
    }

    #[test]
    fn ddl_for_all_dialects() {
        use crate::db::{ddl, Backend};
        for (b, blob) in [(Backend::Sqlite, "Daten BLOB"), (Backend::Postgres, "Daten BYTEA"), (Backend::MySql, "Daten LONGBLOB")] {
            let s = ddl::upgrade_statements(b).join(";\n");
            assert!(s.contains("CREATE TABLE IF NOT EXISTS elager_datenblatt") && s.contains(blob), "{b:?}");
            assert!(s.contains("Bauteil_GUID VARCHAR(38)") && s.contains("Variante_GUID VARCHAR(38)") && s.contains("Url VARCHAR(1000)"), "{b:?}");
            assert!(s.contains("elager_datenblatt_bt_cleanup AFTER DELETE ON bauteil "), "{b:?}");
            assert!(s.contains("elager_datenblatt_bv_cleanup AFTER DELETE ON bauteilvariante "), "{b:?}");
            assert!(s.contains("elager_datenblatt_bt_ix") && s.contains("elager_datenblatt_bv_ix"), "{b:?}");
            let un = ddl::uninstall_statements(b, &["bauteil".to_string()], true).join(";\n");
            assert!(un.contains("elager_datenblatt") && !un.contains("DROP TABLE IF EXISTS elager_datenblatt"), "{b:?}");
            if b == Backend::Postgres {
                assert!(!s.contains(ddl::TRY));
            }
        }
    }

    #[test]
    fn links_and_names() {
        assert!(check_link("https://example.com/ne555.pdf").is_ok());
        assert!(check_link(r"($H)\ICs\ne555.pdf").is_ok());
        assert!(check_link(r"\\PDC\Daten\ne555.pdf").is_ok());
        assert!(check_link(r"H:\Daten\ne555.pdf").is_ok());
        assert!(check_link("file:///srv/ne555.pdf").is_ok());
        assert!(check_link("javascript:alert(1)").is_err());
        assert!(check_link("data:text/html,x").is_err());
        assert!(check_link("  ").is_err());
        assert_eq!(clean_name(r"C:\fakepath\ne555.pdf"), "ne555.pdf");
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name(""), "Datenblatt");
    }

    #[tokio::test]
    async fn add_list_get_delete_and_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        assert_eq!(db.schema().await.elager_ddl_version, Some(crate::db::ddl::DDL_VERSION));
        assert!(available(&*db.schema().await));
        let (b, v1, v2) = part_with_variants(&db, "NE555").await;

        let f = add_file(&db, &actor, Owner::Part(b), "ne555.pdf", PDF.to_vec(), None).await.unwrap();
        let fv = add_file(&db, &actor, Owner::Variant(v1), "C:\\x\\dip8.pdf", [PDF, b"x"].concat(), Some("DIP-Gehäuse".into())).await.unwrap();
        let l = add_link(&db, &actor, Owner::Variant(v2), "https://example.com/so8.pdf", None, Some("Hersteller".into())).await.unwrap();

        // the same file at the same owner is refused, at another owner allowed
        let e = add_file(&db, &actor, Owner::Part(b), "kopie.pdf", PDF.to_vec(), None).await.unwrap_err().to_string();
        assert!(e.contains("schon als Datenblatt hinterlegt") && e.contains("ne555"), "{e}");
        let f2 = add_file(&db, &actor, Owner::Variant(v2), "ne555.pdf", PDF.to_vec(), None).await.unwrap();
        assert!(add_link(&db, &actor, Owner::Variant(v2), " https://example.com/so8.pdf ", None, None).await.is_err());
        // exactly one owner; unknown owners; empty and unsafe input
        assert!(Owner::from_ids(Some(b), Some(v1)).is_err());
        assert!(Owner::from_ids(None, None).is_err());
        assert!(add_file(&db, &actor, Owner::Part(999_999), "a.pdf", PDF.to_vec(), None).await.is_err());
        assert!(add_file(&db, &actor, Owner::Part(b), "a.pdf", vec![], None).await.is_err());
        assert!(add_link(&db, &actor, Owner::Part(b), "javascript:alert(1)", None, None).await.is_err());

        let rows = list(&db, b).await.unwrap();
        let ids: Vec<i64> = rows.iter().map(|r| r.int("id").unwrap()).collect();
        assert_eq!(ids[0], f, "the part's own first");
        assert_eq!(ids.len(), 4);
        assert!(ids.contains(&fv) && ids.contains(&l) && ids.contains(&f2));
        assert!(rows.iter().all(|r| !r.contains_key("daten")), "no file data in lists");
        let first = &rows[0];
        assert_eq!(first.text("art").as_deref(), Some("datei"));
        assert_eq!(first.text("mime").as_deref(), Some("application/pdf"));
        assert_eq!(first.int("groesse"), Some(PDF.len() as i64));
        assert_eq!(first.text("sha256").unwrap(), sha256_hex(PDF));
        assert_eq!(first.text("bezeichnung").as_deref(), Some("ne555"));
        assert_eq!(first.text("download"), Some(format!("/api/datasheets/{f}/file")));
        let link = rows.iter().find(|r| r.int("id") == Some(l)).unwrap();
        assert_eq!((link.text("art").as_deref(), link.text("variante").as_deref()), (Some("link"), Some("SO-8")));
        assert!(link.get("download").is_none());
        // a variant entry carries no part ID: it follows its variant
        let raw = crud::get(&db, TABLE, fv).await.unwrap().unwrap();
        assert_eq!((raw.int("bauteil_id"), raw.int("variante_id")), (None, Some(v1)));
        assert_eq!(raw.text("dateiname").as_deref(), Some("dip8.pdf"));
        assert_eq!(raw.text("bezeichnung").as_deref(), Some("DIP-Gehäuse"));
        assert!(raw.text("idguid").is_some());

        let file = get_file(&db, f).await.unwrap();
        assert_eq!((file.bytes.as_slice(), file.mime.as_str(), file.name.as_str()), (PDF, "application/pdf", "ne555.pdf"));
        assert!(get_file(&db, l).await.err().unwrap().to_string().contains("Verweis"));

        update(&db, &actor, f, Some(" Datenblatt TI ".into()), Some("Rev. C".into())).await.unwrap();
        let r = get(&db, f).await.unwrap();
        assert_eq!((r.text("bezeichnung").as_deref(), r.text("info").as_deref()), (Some("Datenblatt TI"), Some("Rev. C")));
        update(&db, &actor, f, None, Some(String::new())).await.unwrap();
        assert_eq!(get(&db, f).await.unwrap().text("info"), None);

        delete(&db, &actor, f2).await.unwrap();
        assert!(get(&db, f2).await.is_err());
        assert!(delete(&db, &actor, f2).await.is_err());

        // deleting a variant (also by EleLa: plain SQL) removes its datasheets
        db.execute_raw(&format!("DELETE FROM bauteilvariante WHERE ID = {v1}")).await.unwrap();
        assert!(crud::get(&db, TABLE, fv).await.unwrap().is_none());
        assert!(crud::get(&db, TABLE, l).await.unwrap().is_some());
        // an entry whose owner's GUID differs (ID handed out again) is not shown
        db.execute_raw(&format!("UPDATE {TABLE} SET Variante_GUID = '{{OTHER}}' WHERE ID = {l}")).await.unwrap();
        assert!(get(&db, l).await.is_err());
        assert_eq!(list(&db, b).await.unwrap().len(), 1);
        // deleting the part through ElagER removes the rest
        crate::domain::parts::delete_part(&db, &actor, b).await.unwrap();
        assert_eq!(db.scalar(&format!("SELECT COUNT(*) FROM {TABLE}"), &[]).await.unwrap().as_i64(), Some(0));
        assert!(list(&db, b).await.is_err());
    }

    /// The part detail counts per variant its own datasheets plus the part's.
    #[tokio::test]
    async fn counts_per_variant_in_part_detail() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let (b, v1, v2) = part_with_variants(&db, "LM358").await;
        let counts = |d: &crate::domain::parts::PartDetail, v: i64| {
            let r = d.varianten.iter().find(|r| r.int("id") == Some(v)).unwrap();
            (r.int("datenblaetter_eigen"), r.int("datenblaetter_bauteil"), r.int("datenblaetter"))
        };
        // none yet: 0 is there, not absent
        let d = crate::domain::parts::part_detail(&db, b).await.unwrap();
        assert_eq!(counts(&d, v1), (Some(0), Some(0), Some(0)));

        add_file(&db, &actor, Owner::Part(b), "lm358.pdf", PDF.to_vec(), None).await.unwrap();
        add_link(&db, &actor, Owner::Variant(v1), "https://example.com/dip8.pdf", None, None).await.unwrap();
        add_link(&db, &actor, Owner::Variant(v1), "https://example.com/dip8-app.pdf", None, None).await.unwrap();
        let d = crate::domain::parts::part_detail(&db, b).await.unwrap();
        assert_eq!(counts(&d, v1), (Some(2), Some(1), Some(3)));
        assert_eq!(counts(&d, v2), (Some(0), Some(1), Some(1)));
        // stale entries are not counted: one whose variant was deleted by plain SQL
        // (as EleLa does) and one whose owner's GUID differs (ID handed out again)
        let mut tx = db.begin("test").await.unwrap();
        let v3 = crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "bezeichnung" => "TSSOP-8", "smd" => 1, "status" => 0}).await.unwrap();
        tx.commit().await.unwrap();
        add_link(&db, &actor, Owner::Variant(v3), "https://example.com/tssop8.pdf", None, None).await.unwrap();
        db.execute_raw(&format!("DELETE FROM bauteilvariante WHERE ID = {v3}")).await.unwrap();
        let stale = add_link(&db, &actor, Owner::Variant(v2), "https://example.com/so8.pdf", None, None).await.unwrap();
        db.execute_raw(&format!("UPDATE {TABLE} SET Variante_GUID = '{{OTHER}}' WHERE ID = {stale}")).await.unwrap();
        let d = crate::domain::parts::part_detail(&db, b).await.unwrap();
        assert!(d.varianten.iter().all(|r| r.int("id") != Some(v3)));
        assert_eq!(counts(&d, v1), (Some(2), Some(1), Some(3)));
        assert_eq!(counts(&d, v2), (Some(0), Some(1), Some(1)));
        // MCP get_part serialises the same rows
        let j = serde_json::to_value(&d).unwrap();
        let v = j["varianten"].as_array().unwrap().iter().find(|x| x["id"] == v2).unwrap();
        assert_eq!((v["datenblaetter"].as_i64(), v["datenblaetter_bauteil"].as_i64()), (Some(1), Some(1)));

        // without the table (EleLa without the extension) the counts are absent, no error
        db.execute_raw(&format!("DROP TABLE {TABLE}")).await.unwrap();
        db.reload_schema().await.unwrap();
        let d = crate::domain::parts::part_detail(&db, b).await.unwrap();
        assert_eq!(counts(&d, v1), (None, None, None));
        assert!(d.datenblaetter.is_empty());
    }

    /// A local HTTP server on 127.0.0.1:0 for the download tests (no internet).
    pub(crate) async fn test_server() -> String {
        use axum::{
            http::header,
            response::{IntoResponse, Redirect},
            routing::get,
            Router,
        };
        let app = Router::new()
            .route("/files/ne555.pdf", get(|| async { ([(header::CONTENT_TYPE, "application/pdf")], PDF) }))
            .route(
                "/download",
                get(|| async { ([(header::CONTENT_TYPE, "application/octet-stream"), (header::CONTENT_DISPOSITION, "attachment; filename=\"alt.pdf\"; filename*=UTF-8''LM358%20Datenblatt")], [PDF, b"lm358"].concat()) }),
            )
            .route("/blocked", get(|| async { ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], "<!DOCTYPE html><html><body>Access denied</body></html>") }))
            .route("/sneaky.pdf", get(|| async { ([(header::CONTENT_TYPE, "application/octet-stream")], "\u{feff}  <html><head><title>Login</title>") }))
            .route("/blob.bin", get(|| async { ([(header::CONTENT_TYPE, "application/octet-stream")], vec![1u8, 2, 3, 4]) }))
            .route("/big-declared", get(|| async { ([(header::CONTENT_TYPE, "application/pdf")], [PDF, &[b'x'; 4096]].concat()) }))
            .route(
                "/big-stream",
                get(|| async {
                    // chunked, no Content-Length: only the streaming limit stops it
                    let chunks = futures_util::stream::iter((0..64).map(|i| Ok::<_, std::io::Error>(bytes::Bytes::from(if i == 0 { PDF.to_vec() } else { vec![b'x'; 1024] }))));
                    ([(header::CONTENT_TYPE, "application/pdf")], axum::body::Body::from_stream(chunks)).into_response()
                }),
            )
            .route("/missing", get(|| async { (axum::http::StatusCode::NOT_FOUND, "nope") }))
            .route("/long-name", get(|| async { ([(header::CONTENT_TYPE, "application/pdf".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}\"", "n".repeat(300)))], PDF) }))
            .route("/r1", get(|| async { Redirect::temporary("/r2") }))
            .route("/r2", get(|| async { Redirect::permanent("files/ne555.pdf") }))
            .route("/loop", get(|| async { Redirect::temporary("/loop") }))
            .route("/to-ftp", get(|| async { Redirect::temporary("ftp://example.invalid/x.pdf") }))
            .route("/to-creds", get(|req: axum::extract::Request| async move {
                let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("").to_string();
                Redirect::temporary(&format!("http://user:pw@{host}/files/ne555.pdf"))
            }))
            .route("/to-internal", get(|| async { Redirect::temporary("http://127.0.0.1:9/files/ne555.pdf") }))
            .route("/slow", get(|| async {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                PDF
            }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[test]
    fn download_names_and_html() {
        assert_eq!(disposition_name("attachment; filename=\"a b.pdf\"").as_deref(), Some("a b.pdf"));
        assert_eq!(disposition_name("attachment; filename=x.pdf; filename*=UTF-8''%C3%A4.pdf").as_deref(), Some("ä.pdf"));
        assert_eq!(disposition_name("inline"), None);
        assert_eq!(url_name("https://x.example/a/NE555%20TI.pdf?x=1").as_deref(), Some("NE555 TI.pdf"));
        assert_eq!(url_name("https://x.example/"), None);
        assert!(looks_like_html(Some("text/html"), b"whatever"));
        assert!(!looks_like_html(Some("text/html"), PDF), "a PDF with a wrong type stays a PDF");
        assert!(looks_like_html(None, b"\n  <!doctype HTML><p>"));
        assert!(looks_like_html(Some("application/pdf"), b"<?xml version=\"1.0\"?><html xmlns=\"x\">"));
        assert!(!looks_like_html(Some("application/pdf"), PDF));
    }

    #[tokio::test]
    async fn fetch_from_local_server() {
        let srv = test_server().await;
        let t = std::time::Duration::from_secs(10);
        let max = 16 * 1024;

        // a PDF: name from the path, the given address as source
        let f = fetch(&format!("{srv}/files/ne555.pdf#page=2"), max, t, true).await.unwrap();
        assert_eq!((f.name.as_str(), f.bytes.as_slice()), ("ne555.pdf", PDF));
        assert_eq!(f.url, format!("{srv}/files/ne555.pdf"), "without fragment");
        // the name from Content-Disposition (filename* wins), .pdf added
        let f = fetch(&format!("{srv}/download"), max, t, true).await.unwrap();
        assert_eq!(f.name, "LM358 Datenblatt.pdf");
        // redirects (relative ones too) are followed, the name comes from the final address
        let f = fetch(&format!("{srv}/r1"), max, t, true).await.unwrap();
        assert_eq!((f.name.as_str(), f.url.as_str()), ("ne555.pdf", format!("{srv}/r1").as_str()));

        // web pages are refused with their own message, also when sent as octet-stream
        for path in ["/blocked", "/sneaky.pdf"] {
            let e = fetch(&format!("{srv}{path}"), max, t, true).await.unwrap_err().to_string();
            assert!(e.contains("kein PDF, sondern eine Webseite"), "{path}: {e}");
        }
        let e = fetch(&format!("{srv}/blob.bin"), max, t, true).await.unwrap_err().to_string();
        assert!(e.contains("keine Datenblatt-Datei"), "{e}");
        // too large: refused by Content-Length or aborted while streaming
        for path in ["/big-declared", "/big-stream"] {
            let e = fetch(&format!("{srv}{path}"), 2048, t, true).await.unwrap_err().to_string();
            assert!(e.contains("zu groß") && e.contains("abgebrochen"), "{path}: {e}");
        }
        // HTTP errors, redirect loops and redirects to other schemes
        let e = fetch(&format!("{srv}/missing"), max, t, true).await.unwrap_err().to_string();
        assert!(e.contains("HTTP 404"), "{e}");
        let e = fetch(&format!("{srv}/loop"), max, t, true).await.unwrap_err().to_string();
        assert!(e.contains("Zu viele Weiterleitungen"), "{e}");
        let e = fetch(&format!("{srv}/to-ftp"), max, t, true).await.unwrap_err().to_string();
        assert!(e.contains("Nur http- und https-Adressen"), "{e}");
        // time limit for the whole download
        let e = fetch(&format!("{srv}/slow"), max, std::time::Duration::from_millis(300), true).await.unwrap_err().to_string();
        assert!(e.contains("Zeitlimit"), "{e}");
        // other schemes and credentials never leave the server
        for bad in ["ftp://example.invalid/a.pdf", "file:///etc/passwd", "javascript:alert(1)", "($H)\\ICs\\a.pdf"] {
            let e = fetch(bad, max, t, true).await.unwrap_err().to_string();
            assert!(e.contains("http") || e.contains("Ungültige Adresse"), "{bad}: {e}");
        }
        let e = fetch(&srv.replace("http://", "http://user:pw@"), max, t, true).await.unwrap_err().to_string();
        assert!(e.contains("Zugangsdaten"), "{e}");
        // also not handed on by a redirect
        let e = fetch(&format!("{srv}/to-creds"), max, t, true).await.unwrap_err().to_string();
        assert!(e.contains("Zugangsdaten"), "{e}");
        // the encoded address must fit into `Url` (1000 characters)
        let long = format!("{srv}/{}", "ä".repeat(400));
        let e = fetch(&long, max, t, true).await.unwrap_err().to_string();
        assert!(e.contains("zu lang"), "{e}");
    }

    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

    /// Without the administration right internal targets are refused: directly,
    /// by name and after a redirect from a public address; with it they work.
    #[tokio::test]
    async fn internal_targets_need_the_admin_right() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
        let srv = test_server().await;
        let t = std::time::Duration::from_secs(10);
        let max = 16 * 1024;
        for ip in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.24.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "224.0.0.1", "255.255.255.255"] {
            assert!(crate::httpc::is_internal(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["::1", "::", "fc00::1", "fd12::1", "fe80::1", "ff02::1", "::ffff:192.168.1.1"] {
            assert!(crate::httpc::is_internal(ip.parse().unwrap()), "{ip}");
        }
        for ip in [IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)), IpAddr::V4(Ipv4Addr::new(100, 128, 0, 1)), IpAddr::V6(Ipv6Addr::new(0x2a00, 0x1450, 0, 0, 0, 0, 0, 1))] {
            assert!(!crate::httpc::is_internal(ip), "{ip}");
        }

        let e = fetch(&format!("{srv}/files/ne555.pdf"), max, t, false).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::Forbidden(_))), "{e}");
        assert!(e.to_string().contains("Adressen im internen Netz darf nur die Verwaltung abrufen"), "{e}");
        let port = srv.rsplit(':').next().unwrap();
        let e = fetch(&format!("http://localhost:{port}/files/ne555.pdf"), max, t, false).await.unwrap_err().to_string();
        assert!(e.contains("internen Netz"), "{e}");
        assert!(fetch(&format!("{srv}/files/ne555.pdf"), max, t, true).await.is_ok());

        // a "public" name (test resolver) is allowed; its redirect into the internal network is not
        let addr: std::net::SocketAddr = srv.trim_start_matches("http://").parse().unwrap();
        crate::httpc::TEST_PUBLIC_HOSTS.with(|h| h.borrow_mut().push(("public.test".into(), addr)));
        let f = fetch(&format!("http://public.test:{port}/files/ne555.pdf"), max, t, false).await.unwrap();
        assert_eq!(f.bytes, PDF);
        // relative redirects stay on the checked public host
        assert!(fetch(&format!("http://public.test:{port}/r1"), max, t, false).await.is_ok());
        let e = fetch(&format!("http://public.test:{port}/to-internal"), max, t, false).await.unwrap_err().to_string();
        assert!(e.contains("internen Netz") && e.contains("127.0.0.1"), "{e}");
        // search hits go through the same check
        let hit = |u: String| crate::websearch::Hit { pdf: true, url: u, title: String::new(), content: String::new() };
        let hits = vec![hit(format!("{srv}/files/ne555.pdf")), hit(format!("http://public.test:{port}/download"))];
        let (f, skipped) = find_pdf(&hits, max, FIND_TIMEOUT, false, &SLOTS).await.unwrap();
        assert_eq!(f.url, format!("http://public.test:{port}/download"));
        assert!(skipped[0].1.contains("internen Netz"), "{skipped:?}");
        crate::httpc::TEST_PUBLIC_HOSTS.with(|h| h.borrow_mut().clear());
    }

    /// find_pdf keeps to its overall time limit and long names stay within 255 characters.
    #[tokio::test]
    async fn find_pdf_deadline_and_long_names() {
        let srv = test_server().await;
        let hit = |u: String| crate::websearch::Hit { pdf: true, url: u, title: String::new(), content: String::new() };
        let hits: Vec<_> = (0..5).map(|_| hit(format!("{srv}/slow"))).collect();
        let started = std::time::Instant::now();
        let e = find_pdf(&hits, 16 * 1024, std::time::Duration::from_millis(600), true, &SLOTS).await.unwrap_err().to_string();
        assert!(started.elapsed() < std::time::Duration::from_secs(3), "{:?}", started.elapsed());
        assert!(e.contains("Zeitlimit"), "{e}");
        let f = fetch(&format!("{srv}/long-name"), 16 * 1024, std::time::Duration::from_secs(10), true).await.unwrap();
        assert!(f.name.ends_with(".pdf") && f.name.chars().count() == 255, "{}", f.name.chars().count());
    }

    #[tokio::test]
    async fn fetched_file_is_stored_with_source() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let (b, v1, _) = part_with_variants(&db, "NE555").await;
        let srv = test_server().await;
        let url = format!("{srv}/files/ne555.pdf");
        let f = fetch(&url, MAX_BYTES, FETCH_TIMEOUT, true).await.unwrap();
        let id = add_fetched(&db, &actor, Owner::Part(b), f, None, Some("TI".into())).await.unwrap();
        let r = get(&db, id).await.unwrap();
        assert_eq!(r.text("art").as_deref(), Some("datei"), "a downloaded file counts as file");
        assert_eq!(r.text("url"), Some(url.clone()));
        assert_eq!(r.text("mime").as_deref(), Some("application/pdf"));
        assert_eq!(r.text("sha256").unwrap(), sha256_hex(PDF));
        assert_eq!((r.text("bezeichnung").as_deref(), r.text("info").as_deref()), (Some("ne555"), Some("TI")));
        assert_eq!(r.int("groesse"), Some(PDF.len() as i64));
        assert_eq!(get_file(&db, id).await.unwrap().bytes, PDF);
        // the same file again (also by another address) is refused
        let again = fetch(&format!("{srv}/r1"), MAX_BYTES, FETCH_TIMEOUT, true).await.unwrap();
        let e = add_fetched(&db, &actor, Owner::Part(b), again, None, None).await.unwrap_err().to_string();
        assert!(e.contains("schon als Datenblatt hinterlegt"), "{e}");

        // search words from the part; the first hit that downloads as PDF wins
        db.execute_raw(&format!("UPDATE bauteilvariante SET ArtikelNr = 'NE555P' WHERE ID = {v1}")).await.unwrap();
        assert_eq!(search_query(&db, b).await.unwrap(), "NE555 NE555P datasheet pdf");
        let hit = |u: String| crate::websearch::Hit { pdf: crate::websearch::is_pdf_url(&u), url: u, title: String::new(), content: String::new() };
        let hits = vec![hit(format!("{srv}/blocked")), hit(format!("{srv}/blob.bin")), hit(format!("{srv}/download"))];
        let (f, skipped) = find_pdf(&hits, MAX_BYTES, FIND_TIMEOUT, true, &SLOTS).await.unwrap();
        assert_eq!(f.url, format!("{srv}/download"));
        assert_eq!(skipped.len(), 2);
        assert!(skipped[0].1.contains("Webseite"), "{skipped:?}");
        let e = find_pdf(&hits[..2], MAX_BYTES, FIND_TIMEOUT, true, &SLOTS).await.unwrap_err().to_string();
        assert!(e.contains("Kein herunterladbares PDF"), "{e}");
        assert!(find_pdf(&[], MAX_BYTES, FIND_TIMEOUT, true, &SLOTS).await.unwrap_err().to_string().contains("keine Treffer"));
    }

    #[tokio::test]
    async fn part_delete_by_sql_and_merge() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let (b, _, _) = part_with_variants(&db, "NE555").await;
        let (b2, _, _) = part_with_variants(&db, "LM555").await;
        let f = add_file(&db, &actor, Owner::Part(b), "a.pdf", PDF.to_vec(), None).await.unwrap();
        // merging moves the part's own datasheets along
        crate::domain::parts::merge_part(&db, &actor, b, b2).await.unwrap();
        assert_eq!(list(&db, b2).await.unwrap().iter().filter(|r| r.int("id") == Some(f)).count(), 1);
        assert!(list(&db, b).await.unwrap().is_empty());
        db.execute_raw(&format!("DELETE FROM bauteil WHERE ID = {b2}")).await.unwrap();
        assert!(crud::get(&db, TABLE, f).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn import_dry_run_then_run() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let (b, v1, v2) = part_with_variants(&db, "NE555").await;
        let docs = dir.path().join("handbuch");
        std::fs::create_dir_all(docs.join("ICs")).unwrap();
        std::fs::write(docs.join("ICs").join("ne555.pdf"), PDF).unwrap();
        let fa = FileAccess::default().with_handbuch(&docs).unwrap();
        let mut tx = db.begin("test").await.unwrap();
        crud::update(&mut tx, "bauteil", b, &crate::data! {"handbuch" => r"($H)\ICs\ne555.pdf"}).await.unwrap();
        crud::update(&mut tx, "bauteilvariante", v1, &crate::data! {"handbuch" => "https://example.com/dip8.pdf"}).await.unwrap();
        crud::update(&mut tx, "bauteilvariante", v2, &crate::data! {"handbuch" => r"($H)\ICs\fehlt.pdf"}).await.unwrap();
        tx.commit().await.unwrap();
        let handbuch = |db: Db| async move {
            (
                crud::get(&db, "bauteil", b).await.unwrap().unwrap().text("handbuch"),
                crud::get(&db, "bauteilvariante", v1).await.unwrap().unwrap().text("handbuch"),
                crud::get(&db, "bauteilvariante", v2).await.unwrap().unwrap().text("handbuch"),
            )
        };
        let before = handbuch(db.clone()).await;

        let dry = import_handbuch(&db, &actor, &fa, true).await.unwrap();
        assert_eq!((dry.geprueft, dry.dateien, dry.links, dry.vorhanden, dry.probleme.len()), (3, 1, 1, 0, 1), "{dry:?}");
        assert!(dry.probleme[0].meldung.as_deref().unwrap().contains("nicht gefunden"), "{dry:?}");
        assert_eq!(dry.probleme[0].tabelle, "bauteilvariante");
        assert_eq!(db.scalar(&format!("SELECT COUNT(*) FROM {TABLE}"), &[]).await.unwrap().as_i64(), Some(0), "dry run writes nothing");

        let run = import_handbuch(&db, &actor, &fa, false).await.unwrap();
        assert_eq!((run.dateien, run.links, run.vorhanden, run.bytes), (1, 1, 0, PDF.len() as u64), "{run:?}");
        let rows = list(&db, b).await.unwrap();
        assert_eq!(rows.len(), 2);
        let file = rows.iter().find(|r| r.text("art").as_deref() == Some("datei")).unwrap();
        assert_eq!((file.int("bauteil_id"), file.text("dateiname").as_deref()), (Some(b), Some("ne555.pdf")));
        assert_eq!(get_file(&db, file.int("id").unwrap()).await.unwrap().bytes, PDF);
        let link = rows.iter().find(|r| r.text("art").as_deref() == Some("link")).unwrap();
        assert_eq!((link.int("variante_id"), link.text("url").as_deref()), (Some(v1), Some("https://example.com/dip8.pdf")));
        // EleLa's field stays as it was
        assert_eq!(handbuch(db.clone()).await, before);

        // a second run (and dry run) finds everything there
        for dry_run in [true, false] {
            let again = import_handbuch(&db, &actor, &fa, dry_run).await.unwrap();
            assert_eq!((again.dateien, again.links, again.vorhanden, again.probleme.len()), (0, 0, 2, 1), "{again:?}");
        }
        assert_eq!(list(&db, b).await.unwrap().len(), 2);
        // a file outside the document roots is not read
        let outside = dir.path().join("geheim.pdf");
        std::fs::write(&outside, PDF).unwrap();
        let mut tx = db.begin("test").await.unwrap();
        crud::update(&mut tx, "bauteilvariante", v2, &crate::data! {"handbuch" => outside.to_string_lossy().to_string()}).await.unwrap();
        tx.commit().await.unwrap();
        let rep = import_handbuch(&db, &actor, &fa, false).await.unwrap();
        assert_eq!(rep.dateien, 0);
        assert!(rep.probleme[0].meldung.as_deref().unwrap().contains("Nicht freigegeben"), "{rep:?}");
        // the path outside the roots is not named
        assert!(!rep.probleme[0].meldung.as_deref().unwrap().contains("geheim"), "{rep:?}");
        // an empty file and a FIFO are reported, not read
        std::fs::write(docs.join("ICs").join("leer.pdf"), b"").unwrap();
        let mut tx = db.begin("test").await.unwrap();
        crud::update(&mut tx, "bauteilvariante", v2, &crate::data! {"handbuch" => r"($H)\ICs\leer.pdf"}).await.unwrap();
        tx.commit().await.unwrap();
        let rep = import_handbuch(&db, &actor, &fa, true).await.unwrap();
        assert!(rep.probleme[0].meldung.as_deref().unwrap().contains("leer"), "{rep:?}");
        #[cfg(unix)]
        {
            let fifo = docs.join("ICs").join("fifo.pdf");
            let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            let mut tx = db.begin("test").await.unwrap();
            crud::update(&mut tx, "bauteilvariante", v2, &crate::data! {"handbuch" => r"($H)\ICs\fifo.pdf"}).await.unwrap();
            tx.commit().await.unwrap();
            let rep = import_handbuch(&db, &actor, &fa, false).await.unwrap();
            assert!(rep.probleme[0].meldung.as_deref().unwrap().contains("Keine gewöhnliche Datei"), "{rep:?}");
        }
    }
}
