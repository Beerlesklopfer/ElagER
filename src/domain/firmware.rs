// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Firmware releases of a project (`elager_firmware_release`, extension v18).
//!
//! A project has two repositories: the hardware one is its folder
//! ([`crate::projectgit`], revisions `v<Version>-<Rev>`), the firmware one a bare
//! repository of its own ([`crate::firmwaregit`]). "Firmware freigeben" makes the
//! annotated tag `fw-<x.y.z>` there and records it here with the hardware
//! revisions (`projektversion` rows of the same project) the firmware fits.
//! This module holds the database side; the tag is made by
//! [`crate::firmwaregit::release`]. EleLa's tables stay untouched.

use super::{conflict, invalid, not_found};
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};

pub const TABLE: &str = "elager_firmware_release";
/// Extension version that brings the table.
pub const MIN_DDL_VERSION: i64 = 18;
/// Longest note.
pub const NOTE_MAX: usize = 2000;
/// Most hardware revisions one release may name (the column holds 1000 characters).
pub const HARDWARE_MAX: usize = 50;

/// Whether the release table exists (extension v18).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.elager_ddl_version.is_some_and(|v| v >= MIN_DDL_VERSION) && schema.has_table(TABLE)
}

async fn require(db: &Db) -> Result<()> {
    if !available(&*db.schema().await) {
        return Err(conflict(format!("Die Tabelle {TABLE} fehlt (ElageR-Erweiterung v{MIN_DDL_VERSION} nicht installiert) – ElageR einmal mit beschreibbarer Datenbank starten")));
    }
    Ok(())
}

/// Strict semantic version `x.y.z` (digits only, no leading zeros, no
/// pre-release or build part); a leading `v`/`fw-` is accepted and dropped.
/// Returns the version and its tag `fw-x.y.z`.
pub fn tag_for(version: &str) -> Result<(String, String)> {
    let raw = version.trim();
    let v = raw.strip_prefix("fw-").or_else(|| raw.strip_prefix(['v', 'V'])).unwrap_or(raw);
    let parts: Vec<&str> = v.split('.').collect();
    let ok = parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()) && (p.len() == 1 || !p.starts_with('0')));
    if !ok {
        return Err(invalid(format!("Firmware-Version „{raw}“: erwartet wird Major.Minor.Patch aus Ziffern ohne führende Nullen, z. B. 1.2.0")));
    }
    Ok((v.to_string(), format!("fw-{v}")))
}

/// The project row `id` as the key of a firmware repository: it exists and is
/// the original (not an older version row, which names the current project).
pub async fn original_project(db: &Db, id: i64) -> Result<Row> {
    let p = crate::db::crud::get(db, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if let Some(orig) = p.int("id_id_version") {
        return Err(not_found(format!("Projekt #{id} ist ein älterer Versionsstand – die Firmware gehört zu Projekt #{orig}")));
    }
    if super::projects::trashed(db, &p).await? {
        return Err(super::projects::in_trash(id, p.text("bezeichnung")));
    }
    Ok(p)
}

/// The project's `IDGUID` (empty when it has none): stored with its firmware
/// repository and releases, so that a project ID reused after a delete in EleLa
/// never inherits them.
pub fn project_guid(p: &Row) -> String {
    p.text("idguid").map(|g| g.trim().to_string()).unwrap_or_default()
}

/// A hardware revision a release names.
#[derive(Debug, Clone, Serialize)]
pub struct Hardware {
    /// `projektversion.ID`
    pub id: i64,
    /// "1.0 Rev. A"
    pub label: String,
}

/// One firmware release.
#[derive(Debug, Clone, Serialize)]
pub struct Release {
    pub id: i64,
    pub projekt_id: i64,
    /// `fw-x.y.z`
    pub tag: String,
    pub version: String,
    pub commit: String,
    pub note: Option<String>,
    pub created_by: Option<String>,
    pub created_at: Option<String>,
    /// compatible hardware revisions (a revision deleted since then is left out)
    pub hardware: Vec<Hardware>,
}

/// What "Firmware freigeben" gets.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewRelease {
    /// `x.y.z`
    pub version: String,
    #[serde(default)]
    pub note: Option<String>,
    /// commit (hex, at least 7 digits) or branch to tag; default: tip of `main`
    #[serde(default)]
    pub commit: Option<String>,
    /// compatible hardware revisions (`projektversion` IDs of this project)
    #[serde(default)]
    pub hardware: Vec<i64>,
}

fn parse_ids(s: &str) -> Vec<i64> {
    s.split(',').filter_map(|p| p.trim().parse::<i64>().ok()).collect()
}

/// The hardware revisions (`projektversion`, not deleted) of project `id`: ID → label.
pub async fn revisions(db: &Db, id: i64) -> Result<Vec<Hardware>> {
    Ok(super::revisions::list(db, id).await?.iter().map(|v| Hardware { id: v.int("id").unwrap_or(0), label: super::revisions::label(v) }).collect())
}

