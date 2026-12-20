// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Global search across all EleLa areas (parts, variants, order numbers,
//! boxes, projects, addresses, packages, knowledge base).

use super::like;
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Hit {
    /// Area: bauteil, variante, bestellnr, kiste, projekt, adresse, gehaeuse, wissen
    pub kind: &'static str,
    pub id: i64,
    /// Part to navigate to (for variant/order-number hits).
    pub bauteil_id: Option<i64>,
    pub title: String,
    pub subtitle: String,
}

/// Reads an ElagER code (Kanban card `EL-V<variant>`, box `EL-K<box>`, project `EL-P<project>`,
/// reserve bag `EL-R<reserve place>`) as a scanner types it. A scanner set to a US layout
/// on a German keyboard types the dash as `ß` (and lower case with Caps
/// Lock), so any single separator and either case are accepted.
pub fn scan_code(q: &str) -> Option<(char, i64)> {
    let mut ch = q.trim().chars();
    if !ch.next()?.eq_ignore_ascii_case(&'E') || !ch.next()?.eq_ignore_ascii_case(&'L') {
        return None;
    }
    let mut kind = ch.next()?;
    if !kind.is_ascii_alphanumeric() {
        kind = ch.next()?;
    }
    let kind = kind.to_ascii_uppercase();
    let digits = ch.as_str();
    if !matches!(kind, 'V' | 'K' | 'P' | 'R') || digits.is_empty() || digits.len() > 12 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().map(|id| (kind, id))
}

/// The project of a code `EL-P<id>`: the row itself, or for an older version row
/// (`ID_ID_Version` set) the original project it belongs to; a version row whose
/// original is gone stands for itself.
/// Projects in the trash give nothing.
pub fn project_of_code(schema: &crate::db::Schema) -> String {
    format!(
        "SELECT COALESCE(p.ID, o.ID) AS ID, COALESCE(p.Bezeichnung, o.Bezeichnung) AS Bezeichnung, COALESCE(p.Auftrag, o.Auftrag) AS Auftrag \
         FROM projekt o LEFT JOIN projekt p ON p.ID = o.ID_ID_Version WHERE o.ID = ?{}",
        super::projects::not_trashed_expr(schema, "COALESCE(p.ID, o.ID)", "CASE WHEN p.ID IS NULL THEN o.IDGUID ELSE p.IDGUID END")
    )
}

