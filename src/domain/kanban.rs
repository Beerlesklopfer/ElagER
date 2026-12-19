// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Kanban cards of variants, put together from the database and printed by the
//! server (no browser needed): part, variant, places, supplier, maker, minimum
//! and reorder quantity, note and the Code 128 `EL-V<variant>` that books and
//! reorders when scanned.

use super::render::{Job, KanbanRow, Layout};
use super::{invalid, not_found};
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use serde::Serialize;

/// A quantity as people write it here: up to three decimals, decimal comma.
pub(crate) fn qty(v: f64) -> String {
    let s = format!("{:.3}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.replace('.', ",")
}

fn join(xs: &[Option<String>]) -> String {
    xs.iter().flatten().map(|x| x.trim()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// The card of a variant, as the part view lays it out (labels in German).
pub async fn card(db: &Db, variant_id: i64) -> Result<Job> {
    let v = super::parts::variant_rows(db, "v.ID = ?", &[Value::Int(variant_id)])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| not_found(format!("Variante #{variant_id} nicht gefunden")))?;
    let part_id = v.int("bauteil_id").ok_or_else(|| invalid(format!("Variante #{variant_id} hat kein Bauteil")))?;
    let d = super::parts::part_detail(db, part_id).await?;
    Ok(card_of(&d.bauteil, &v, &d.lager, &d.lieferanten))
}

fn card_of(part: &Row, v: &Row, lager: &[Row], offers: &[Row]) -> Job {
    let id = v.int("id").unwrap_or(0);
    let mine: Vec<&Row> = offers.iter().filter(|s| s.int("bauteilvariante_id") == Some(id) || s.int("bauteilvariante_id").is_none()).collect();
    let offer = mine.iter().find(|s| s.int("bauteilvariante_id") == Some(id)).or(mine.first());
    // compartment first: a long box name is cut at the end, not the compartment
    let places: Vec<String> = lager
        .iter()
        .filter(|e| e.int("bauteilvariante_id") == Some(id))
        .map(|e| {
            let fach = e.text("lagernr").filter(|n| !n.trim().is_empty()).map(|n| format!("Fach {}", n.trim()));
            join(&[fach, Some(e.text("kiste").unwrap_or_else(|| "Ohne Kiste".into()))])
        })
        .collect();
    let gehause = v.text("gehause").filter(|g| Some(g) != v.text("bezeichnung").as_ref());
    let supplier = offer
        .map(|o| join(&[o.text("lieferant"), o.text("bestellnr"), o.float("vpemenge").filter(|n| *n > 1.0).map(|n| format!("VPE {}", qty(n)))]))
        .unwrap_or_default();
    let pos = |k: &str| v.float(k).filter(|n| *n > 0.0).map(qty).unwrap_or_default();
    let row = |l: &str, val: String, short: &str| KanbanRow(l.into(), val, Some(short.into()));
    // most important first: a small card shows what fits from the top
    let rows = vec![
        // the variant (colour, value, package) tells cards of one part apart
        row("Variante", join(&[v.text("bezeichnung"), gehause]), "Var."),
        row("Lager", places.join(", "), "Lager"),
        row("Lieferant", supplier, "Lief."),
        row("Hersteller", join(&[v.text("hersteller"), v.text("artikelnr")]), "Herst."),
        row("Mindestmenge", pos("menge_min"), "Min."),
        row("Bestellmenge", pos("mengebestellen"), "Best."),
    ];
    let note = [part.text("beschreibung"), v.text("bemerkung")].into_iter().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    Job {
        layout: Layout::Kanban { title: part.text("bezeichnung").unwrap_or_default(), rows, note, code: format!("EL-V{id}") },
        umriss: None,
        laenge: None,
        ausrichtung: None,
        breite: None,
        hoehe: None,
    }
}

/// Where and how a label is printed: the printer given, else the one saved
/// with the label, else the one meant for this kind of label (`verwendung`;
/// several: the one with the medium given or saved set up), else none (an
/// error, never a guess); the medium given, else the label's saved one, else the
/// printer's own. Frame and size come from the label saved for its owner.
pub struct Setup {
    pub drucker_id: i64,
    pub medium_id: Option<i64>,
    /// An office printer: the label goes on a sheet of paper
    pub blatt: bool,
}

pub(crate) async fn setup(db: &Db, tabelle: &str, ref_id: i64, printer: Option<i64>, medium: Option<i64>, job: &mut Job) -> Result<Setup> {
    let art = job.layout.art();
    let label = super::printers::labels(db, tabelle, ref_id).await?.into_iter().find(|l| l.text("art").as_deref() == Some(art));
    let saved = label.as_ref().and_then(|l| l.int("medium_id"));
    let saved_printer = label.as_ref().and_then(|l| l.int("drucker_id"));
    let all = super::printers::printers(db).await?;
    if let Some(p) = printer {
        match all.iter().find(|r| r.int("id") == Some(p)) {
            None => return Err(super::not_found(format!("Drucker #{p} nicht gefunden"))),
            Some(r) if r.int("aktiv") == Some(0) => return Err(invalid(format!("Drucker {} ist abgeschaltet (Einstellungen)", r.text("bezeichnung").unwrap_or_default()))),
            _ => {}
        }
    }
    let printers: Vec<Row> = all.iter().filter(|p| p.int("aktiv") != Some(0)).cloned().collect();
    let drucker_id = match printer {
        Some(p) => p,
        None => super::printers::target(&all, art, saved_printer, medium.or(saved))?,
    };
    let own = printers.iter().find(|p| p.int("id") == Some(drucker_id)).and_then(|p| p.int("medium_id"));
    let blatt = printers.iter().find(|p| p.int("id") == Some(drucker_id)).is_some_and(super::sheet::is_sheet_printer);
    // paper (saved for the label, or set up at the printer by mistake) does not
    // go on a label printer
    let tape = |m: Option<i64>| async move {
        match m {
            Some(m) if !blatt => Ok::<_, anyhow::Error>(
                crate::db::crud::get(db, "elager_medium", m)
                    .await?
                    .filter(|r| !r.text("serie").is_some_and(|s| s.trim().eq_ignore_ascii_case(super::render::SHEET)))
                    .map(|_| m),
            ),
            m => Ok(m),
        }
    };
    let own = tape(own).await?;
    // the saved medium only on a printer that holds it (or has none set up),
    // whether the printer was asked for or found
    let saved = tape(saved.filter(|m| own.is_none() || own == Some(*m))).await?;
    let medium_id = medium.or(saved).or(own);
    if let Some(l) = &label {
        job.umriss = l.int("umriss").map(|u| u != 0);
        let size = |k: &str| l.float(k).filter(|h| *h > 0.0);
        match &mut job.layout {
            // field sizes in mm: on tape and on paper alike
            Layout::Fach { fw, fh, .. } => {
                *fw = size("breite").or(*fw);
                *fh = size("hoehe").or(*fh);
            }
            // the length along the tape is the label printer's; a sheet takes
            // the size of the job (a box kind's lid) or its default
            _ if !blatt => job.laenge = size("hoehe"),
            _ => {}
        }
    }
    Ok(Setup { drucker_id, medium_id, blatt })
}

/// Prints a label laid out by the server on the printer and medium set up.
pub(crate) async fn print_job(db: &Db, s: &Setup, job: Job, copies: Option<i64>) -> Result<super::printers::PrintReport> {
    let req = super::printers::PrintRequest {
        drucker_id: s.drucker_id,
        medium_id: s.medium_id,
        tabelle: None,
        ref_id: None,
        art: None,
        copies,
        schnitt: None,
        schnitt_alle: None,
        halbschnitt: false,
        etikett: job,
        weitere: Vec::new(),
    };
    super::printers::print(db, &req).await
}

/// The preview of a label on the medium set up.
pub(crate) async fn preview_job(db: &Db, s: &Setup, job: &Job) -> Result<super::printers::Preview> {
    if s.blatt {
        return super::sheet::preview(db, s.medium_id, job).await;
    }
    let m = s.medium_id.ok_or_else(|| invalid("Welches Medium? medium_id angeben oder dem Drucker bzw. dem Etikett ein Medium zuordnen"))?;
    super::printers::preview(db, m, job).await
}

#[derive(Debug, Serialize)]
pub struct Printed {
    pub variante_id: i64,
    pub ok: bool,
    pub meldung: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnung: Option<String>,
}

/// Prints the cards of the variants given. Cards going to the same label
/// printer and medium are sent as one job over one connection (at most 500
/// labels; copies come card by card): a printer busy with the first cards would
/// refuse each further connection. A card that
/// cannot be set up (variant gone, printer off) is reported, the others still go.
pub async fn print(db: &Db, variant_ids: &[i64], printer: Option<i64>, medium: Option<i64>, copies: Option<i64>) -> Result<Vec<Printed>> {
    if variant_ids.is_empty() {
        return Err(invalid("Welche Varianten? variant_ids angeben"));
    }
    if variant_ids.len() > 100 {
        return Err(invalid("Höchstens 100 Karten in einem Auftrag"));
    }
    let n = copies.unwrap_or(1).clamp(1, 50) as usize;
    let mut out: Vec<Option<Printed>> = Vec::new();
    // consecutive cards with the same printer and medium: (setup, [(index, variant, job)])
    let mut groups: Vec<(Setup, Vec<(usize, i64, Job)>)> = Vec::new();
    for &vid in variant_ids {
        let i = out.len();
        out.push(None);
        let r = async {
            let mut job = card(db, vid).await?;
            let s = setup(db, "bauteilvariante", vid, printer, medium, &mut job).await?;
            Ok::<_, anyhow::Error>((s, job))
        }
        .await;
        match r {
            Err(e) => out[i] = Some(Printed { variante_id: vid, ok: false, meldung: format!("{:#}", crate::db::user_error(e)), warnung: None }),
            // a sheet printer: each card on its own (a page each)
            // copies card by card (A A B B), and at most 500 labels a job
            Ok((s, job)) => match groups.last_mut() {
                Some((g, cards)) if !s.blatt && !g.blatt && g.drucker_id == s.drucker_id && g.medium_id == s.medium_id && (cards.len() + 1) * n <= 500 => cards.push((i, vid, job)),
                _ => groups.push((s, vec![(i, vid, job)])),
            },
        }
    }
    for (s, cards) in groups {
        // a sheet printer prints the copies of its one card itself
        let (each, copies) = if s.blatt { (1, copies) } else { (n, None) };
        let mut jobs = cards.iter().flat_map(|c| std::iter::repeat_n(c.2.clone(), each));
        let first = jobs.next().expect("a group has a card");
        let req = super::printers::PrintRequest {
            drucker_id: s.drucker_id,
            medium_id: s.medium_id,
            tabelle: None,
            ref_id: None,
            art: None,
            copies,
            schnitt: None,
            schnitt_alle: None,
            halbschnitt: false,
            etikett: first,
            weitere: jobs.collect(),
        };
        let r = super::printers::print(db, &req).await.map_err(|e| format!("{:#}", crate::db::user_error(e)));
        for (i, vid, _) in &cards {
            out[*i] = Some(match &r {
                Ok(rep) => Printed { variante_id: *vid, ok: true, meldung: rep.meldung.clone(), warnung: rep.warnung.clone() },
                Err(m) => Printed { variante_id: *vid, ok: false, meldung: m.clone(), warnung: None },
            });
        }
    }
    Ok(out.into_iter().flatten().collect())
}

/// The card of a variant drawn for the medium it would be printed on, without
/// printing: the PNG preview.
pub async fn preview(db: &Db, variant_id: i64, printer: Option<i64>, medium: Option<i64>) -> Result<super::printers::Preview> {
    let mut job = card(db, variant_id).await?;
    let s = setup(db, "bauteilvariante", variant_id, printer, medium, &mut job).await?;
    preview_job(db, &s, &job).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data;

    #[test]
    fn quantities() {
        assert_eq!(qty(10.0), "10");
        assert_eq!(qty(2.5), "2,5");
        assert_eq!(qty(0.125), "0,125");
    }

    #[test]
    fn card_rows() {
        let part = data! {"bezeichnung" => "LED 5 mm", "beschreibung" => "diffus"};
        let v = data! {"id" => 7, "bezeichnung" => "grün", "gehause" => "THT 5 mm", "hersteller" => "Kingbright", "artikelnr" => "L-53GD", "menge_min" => 10.0, "mengebestellen" => 0.0, "bemerkung" => "20 mA"};
        let lager = vec![data! {"bauteilvariante_id" => 7, "lagernr" => "1", "kiste" => "WORKZONE"}];
        let offers = vec![data! {"bauteilvariante_id" => 9, "lieferant" => "Conrad"}, data! {"bauteilvariante_id" => 7, "lieferant" => "Reichelt", "bestellnr" => "LED 5-4500 GN", "vpemenge" => 10.0}];
        let job = card_of(&part, &v, &lager, &offers);
        let Layout::Kanban { title, rows, note, code } = job.layout else { panic!() };
        assert_eq!((title.as_str(), code.as_str(), note.as_str()), ("LED 5 mm", "EL-V7", "diffus\n20 mA"));
        let vals: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
        assert_eq!(vals, ["grün · THT 5 mm", "Fach 1 · WORKZONE", "Reichelt · LED 5-4500 GN · VPE 10", "Kingbright · L-53GD", "10", ""]);
    }

    #[tokio::test]
    async fn paper_never_goes_on_a_label_printer() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = super::super::Actor::new("test");
        let mut tx = db.begin("t").await.unwrap();
        let a4 = crate::db::crud::insert(&mut tx, "elager_medium", &data! {"bezeichnung" => "A4", "serie" => " a4 ", "breite" => 210, "laenge" => 297}).await.unwrap();
        let tape = crate::db::crud::insert(&mut tx, "elager_medium", &data! {"bezeichnung" => "DK-22205", "serie" => "QL", "art" => "endlos", "breite" => 62}).await.unwrap();
        // paper set up at the label printer by mistake
        let ql = crate::db::crud::insert(&mut tx, "elager_drucker", &data! {"bezeichnung" => "QL", "serie" => "QL", "anschluss" => "netz", "adresse" => "192.0.2.1", "medium_id" => a4, "aktiv" => 1, "verwendung" => "kanban"}).await.unwrap();
        let b = crate::db::crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "R"}).await.unwrap();
        let v = crate::db::crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => b, "bezeichnung" => "0603"}).await.unwrap();
        tx.commit().await.unwrap();
        let mut job = card_of(&data! {"bezeichnung" => "R"}, &data! {"id" => v}, &[], &[]);
        let s = setup(&db, "bauteilvariante", v, None, None, &mut job).await.unwrap();
        assert_eq!((s.drucker_id, s.medium_id, s.blatt), (ql, None, false));
        // paper saved with the card: dropped as well
        let input = serde_json::from_value::<super::super::printers::LabelInput>(serde_json::json!({"medium_id": a4})).unwrap();
        super::super::printers::save_label(&db, &actor, "bauteilvariante", v, "kanban", input).await.unwrap();
        let s = setup(&db, "bauteilvariante", v, None, None, &mut job).await.unwrap();
        assert_eq!(s.medium_id, None);
        // a tape saved with the card wins over paper set up at the printer
        let input = serde_json::from_value::<super::super::printers::LabelInput>(serde_json::json!({"medium_id": tape})).unwrap();
        super::super::printers::save_label(&db, &actor, "bauteilvariante", v, "kanban", input).await.unwrap();
        let s = setup(&db, "bauteilvariante", v, None, None, &mut job).await.unwrap();
        assert_eq!(s.medium_id, Some(tape));
        // a tape given is used
        let s = setup(&db, "bauteilvariante", v, None, Some(tape), &mut job).await.unwrap();
        assert_eq!(s.medium_id, Some(tape));
    }
}
