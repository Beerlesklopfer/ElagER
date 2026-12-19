// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The bill of materials of a variant line (extension v30).
//!
//! - **Main line:** its BOM stays EleLa's `projektpos` (with versions, EleLa's
//!   frozen state, positions edited one by one).
//! - **Variant:** its own positions in `elager_linienpos`, imported like the
//!   main line's ([`super::projects::import_bom`] with `line`): from the
//!   schematic of the variant's branch head (the read-only copy of
//!   [`super::lineview`]), an uploaded schematic or a CSV. Availability,
//!   summed BOM, ordering missing parts and production use them
//!   ([`super::projects::Source`]). Positions can be linked to a part variant
//!   and deleted one by one; a new import (replace) brings the schematic's
//!   state again.
//! - **Frozen variant** (released revision): its positions are not changed.
//! - **Deleting a variant** removes its positions ([`remove_line`]).

use super::projects::{BomLine, Source};
use super::{conflict, invalid, not_found, variants, Actor};
use crate::db::{crud, Db, Row, RowExt, Tx, Value};
use anyhow::Result;

pub const TABLE: &str = "elager_linienpos";
/// Extension version that brings the table.
pub const MIN_DDL_VERSION: i64 = crate::db::ddl::LINE_BOM_DDL_VERSION;

/// Whether the table exists.
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.elager_ddl_version.is_some_and(|v| v >= MIN_DDL_VERSION) && schema.has_table(TABLE)
}

fn unavailable() -> anyhow::Error {
    conflict(format!("Stücklisten je Variante brauchen die ElagER-Erweiterung v{MIN_DDL_VERSION} – ElagER einmal mit beschreibbarer Datenbank starten"))
}

/// A line given in a request: None (not given) stays None; a given line must
/// be a name (`main` or a variant) – an empty one is refused, never taken
/// for the main line.
pub fn line_param(line: Option<&str>) -> Result<Option<&str>> {
    match line {
        None => Ok(None),
        Some(l) if l.trim().is_empty() => Err(invalid("Linie: main oder der Name einer Variante angeben (leer ist nicht erlaubt)")),
        Some(l) => Ok(Some(l.trim())),
    }
}

/// The BOM of line `line` of project `id`: main for None or `main`, else the
/// variant of that name; an empty name is refused ([`line_param`]).
pub async fn source(db: &Db, id: i64, line: Option<&str>) -> Result<Source> {
    let line = line_param(line)?;
    if variants::is_main(line) {
        return Ok(Source::Main);
    }
    let l = variants::find(db, id, line).await?;
    if !available(&*db.schema().await) {
        return Err(unavailable());
    }
    let row = l.id.ok_or_else(|| not_found(format!("Die Variante {} hat keinen Eintrag", l.name)))?;
    Ok(Source::Line { row, frozen: l.frozen_version_id.is_some(), name: l.name })
}

fn line_of(src: &Source) -> Result<(i64, &str)> {
    match src {
        Source::Line { row, name, .. } => Ok((*row, name.as_str())),
        Source::Main => Err(invalid("Die Stückliste der Hauptlinie steht in den Projektpositionen")),
    }
}

/// Refused while the database is read-only or the variant frozen.
fn editable(db: &Db, src: &Source) -> Result<()> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – Stückliste nicht änderbar"));
    }
    if let Source::Line { name, frozen: true, .. } = src {
        return Err(conflict(format!("Die Variante {name} ist eingefroren (freigegebene Revision) – ihre Stückliste bleibt, wie sie ist")));
    }
    Ok(())
}