pub async fn search(db: &Db, q: &str, limit: i64) -> Result<Vec<Hit>> {
    let q = q.trim();
    if q.is_empty() {
        return Ok(vec![]);
    }
    let lim = limit.clamp(1, 200);
    let p1 = [like(q)];
    let mut hits = Vec::new();

    // ElagER's own codes (Kanban card, box and project label) lead straight to their record.
    match scan_code(q) {
        Some(('V', id)) => {
            let rows = db
                .query(
                    "SELECT v.ID, v.Bauteil_ID, v.Bezeichnung, b.Bezeichnung AS bauteil FROM bauteilvariante v \
                     LEFT JOIN bauteil b ON b.ID = v.Bauteil_ID WHERE v.ID = ?",
                    &[Value::Int(id)],
                )
                .await?;
            for r in rows {
                hits.push(Hit {
                    kind: "kanban",
                    id,
                    bauteil_id: r.int("bauteil_id"),
                    title: r.text("bauteil").unwrap_or_default(),
                    subtitle: match r.text("bezeichnung").filter(|b| !b.trim().is_empty()) {
                        Some(b) => format!("Kanban-Karte · {b}"),
                        None => "Kanban-Karte".into(),
                    },
                });
            }
        }
        Some(('P', id)) => {
            // an older version row stands for its project (the original row)
            let sql = project_of_code(&*db.schema().await);
            for r in db.query(&sql, &[Value::Int(id)]).await? {
                hits.push(Hit {
                    kind: "projekt",
                    id: r.int("id").unwrap_or(id),
                    bauteil_id: None,
                    title: r.text("bezeichnung").unwrap_or_default(),
                    subtitle: match r.text("auftrag").filter(|a| !a.trim().is_empty()) {
                        Some(a) => format!("Projekt · {a}"),
                        None => "Projekt".into(),
                    },
                });
            }
        }
        Some(('R', id)) => {
            // the bag in the reserve store: opens the refill of its home place
            // (only a real reserve place: one with a home place)
            if let Some(i) = super::reserve::info(db, id).await? {
                if let Some(h) = &i.stammplatz {
                    hits.push(Hit {
                        kind: "reserve",
                        id,
                        bauteil_id: i.bauteil_id,
                        title: i.bauteil.clone(),
                        subtitle: format!("Reserve · {} Stück · Stammplatz {}", super::kanban::qty(i.menge), h.text),
                    });
                }
            }
        }
        Some((_, id)) => {
            for r in db.query("SELECT ID, Bezeichnung, Lagerort FROM kiste WHERE ID = ?", &[Value::Int(id)]).await? {
                hits.push(Hit {
                    kind: "kiste",
                    id,
                    bauteil_id: None,
                    title: r.text("bezeichnung").unwrap_or_default(),
                    subtitle: r.text("lagerort").unwrap_or_default(),
                });
            }
            // the projects that live in the box or collect their material there
            for p in super::projectlocation::projects_of_box(db, id).await? {
                if hits.iter().any(|h| h.kind == "projekt" && h.id == p.projekt_id) {
                    continue;
                }
                hits.push(Hit { kind: "projekt", id: p.projekt_id, bauteil_id: None, title: p.bezeichnung.clone(), subtitle: box_role(&p) });
            }
        }
        None => {}
    }

    // Exact barcode/EAN first – a scanner delivers the whole code.
    let exact = db
        .query(
            "SELECT v.ID, v.Bauteil_ID, v.Bezeichnung, b.Bezeichnung AS bauteil FROM bauteilvariante v \
             LEFT JOIN bauteil b ON b.ID = v.Bauteil_ID WHERE v.Barcode = ? OR v.EAN = ?",
            &[Value::Text(q.into()), Value::Text(q.into())],
        )
        .await?;
    for r in exact {
        hits.push(Hit {
            kind: "variante",
            id: r.int("id").unwrap_or(0),
            bauteil_id: r.int("bauteil_id"),
            title: r.text("bauteil").unwrap_or_default(),
            subtitle: format!("Barcode · {}", r.text("bezeichnung").unwrap_or_default()),
        });
    }

    let add = |hits: &mut Vec<Hit>, rows: Vec<Row>, kind: &'static str, sub: &dyn Fn(&Row) -> String| {
        for r in rows {
            let id = r.int("id").unwrap_or(0);
            if hits.iter().any(|h| h.kind == kind && h.id == id) {
                continue;
            }
            hits.push(Hit {
                kind,
                id,
                bauteil_id: r.int("bauteil_id"),
                title: r.text("bezeichnung").unwrap_or_default(),
                subtitle: sub(&r),
            });
        }
    };

    let rows = db
        .query(
            &format!(
                "SELECT b.ID, b.ID AS bauteil_id, b.Bezeichnung, t.Bezeichnung AS typ, b.Info FROM bauteil b \
                 LEFT JOIN tree_typ t ON t.ID = b.tree_typ_ID \
                 WHERE LOWER(b.Bezeichnung) LIKE ? OR LOWER(b.Info) LIKE ? ORDER BY b.Bezeichnung LIMIT {lim}"
            ),
            &[p1[0].clone(), p1[0].clone()],
        )
        .await?;
    add(&mut hits, rows, "bauteil", &|r| {
        [r.text("typ"), r.text("info")].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
    });

    let rows = db
        .query(
            &format!(
                "SELECT v.ID, v.Bauteil_ID, b.Bezeichnung AS bezeichnung, v.Bezeichnung AS variante, v.ArtikelNr, v.SMD_Text \
                 FROM bauteilvariante v LEFT JOIN bauteil b ON b.ID = v.Bauteil_ID \
                 WHERE LOWER(v.Bezeichnung) LIKE ? OR LOWER(v.ArtikelNr) LIKE ? OR LOWER(v.ArtikelNr2) LIKE ? \
                 OR LOWER(v.SMD_Text) LIKE ? OR LOWER(v.BezKurz) LIKE ? OR LOWER(v.Info) LIKE ? \
                 ORDER BY b.Bezeichnung LIMIT {lim}"
            ),
            &[like(q), like(q), like(q), like(q), like(q), like(q)],
        )
        .await?;
    add(&mut hits, rows, "variante", &|r| {
        [r.text("variante"), r.text("artikelnr"), r.text("smd_text").map(|s| format!("SMD {s}"))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    });

    let rows = db
        .query(
            &format!(
                "SELECT a.ID, a.Bauteil_ID, b.Bezeichnung AS bezeichnung, a.BestellNr, l.Bezeichnung AS lieferant \
                 FROM bauteiladr a LEFT JOIN bauteil b ON b.ID = a.Bauteil_ID LEFT JOIN adr l ON l.ID = a.Adr_ID \
                 WHERE LOWER(a.BestellNr) LIKE ? LIMIT {lim}"
            ),
            &p1,
        )
        .await?;
    add(&mut hits, rows, "bestellnr", &|r| {
        format!("{} · {}", r.text("lieferant").unwrap_or_default(), r.text("bestellnr").unwrap_or_default())
    });

    for (kind, sql, subcol) in [
        ("kiste", "SELECT ID, Bezeichnung, Lagerort AS sub FROM kiste WHERE LOWER(Bezeichnung) LIKE ? OR LOWER(Lagerort) LIKE ? OR LOWER(Barcode) LIKE ?", 3),
        ("projekt", "SELECT ID, Bezeichnung, Auftrag AS sub FROM projekt WHERE ID_ID_Version IS NULL{TRASH} AND (LOWER(Bezeichnung) LIKE ? OR LOWER(Auftrag) LIKE ? OR LOWER(SNr) LIKE ?)", 3),
        ("adresse", "SELECT ID, Bezeichnung, Firma AS sub FROM adr WHERE LOWER(Bezeichnung) LIKE ? OR LOWER(Firma) LIKE ? OR LOWER(Name) LIKE ?", 3),
        ("gehaeuse", "SELECT ID, Bezeichnung, Typ AS sub FROM gehause WHERE LOWER(Bezeichnung) LIKE ? OR LOWER(Normbez) LIKE ? OR LOWER(Herstellerbez) LIKE ?", 3),
        ("wissen", "SELECT ID, Bezeichnung, Thema AS sub FROM wissen WHERE LOWER(Bezeichnung) LIKE ? OR LOWER(Thema) LIKE ? OR LOWER(Beschreibung) LIKE ?", 3),
    ] {
        let params: Vec<Value> = (0..subcol).map(|_| like(q)).collect();
        // projects in the trash are not found
        let sql = sql.replace("{TRASH}", &super::projects::not_trashed(&*db.schema().await, "projekt"));
        let rows = db.query(&format!("{sql} ORDER BY Bezeichnung LIMIT {lim}"), &params).await?;
        add(&mut hits, rows, kind, &|r| r.text("sub").unwrap_or_default());
    }
    // projects by the name of their Projektkiste or Bestückerkiste (own value)
    let rows = db
        .query(
            &format!(
                "SELECT p.ID, p.Bezeichnung, k.Bezeichnung AS kiste, b.Bezeichnung AS bkiste FROM projekt p \
                 LEFT JOIN kiste k ON k.ID = p.Kiste_ID LEFT JOIN kiste b ON b.ID = p.BKiste_ID \
                 WHERE p.ID_ID_Version IS NULL{} AND (LOWER(k.Bezeichnung) LIKE ? OR LOWER(b.Bezeichnung) LIKE ?) \
                 ORDER BY p.Bezeichnung LIMIT {lim}",
                super::projects::not_trashed(&*db.schema().await, "p")
            ),
            &[like(q), like(q)],
        )
        .await?;
    add(&mut hits, rows, "projekt", &|r| match (r.text("kiste"), r.text("bkiste")) {
        (Some(k), _) if k.to_lowercase().contains(&q.to_lowercase()) => format!("Projektkiste {k}"),
        (_, Some(b)) => format!("Bestückerkiste {b}"),
        (Some(k), None) => format!("Projektkiste {k}"),
        (None, None) => String::new(),
    });
    hits.truncate((lim * 4) as usize);
    Ok(hits)
}

/// Subtitle of a project found by its box: „Projektkiste · Fach 3“ / „Bestückerkiste“.
fn box_role(p: &super::projectlocation::BoxProject) -> String {
    match (p.rolle, &p.fach) {
        ("projektkiste", Some(f)) => format!("Projektkiste · Fach {f}"),
        ("projektkiste", None) => "Projektkiste".into(),
        _ => "Bestückerkiste".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_scanned_codes() {
        assert_eq!(scan_code("EL-V399"), Some(('V', 399)));
        assert_eq!(scan_code(" el-k5 "), Some(('K', 5)));
        assert_eq!(scan_code("ELßV399"), Some(('V', 399)));
        assert_eq!(scan_code("ELV12"), Some(('V', 12)));
        assert_eq!(scan_code("EL-P7"), Some(('P', 7)));
        assert_eq!(scan_code("EL-R31"), Some(('R', 31)));
        assert_eq!(scan_code("elßr31"), Some(('R', 31)));
        assert_eq!(scan_code("elßp12"), Some(('P', 12)));
        for bad in ["EL-X1", "EL-V", "EL-V12a", "ELKO 10uF", "EL--V1", "V399", ""] {
            assert_eq!(scan_code(bad), None, "{bad}");
        }
    }
}