/// Releases of project `id`, newest first (needs the original project).
pub async fn list(db: &Db, id: i64) -> Result<Vec<Release>> {
    let p = original_project(db, id).await?;
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let revs = revisions(db, id).await?;
    let rows = db.query(&format!("SELECT * FROM {TABLE} WHERE Projekt_ID = ? ORDER BY Erstellt_Am DESC, ID DESC"), &[Value::Int(id)]).await?;
    let guid = project_guid(&p);
    if rows.iter().any(|r| r.text("projekt_guid").map(|g| g.trim().to_string()).unwrap_or_default() != guid) {
        return Err(conflict(format!(
            "Firmware-Freigaben unter Projekt #{id} gehören zu einem anderen Projekt (ID nach dem Löschen neu vergeben?) – bitte von Hand prüfen"
        )));
    }
    Ok(rows
        .iter()
        .map(|r| Release {
            id: r.int("id").unwrap_or(0),
            projekt_id: id,
            tag: r.text("tag").unwrap_or_default(),
            version: r.text("version").unwrap_or_default(),
            commit: r.text("commit_sha").unwrap_or_default(),
            note: r.text("notiz").filter(|s| !s.is_empty()),
            created_by: r.text("erstellt_von"),
            created_at: r.text("erstellt_am"),
            hardware: parse_ids(&r.text("hardware").unwrap_or_default()).into_iter().filter_map(|h| revs.iter().find(|x| x.id == h).cloned()).collect(),
        })
        .collect())
}

/// Releases of project `id` that name hardware revision `vid` as compatible.
pub async fn compatible(db: &Db, id: i64, vid: i64) -> Result<Vec<Release>> {
    original_project(db, id).await?;
    let v = crate::db::crud::get(db, "projektversion", vid).await?.ok_or_else(|| not_found(format!("Version #{vid} nicht gefunden")))?;
    if v.int("projekt_id") != Some(id) {
        return Err(not_found(format!("Version #{vid} gehört nicht zu Projekt #{id}")));
    }
    Ok(list(db, id).await?.into_iter().filter(|r| r.hardware.iter().any(|h| h.id == vid)).collect())
}

/// Checks a new release before the tag is made: table there, database
/// writable, project the original, version valid and new, note not too long,
/// every hardware revision one of this project's. Returns version, tag and the
/// hardware IDs (deduplicated, in the given order).
pub async fn prepare(db: &Db, id: i64, r: &NewRelease) -> Result<(String, String, Vec<i64>)> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – keine Firmware-Freigabe"));
    }
    require(db).await?;
    // (also refuses releases left by another project under this ID)
    list(db, id).await?;
    let (version, tag) = tag_for(&r.version)?;
    if r.note.as_deref().is_some_and(|n| n.chars().count() > NOTE_MAX) {
        return Err(invalid(format!("Notiz: höchstens {NOTE_MAX} Zeichen")));
    }
    let mut hw: Vec<i64> = Vec::new();
    for h in &r.hardware {
        if !hw.contains(h) {
            hw.push(*h);
        }
    }
    if hw.len() > HARDWARE_MAX {
        return Err(invalid(format!("Höchstens {HARDWARE_MAX} Hardware-Revisionen je Freigabe")));
    }
    let known = revisions(db, id).await?;
    for h in &hw {
        if known.iter().any(|k| k.id == *h) {
            continue;
        }
        let other = crate::db::crud::get(db, "projektversion", *h).await?;
        return Err(invalid(match other.and_then(|o| o.int("projekt_id")) {
            Some(p) => format!("Hardware-Revision #{h} gehört zu Projekt #{p}, nicht zu Projekt #{id}"),
            None => format!("Hardware-Revision #{h} gibt es nicht"),
        }));
    }
    let dup = db.scalar(&format!("SELECT COUNT(*) AS n FROM {TABLE} WHERE Projekt_ID = ? AND Tag = ?"), &[Value::Int(id), Value::Text(tag.clone())]).await?;
    if dup.as_i64().unwrap_or(0) > 0 {
        return Err(conflict(format!("Firmware {tag} ist für Projekt #{id} schon freigegeben")));
    }
    Ok((version, tag, hw))
}

/// Records a release whose tag exists; returns its ID.
#[allow(clippy::too_many_arguments)]
pub async fn insert(db: &Db, actor: &super::Actor, id: i64, guid: &str, version: &str, tag: &str, commit: &str, note: Option<&str>, hardware: &[i64]) -> Result<i64> {
    let hw = hardware.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    let data = crate::data! {
        "projekt_id" => id,
        "projekt_guid" => guid.to_string(),
        "tag" => tag.to_string(),
        "version" => version.to_string(),
        "commit_sha" => commit.to_string(),
        "notiz" => note.map(|n| Value::Text(n.to_string())).unwrap_or(Value::Null),
        "erstellt_von" => actor.user.clone(),
        "erstellt_am" => Value::DateTime(crate::db::value::now()),
        "hardware" => hw,
    };
    let mut tx = db.begin(&actor.user).await?;
    let new_id = crate::db::crud::insert(&mut tx, TABLE, &data).await?;
    tx.commit().await?;
    Ok(new_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(tag_for("1.2.3").unwrap(), ("1.2.3".into(), "fw-1.2.3".into()));
        assert_eq!(tag_for(" v0.10.0 ").unwrap().1, "fw-0.10.0");
        assert_eq!(tag_for("fw-2.0.1").unwrap().1, "fw-2.0.1");
        for bad in ["", "1", "1.2", "1.2.3.4", "01.2.3", "1.02.3", "1.2.03", "1.2.3-rc1", "1.2.3+b", "a.b.c", "1..3", "1.2.", " .1.2", "1.2.3 ", "1.2. 3", "1234567890.0.0", "-1.2.3"] {
            // (a trailing blank is trimmed: "1.2.3 " is fine)
            if bad == "1.2.3 " {
                assert!(tag_for(bad).is_ok());
                continue;
            }
            assert!(tag_for(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_ids("12, 15,x,"), vec![12, 15]);
    }
}