/// The variant row still there and not frozen meanwhile (under its lock).
async fn lock_line(tx: &mut Tx, row: i64, name: &str) -> Result<()> {
    let l = variants::lock(tx, row).await?;
    if l.frozen_version_id.is_some() {
        return Err(conflict(format!("Die Variante {name} wurde gerade eingefroren – ihre Stückliste bleibt, wie sie ist")));
    }
    Ok(())
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Stores the imported `lines` as positions of the variant `src`: replacing
/// its positions or added after them. `commit`: the branch commit read.
pub async fn store(db: &Db, actor: &Actor, id: i64, src: &Source, lines: &[BomLine], replace: bool, commit: Option<&str>) -> Result<()> {
    editable(db, src)?;
    let (row, name) = line_of(src)?;
    let mut tx = db.begin(&actor.user).await?;
    lock_line(&mut tx, row, name).await?;
    if replace {
        tx.execute("DELETE FROM elager_linienpos WHERE Linie_ID = ?", &[Value::Int(row)]).await?;
    }
    let first = tx
        .scalar("SELECT COALESCE(MAX(Kennz), 0) AS n FROM elager_linienpos WHERE Linie_ID = ?", &[Value::Int(row)])
        .await?
        .as_i64()
        .unwrap_or(0);
    let text = |s: &str, n: usize| if s.is_empty() { Value::NullOf(crate::db::ColKind::Text) } else { Value::Text(cut(s, n)) };
    for (i, l) in lines.iter().enumerate() {
        let d = crate::data! {
            "projekt_id" => id,
            "linie_id" => row,
            "kennz" => first + i as i64 + 1,
            "symbol" => cut(&l.symbol, 50),
            "wert" => text(&l.wert, 255),
            "gehause" => text(&l.gehause, 100),
            "bezeichnung" => cut(if l.wert.is_empty() { &l.symbol } else { &l.wert }, 255),
            "artikelnr" => text(&l.mpn, 100),
            "menge" => 1.0,
            "verwandt" => 1,
            "art" => 0,
            "bauteil_id" => Value::from(l.bauteil_id),
            "bauteilvariante_id" => Value::from(l.variante_id),
            "quelle_commit" => commit.map(|c| Value::Text(cut(c, 64))).unwrap_or(Value::NullOf(crate::db::ColKind::Text)),
            "erstellt_von" => cut(&actor.user, 100),
        };
        crud::insert(&mut tx, TABLE, &d).await?;
    }
    tx.commit().await?;
    tracing::info!("Projekt #{id}: Stückliste der Variante {name} – {} Position(en) {} von {}", lines.len(), if replace { "ersetzt" } else { "hinzugefügt" }, actor.user);
    Ok(())
}

/// The positions of variant `name` of project `id`, with part, variant,
/// package, pictures and available stock (the fields of the main line's
/// positions in the project view).
pub async fn positions(db: &Db, id: i64, name: &str) -> Result<Vec<Row>> {
    super::projects::ensure_live(db, id).await?;
    let src = source(db, id, Some(name)).await?;
    let (row, _) = line_of(&src)?;
    db.query(
        &format!(
            "SELECT pp.*, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, v.ArtikelNr AS v_artikelnr, \
             g.Bezeichnung AS v_gehause, {} AS verfuegbar, \
             b.Foto_ID AS bauteil_foto_id, v.Foto_ID AS variante_foto_id, g.Foto_ID AS gehause_foto_id \
             FROM elager_linienpos pp \
             LEFT JOIN bauteil b ON b.ID = pp.Bauteil_ID \
             LEFT JOIN bauteilvariante v ON v.ID = pp.BauteilVariante_ID \
             LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
             WHERE pp.Linie_ID = ? ORDER BY pp.Kennz, pp.Symbol, pp.ID",
            super::parts::avail_sql("pp.BauteilVariante_ID")
        ),
        &[Value::Int(row)],
    )
    .await
}

/// A position `pos` of the variant row `row`, else refused.
async fn own_position(tx: &mut Tx, row: i64, name: &str, pos: i64) -> Result<Row> {
    let pp = crud::get_tx(tx, TABLE, pos).await?.ok_or_else(|| not_found(format!("Position #{pos} nicht gefunden")))?;
    if pp.int("linie_id") != Some(row) {
        return Err(invalid(format!("Position #{pos} gehört nicht zur Variante {name}")));
    }
    Ok(pp)
}

/// Links positions `ids` of variant `name` to the part variant `variant_id`
/// (None: removes the link); all or nothing. Returns how many changed.
pub async fn assign(db: &Db, actor: &Actor, id: i64, name: &str, ids: &[i64], variant_id: Option<i64>) -> Result<i64> {
    if ids.is_empty() {
        return Err(invalid("Keine Positionen ausgewählt"));
    }
    let src = source(db, id, Some(name)).await?;
    editable(db, &src)?;
    let (row, name) = line_of(&src)?;
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let mut tx = db.begin(&actor.user).await?;
    let part_id = match variant_id {
        Some(vid) => {
            let v = crud::lock_ref(&mut tx, "bauteilvariante", vid).await?.ok_or_else(|| not_found(format!("Variante #{vid} nicht gefunden")))?;
            v.int("bauteil_id")
        }
        None => None,
    };
    lock_line(&mut tx, row, name).await?;
    let mut n = 0;
    for pos in ids {
        let pp = own_position(&mut tx, row, name, pos).await?;
        if pp.int("bauteilvariante_id") == variant_id && pp.int("bauteil_id") == part_id {
            continue;
        }
        tx.execute(
            "UPDATE elager_linienpos SET BauteilVariante_ID = ?, Bauteil_ID = ?, AendDatum = ? WHERE ID = ?",
            &[Value::from(variant_id), Value::from(part_id), Value::DateTime(crate::db::value::now()), Value::Int(pos)],
        )
        .await?;
        n += 1;
    }
    tx.commit().await?;
    Ok(n)
}

/// Deletes position `pos` of variant `name`.
pub async fn delete_position(db: &Db, actor: &Actor, id: i64, name: &str, pos: i64) -> Result<()> {
    let src = source(db, id, Some(name)).await?;
    editable(db, &src)?;
    let (row, name) = line_of(&src)?;
    let mut tx = db.begin(&actor.user).await?;
    lock_line(&mut tx, row, name).await?;
    own_position(&mut tx, row, name, pos).await?;
    tx.execute("DELETE FROM elager_linienpos WHERE ID = ?", &[Value::Int(pos)]).await?;
    tx.commit().await
}

/// Removes the positions of the variant row `row` (the variant is deleted);
/// nothing to do before extension v30.
pub async fn remove_line(tx: &mut Tx, row: i64) -> Result<()> {
    if !available(&tx.schema) {
        return Ok(());
    }
    tx.execute("DELETE FROM elager_linienpos WHERE Linie_ID = ?", &[Value::Int(row)]).await?;
    Ok(())
}

#[cfg(test)]
#[path = "linebom_tests.rs"]
mod tests;
