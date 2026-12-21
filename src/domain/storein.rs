// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Store-in card of the camera AI chat ("einlagern"): the model proposes a card
//! (`propose_store_in`), the user edits it in the chat column and presses
//! „Einlagern“; nothing is written by the model.
//!
//! A card names an existing part (`part_id`) or a new one (`part_name`,
//! `type_id`, `part_info`), an existing variant (`variant_id`) or a new one
//! (`variant_name`, `package_id`, `manufacturer_id` or a new `manufacturer_name`,
//! `article_no`), the place (`box_id`, `compartment`) and the quantity in pieces;
//! optionally a datasheet address and a short reason of the model.
//!
//! * [`check`] fills in the names, proposes a free compartment when none is
//!   given and warns (part name taken, compartment occupied by another part).
//! * [`execute`] runs the card in ONE booking transaction as the acting user:
//!   maker, part, variant and place created if needed, then the quantity booked
//!   with the reason [`REASON`]; any failure leaves nothing behind. A
//!   compartment holding another variant is refused unless confirmed; a new
//!   part whose name exists is refused. The answer is a read-back line
//!   („Bauteil X, Variante Y, Kiste Z, Fach 07: 0 → 20“).
//!
//! A transfer card („umlagern“, `propose_transfer`) moves pieces that are
//! already booked from a storage entry (`from_place_id`) into a box and
//! compartment instead – a second store-in would double the stock.
//! [`check_transfer`] names source and target, takes the whole stock of the
//! source when no quantity is given and proposes the variant's own compartment
//! in the target box, else a free one. [`execute_transfer`] books it like
//! `transfer_stock` (out at the source, in at the target, both journaled) in
//! ONE transaction together with its checks; a compartment holding another
//! variant needs the user's confirmation.

use super::{conflict, invalid, not_found, Actor};
use crate::db::{crud, Db, RowExt, Tx, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// Journal reason of a store-in from the chat.
pub const REASON: &str = "Einsortiert (KI-Chat)";
/// Longest texts taken from a card (EleLa's column sizes).
const MAX_NAME: usize = 100;
const MAX_INFO: usize = 255;
const MAX_ARTICLE: usize = 40;
const MAX_FACH: usize = 20;
/// Free compartments named at most.
const MAX_FREE: usize = 12;
/// Most pieces one card books (a proposal of the model may be off by orders of magnitude).
pub const MAX_QTY: f64 = 10_000_000.0;

/// The card as the model proposes it and the user edits it.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct Card {
    #[serde(default)]
    pub part_id: Option<i64>,
    #[serde(default)]
    pub part_name: Option<String>,
    #[serde(default)]
    pub type_id: Option<i64>,
    #[serde(default)]
    pub part_info: Option<String>,
    #[serde(default)]
    pub variant_id: Option<i64>,
    #[serde(default)]
    pub variant_name: Option<String>,
    #[serde(default)]
    pub package_id: Option<i64>,
    #[serde(default)]
    pub manufacturer_id: Option<i64>,
    #[serde(default)]
    pub manufacturer_name: Option<String>,
    #[serde(default)]
    pub article_no: Option<String>,
    #[serde(default)]
    pub box_id: Option<i64>,
    #[serde(default)]
    pub compartment: Option<String>,
    #[serde(default)]
    pub quantity: Option<f64>,
    #[serde(default)]
    pub datasheet_url: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// A card with what the database says about it (for the chat column).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CardView {
    #[serde(flatten)]
    pub card: Card,
    /// names of the existing part, variant, package, maker and box ("" = new / none)
    pub part: String,
    pub variant: String,
    pub package: String,
    pub manufacturer: String,
    pub r#box: String,
    /// free compartments of the box (first ones)
    pub free: Vec<String>,
    /// the compartment holds another variant (needs the user's confirmation)
    pub occupied: Option<String>,
    /// hints for the user (German)
    pub warnings: Vec<String>,
}

/// A card the model proposed in the chat: store in (new stock) or transfer
/// (stock that is already booked); serialised with `"kind": "store_in" | "transfer"`.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Proposal {
    StoreIn(CardView),
    Transfer(TransferView),
}

/// A card as the chat column gets it: the proposal and the id the server gave
/// it. The id is sent back when the card is run; each id runs once per owner
/// (`aichat::store::run_card`), so a card restored in two tabs books once.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Proposed {
    pub card_id: String,
    #[serde(flatten)]
    pub proposal: Proposal,
}

impl Proposed {
    pub fn new(proposal: Proposal) -> Self {
        Proposed { card_id: uuid::Uuid::new_v4().simple().to_string(), proposal }
    }
}

/// What [`execute`] did.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Stored {
    pub part_id: i64,
    pub variant_id: i64,
    pub bauteilkiste_id: i64,
    pub before: f64,
    pub after: f64,
    /// the read-back line for the chat
    pub text: String,
}

fn clean(s: &Option<String>, max: usize) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(max).collect())
}

fn id(v: Option<i64>) -> Option<i64> {
    v.filter(|i| *i > 0)
}

/// Normalised compartment: trimmed, a bare number with two digits ("7" → "07").
pub fn norm_compartment(s: &Option<String>) -> Option<String> {
    let t = clean(s, MAX_FACH)?;
    if t.chars().all(|c| c.is_ascii_digit()) && t.len() < 2 {
        return Some(format!("{:0>2}", t));
    }
    Some(t)
}

/// The place's text of a storage entry, compared loosely ("7" = "07").
fn same_fach(a: Option<&str>, b: Option<&str>) -> bool {
    let n = |s: Option<&str>| norm_compartment(&s.map(str::to_string)).map(|s| s.to_ascii_lowercase());
    n(a) == n(b)
}

/// The free compartments of box `box_id` (grid from `Groesse`, without blocked,
/// joined-away and occupied ones; split ones as `NNv`/`NNh`); empty without a grid.
pub async fn free_compartments(db: &Db, box_id: i64) -> Result<Vec<String>> {
    let mut tx = db.begin_read().await?;
    let r = free_in_tx(&mut tx, box_id, usize::MAX).await;
    drop(tx);
    r
}

async fn free_in_tx(tx: &mut Tx, box_id: i64, max: usize) -> Result<Vec<String>> {
    let Some(k) = crud::get_tx(tx, "kiste", box_id).await? else { return Err(not_found(format!("Kiste #{box_id} nicht gefunden"))) };
    let Some((cols, rows)) = k.text("groesse").as_deref().and_then(super::fachraster::grid_of) else { return Ok(vec![]) };
    let layout = super::fachraster::load_tx(tx, box_id).await?.map(|(l, _)| l);
    let used: Vec<String> = tx
        .query("SELECT LagerNr AS f FROM bauteilkiste WHERE Kiste_ID = ?", &[Value::Int(box_id)])
        .await?
        .iter()
        .filter_map(|r| r.text("f"))
        .collect();
    let width = if cols * rows >= 100 { 3 } else { 2 };
    let mut out = Vec::new();
    for nr in 1..=cols * rows {
        let split = match &layout {
            Some(l) => {
                if l.cell(nr, cols) != super::fachraster::Cell::Free {
                    continue;
                }
                l.geteilt.contains(&nr)
            }
            None => false,
        };
        let names: Vec<String> = if split { vec![format!("{nr:0width$}v"), format!("{nr:0width$}h")] } else { vec![format!("{nr:0width$}")] };
        for n in names {
            if !used.iter().any(|u| same_fach(Some(u), Some(&n))) {
                out.push(n);
                if out.len() >= max {
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

/// Another variant in `box_id`, compartment `fach`: its text, if any.
async fn occupant(tx: &mut Tx, box_id: i64, fach: &Option<String>, variant: Option<i64>) -> Result<Option<String>> {
    let Some(f) = fach else { return Ok(None) };
    let rows = tx.query("SELECT ID, BauteilVariante_ID AS v, LagerNr AS f, Menge AS m FROM bauteilkiste WHERE Kiste_ID = ?", &[Value::Int(box_id)]).await?;
    for r in rows {
        if !same_fach(r.text("f").as_deref(), Some(f)) {
            continue;
        }
        let v = r.int("v");
        if v.is_some() && v == variant {
            continue;
        }
        let name = match v {
            Some(v) => super::stock::variant_name(tx, v).await,
            None => "ein Eintrag ohne Variante".into(),
        };
        return Ok(Some(format!("Fach {f} ist belegt mit {name} ({} Stück)", r.float("m").unwrap_or(0.0))));
    }
    Ok(None)
}

async fn name_of(tx: &mut Tx, table: &str, id: Option<i64>) -> Result<Option<String>> {
    let Some(id) = id else { return Ok(None) };
    Ok(crud::get_tx(tx, table, id).await?.map(|r| r.text("bezeichnung").unwrap_or_default()))
}

/// The card with names, a free compartment if none is given and the warnings.
/// An existing part of the same name is taken instead of a new one.
pub async fn check(db: &Db, card: &Card) -> Result<CardView> {
    let mut tx = db.begin_read().await?;
    let r = check_tx(&mut tx, card).await;
    drop(tx);
    r
}

async fn check_tx(tx: &mut Tx, card: &Card) -> Result<CardView> {
    let mut c = card.clone();
    let mut warnings = Vec::new();
    c.part_id = id(c.part_id);
    c.variant_id = id(c.variant_id);
    c.box_id = id(c.box_id);
    c.compartment = norm_compartment(&c.compartment);
    // the variant decides the part
    let mut variant = String::new();
    if let Some(v) = c.variant_id {
        match crud::get_tx(tx, "bauteilvariante", v).await? {
            Some(r) => {
                variant = super::stock::variant_name(tx, v).await;
                let p = r.int("bauteil_id");
                if c.part_id.is_some() && c.part_id != p {
                    warnings.push(format!("Variante #{v} gehört zu Bauteil #{}, nicht zu #{}", p.unwrap_or(0), c.part_id.unwrap_or(0)));
                }
                c.part_id = p;
            }
            None => {
                warnings.push(format!("Variante #{v} gibt es nicht – neue Variante angeben"));
                c.variant_id = None;
            }
        }
    }
    let mut part = String::new();
    if let Some(p) = c.part_id {
        match name_of(tx, "bauteil", Some(p)).await? {
            Some(n) => part = n,
            None => {
                warnings.push(format!("Bauteil #{p} gibt es nicht"));
                c.part_id = None;
            }
        }
    } else if let Some(n) = clean(&c.part_name, MAX_NAME) {
        let same = tx.query("SELECT ID, Bezeichnung AS n FROM bauteil WHERE LOWER(Bezeichnung) = LOWER(?)", &[Value::Text(n.clone())]).await?;
        if let Some(r) = same.first() {
            let pid = r.int("id").unwrap_or(0);
            warnings.push(format!("Bauteil „{n}“ gibt es schon (#{pid}) – das bestehende wird genommen"));
            c.part_id = Some(pid);
            part = r.text("n").unwrap_or_default();
        }
    }
    if c.part_id.is_none() && c.type_id.is_some() && name_of(tx, "tree_typ", c.type_id).await?.is_none() {
        warnings.push(format!("Typ #{} gibt es nicht", c.type_id.unwrap_or(0)));
        c.type_id = None;
    }
    let package = name_of(tx, "gehause", id(c.package_id)).await?.unwrap_or_default();
    let manufacturer = name_of(tx, "adr", id(c.manufacturer_id)).await?.unwrap_or_default();
    let mut boxname = String::new();
    let mut free = Vec::new();
    let mut occupied = None;
    if let Some(b) = c.box_id {
        match name_of(tx, "kiste", Some(b)).await? {
            Some(n) => {
                boxname = n;
                free = free_in_tx(tx, b, MAX_FREE).await?;
                if c.compartment.is_none() {
                    c.compartment = free.first().cloned();
                }
                occupied = occupant(tx, b, &c.compartment, c.variant_id).await?;
            }
            None => {
                warnings.push(format!("Kiste #{b} gibt es nicht"));
                c.box_id = None;
            }
        }
    }
    if c.quantity.is_none_or(|q| !q.is_finite() || q <= 0.0) {
        warnings.push("Menge fehlt".into());
    } else if c.quantity.is_some_and(|q| q > MAX_QTY) {
        warnings.push(format!("Menge unplausibel groß (höchstens {MAX_QTY:.0} Stück)"));
    }
    Ok(CardView { card: c, part, variant, package, manufacturer, r#box: boxname, free, occupied, warnings })
}

/// Whether running the card creates master data (maker, part or variant): that
/// needs the right to maintain parts besides the one to book stock. A maker is
/// only made for a new variant: with an existing one, part and maker fields of
/// the card are not used.
pub fn creates_master_data(card: &Card) -> bool {
    id(card.variant_id).is_none()
}

/// Runs the card in one booking transaction as `actor` (see the module text).
/// `confirm_occupied`: the user agreed to a compartment holding another variant.
pub async fn execute(db: &Db, actor: &Actor, card: &Card, confirm_occupied: bool) -> Result<Stored> {
    super::stock::retrying(|| async {
        let mut tx = db.begin_stock(&actor.user).await?;
        let r = execute_tx(&mut tx, actor, card, confirm_occupied).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await
}

async fn execute_tx(tx: &mut Tx, actor: &Actor, card: &Card, confirm_occupied: bool) -> Result<Stored> {
    let qty = card.quantity.filter(|q| q.is_finite() && *q > 0.0).ok_or_else(|| invalid("Menge (Stück) fehlt oder ist nicht größer als 0"))?;
    if qty > MAX_QTY {
        return Err(invalid(format!("Menge {qty} ist unplausibel groß (höchstens {MAX_QTY:.0} Stück je Karte)")));
    }
    let box_id = id(card.box_id).ok_or_else(|| invalid("Kiste fehlt"))?;
    let fach = norm_compartment(&card.compartment);
    // 1. the part
    let part_id = match (id(card.variant_id), id(card.part_id)) {
        (Some(v), p) => {
            let r = crud::lock_row(tx, "bauteilvariante", v).await?.ok_or_else(|| not_found(format!("Variante #{v} nicht gefunden")))?;
            let vp = r.int("bauteil_id").unwrap_or(0);
            if p.is_some_and(|p| p != vp) {
                return Err(invalid(format!("Variante #{v} gehört nicht zu Bauteil #{}", p.unwrap_or(0))));
            }
            vp
        }
        (None, Some(p)) => {
            crud::lock_row(tx, "bauteil", p).await?.ok_or_else(|| not_found(format!("Bauteil #{p} nicht gefunden")))?;
            p
        }
        (None, None) => {
            let name = clean(&card.part_name, MAX_NAME).ok_or_else(|| invalid("Bauteil fehlt: ein bestehendes wählen oder einen Namen angeben"))?;
            let typ = id(card.type_id).ok_or_else(|| invalid("Typ fehlt – jedes neue Bauteil braucht einen Typ aus dem Typ-Baum"))?;
            super::parts::check_type(tx, typ).await?;
            super::parts::ensure_unique(tx, "bauteil", &name, None).await?;
            let mut d = crate::data! {"bezeichnung" => name, "tree_typ_id" => typ};
            if let Some(i) = clean(&card.part_info, MAX_INFO) {
                d.insert("info".into(), Value::Text(i));
            }
            crud::insert(tx, "bauteil", &d).await?
        }
    };
    // 2. the variant (and its maker)
    let variant_id = match id(card.variant_id) {
        Some(v) => v,
        None => {
            let maker = match (id(card.manufacturer_id), clean(&card.manufacturer_name, MAX_NAME)) {
                (Some(a), _) => {
                    let r = crud::lock_ref(tx, "adr", a).await?.ok_or_else(|| not_found(format!("Hersteller: Adresse #{a} nicht gefunden")))?;
                    if r.int("hersteller").unwrap_or(0) == 0 {
                        return Err(invalid(format!("Adresse #{a} ({}) ist nicht als Hersteller gekennzeichnet", r.text("bezeichnung").unwrap_or_default())));
                    }
                    Some(a)
                }
                (None, Some(n)) => {
                    let found = tx.query("SELECT ID FROM adr WHERE LOWER(Bezeichnung) = LOWER(?) AND Hersteller <> 0 ORDER BY ID", &[Value::Text(n.clone())]).await?;
                    match found.first().and_then(|r| r.int("id")) {
                        Some(a) => Some(a),
                        None => Some(crud::insert(tx, "adr", &crate::data! {"bezeichnung" => n, "hersteller" => 1}).await?),
                    }
                }
                (None, None) => None,
            };
            if let Some(p) = id(card.package_id) {
                crud::lock_ref(tx, "gehause", p).await?.ok_or_else(|| not_found(format!("Gehäuse #{p} nicht gefunden")))?;
            }
            let mut d = crate::data! {"bauteil_id" => part_id, "smd" => 0, "status" => 0};
            for (k, v) in [("gehause_id", id(card.package_id)), ("adr_id", maker)] {
                if let Some(v) = v {
                    d.insert(k.into(), Value::Int(v));
                }
            }
            if let Some(n) = clean(&card.variant_name, MAX_NAME) {
                d.insert("bezeichnung".into(), Value::Text(n));
            }
            if let Some(a) = clean(&card.article_no, MAX_ARTICLE) {
                d.insert("artikelnr".into(), Value::Text(a));
            }
            if let Some(u) = clean(&card.datasheet_url, MAX_INFO) {
                // the source of the datasheet; the file itself is stored separately (Datenblätter)
                d.insert("info".into(), Value::Text(format!("Datenblatt: {u}").chars().take(MAX_INFO).collect()));
            }
            let v = crud::insert(tx, "bauteilvariante", &d).await?;
            // the package's picture becomes the variant's, as with every new variant
            super::parts::package_photo(tx, v, None, &d).await?;
            v
        }
    };
    // 3. the place
    crud::lock_box(tx, box_id).await?;
    super::fachraster::check_place(tx, box_id, fach.as_deref()).await?;
    let own = tx.query("SELECT ID, LagerNr AS f FROM bauteilkiste WHERE BauteilVariante_ID = ? AND Kiste_ID = ? ORDER BY ID", &[Value::Int(variant_id), Value::Int(box_id)]).await?;
    let entry = own.iter().find(|r| same_fach(r.text("f").as_deref(), fach.as_deref())).and_then(|r| r.int("id"));
    let entry = match entry {
        Some(e) => e,
        None => {
            if let Some(o) = occupant(tx, box_id, &fach, Some(variant_id)).await? {
                if !confirm_occupied {
                    return Err(conflict(format!("{o} – zum Einlagern trotzdem bestätigen oder ein anderes Fach wählen")));
                }
            }
            let mut d = crate::data! {"bauteil_id" => part_id, "bauteilvariante_id" => variant_id, "kiste_id" => box_id, "menge" => 0.0, "status" => 0};
            if let Some(f) = &fach {
                d.insert("lagernr".into(), Value::Text(f.clone()));
            }
            crud::insert(tx, "bauteilkiste", &d).await?
        }
    };
    // 4. the booking
    let b = super::stock::book_in_tx(tx, actor, &super::stock::Booking { bauteilkiste_id: Some(entry), delta: qty, reason: Some(REASON.into()), ..Default::default() }).await?;
    // 5. read back
    let part = name_of(tx, "bauteil", Some(part_id)).await?.unwrap_or_default();
    let vrow = crud::get_tx(tx, "bauteilvariante", variant_id).await?;
    let var = vrow.as_ref().and_then(|r| r.text("bezeichnung")).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("#{variant_id}"));
    let place = super::stock::place_text(tx, Some(box_id), &fach, None).await;
    let n = |x: f64| if x.fract() == 0.0 { format!("{x:.0}") } else { format!("{x}") };
    let text = format!("Bauteil {part}, Variante {var}, {place}: {} → {}", n(b.menge_vorher), n(b.menge_nachher));
    Ok(Stored { part_id, variant_id, bauteilkiste_id: entry, before: b.menge_vorher, after: b.menge_nachher, text })
}

/// Transfer card: pieces of a storage entry into another box / compartment.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct TransferCard {
    /// the storage entry (bauteilkiste) the pieces come from
    #[serde(default)]
    pub from_place_id: Option<i64>,
    #[serde(default)]
    pub box_id: Option<i64>,
    #[serde(default)]
    pub compartment: Option<String>,
    /// pieces; empty = the whole stock of the source
    #[serde(default)]
    pub quantity: Option<f64>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// A transfer card with what the database says about it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TransferView {
    #[serde(flatten)]
    pub card: TransferCard,
    pub part_id: Option<i64>,
    pub variant_id: Option<i64>,
    pub part: String,
    pub variant: String,
    /// the source place as text („Kiste „Sortiment“, Fach 01“), "" = unknown
    pub from: String,
    pub from_box_id: Option<i64>,
    /// pieces at the source
    pub available: f64,
    pub r#box: String,
    pub free: Vec<String>,
    pub occupied: Option<String>,
    pub warnings: Vec<String>,
}

/// The transfer card with names, the quantity (whole stock) and a compartment
/// when none is given, and the warnings.
pub async fn check_transfer(db: &Db, card: &TransferCard) -> Result<TransferView> {
    let mut tx = db.begin_read().await?;
    let r = check_transfer_tx(&mut tx, card).await;
    drop(tx);
    r
}

async fn check_transfer_tx(tx: &mut Tx, card: &TransferCard) -> Result<TransferView> {
    let mut c = card.clone();
    c.from_place_id = id(c.from_place_id);
    c.box_id = id(c.box_id);
    c.compartment = norm_compartment(&c.compartment);
    let mut warnings = Vec::new();
    let (mut part_id, mut variant_id, mut part, mut variant, mut from, mut from_box_id, mut from_fach, mut available) = (None, None, String::new(), String::new(), String::new(), None, None, 0.0);
    match c.from_place_id {
        Some(f) => match crud::get_tx(tx, "bauteilkiste", f).await? {
            Some(r) => {
                variant_id = r.int("bauteilvariante_id");
                part_id = r.int("bauteil_id");
                from_box_id = r.int("kiste_id");
                from_fach = norm_compartment(&r.text("lagernr"));
                available = r.float("menge").unwrap_or(0.0);
                from = super::stock::place_text(tx, from_box_id, &from_fach, None).await;
                match variant_id {
                    Some(v) => {
                        variant = super::stock::variant_name(tx, v).await;
                        if let Some(p) = crud::get_tx(tx, "bauteilvariante", v).await?.and_then(|r| r.int("bauteil_id")) {
                            part_id = Some(p);
                        }
                    }
                    None => warnings.push(format!("Lagerplatz #{f} hat keine Variante – nicht umlagerbar")),
                }
                part = name_of(tx, "bauteil", part_id).await?.unwrap_or_default();
            }
            None => {
                warnings.push(format!("Lagerplatz #{f} gibt es nicht"));
                c.from_place_id = None;
            }
        },
        None => warnings.push("Quelle fehlt: welcher Lagerplatz (bauteilkiste_id)?".into()),
    }
    if c.quantity.is_none() && available > 0.0 {
        c.quantity = Some(available);
    }
    let mut boxname = String::new();
    let mut free = Vec::new();
    let mut occupied = None;
    if let Some(b) = c.box_id {
        match name_of(tx, "kiste", Some(b)).await? {
            Some(n) => {
                boxname = n;
                free = free_in_tx(tx, b, MAX_FREE).await?;
                if c.compartment.is_none() {
                    // the variant's own place in that box (not the source), else the first free one
                    let own = match variant_id {
                        Some(v) => tx.query("SELECT ID, LagerNr AS f FROM bauteilkiste WHERE BauteilVariante_ID = ? AND Kiste_ID = ? ORDER BY ID", &[Value::Int(v), Value::Int(b)]).await?,
                        None => vec![],
                    };
                    c.compartment = own.iter().find(|r| r.int("id") != c.from_place_id).and_then(|r| norm_compartment(&r.text("f"))).or_else(|| free.first().cloned());
                }
                occupied = occupant(tx, b, &c.compartment, variant_id).await?;
                if c.box_id == from_box_id && same_fach(c.compartment.as_deref(), from_fach.as_deref()) {
                    warnings.push("Ziel ist derselbe Lagerplatz wie die Quelle".into());
                }
            }
            None => {
                warnings.push(format!("Kiste #{b} gibt es nicht"));
                c.box_id = None;
            }
        }
    } else {
        warnings.push("Zielkiste fehlt".into());
    }
    match c.quantity {
        Some(q) if q.is_finite() && q > 0.0 => {
            if c.from_place_id.is_some() && q > available + 1e-9 {
                warnings.push(format!("Am Quellplatz liegen nur {} Stück", fmt_qty(available)));
            }
        }
        _ => warnings.push("Menge fehlt".into()),
    }
    Ok(TransferView { card: c, part_id, variant_id, part, variant, from, from_box_id, available, r#box: boxname, free, occupied, warnings })
}

fn fmt_qty(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{x:.0}")
    } else {
        format!("{x}")
    }
}

/// Runs a transfer card in one booking transaction as `actor` (see the module text).
pub async fn execute_transfer(db: &Db, actor: &Actor, card: &TransferCard, confirm_occupied: bool) -> Result<Stored> {
    super::stock::retrying(|| async {
        let mut tx = db.begin_stock(&actor.user).await?;
        let r = execute_transfer_tx(&mut tx, actor, card, confirm_occupied).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await
}

async fn execute_transfer_tx(tx: &mut Tx, actor: &Actor, card: &TransferCard, confirm_occupied: bool) -> Result<Stored> {
    let from = id(card.from_place_id).ok_or_else(|| invalid("Quelle fehlt: welcher Lagerplatz?"))?;
    let box_id = id(card.box_id).ok_or_else(|| invalid("Zielkiste fehlt"))?;
    let qty = card.quantity.filter(|q| q.is_finite() && *q > 0.0).ok_or_else(|| invalid("Menge (Stück) fehlt oder ist nicht größer als 0"))?;
    if qty > MAX_QTY {
        return Err(invalid(format!("Menge {qty} ist unplausibel groß (höchstens {MAX_QTY:.0} Stück je Karte)")));
    }
    let fach = norm_compartment(&card.compartment);
    let src = crud::get_tx(tx, "bauteilkiste", from).await?.ok_or_else(|| not_found(format!("Lagerplatz #{from} nicht gefunden")))?;
    let variant_id = src.int("bauteilvariante_id").ok_or_else(|| invalid(format!("Lagerplatz #{from} hat keine Variante")))?;
    let from_text = super::stock::place_text(tx, src.int("kiste_id"), &norm_compartment(&src.text("lagernr")), None).await;
    let (a, b) = super::stock::transfer_in_tx(tx, actor, from, box_id, qty, fach.clone(), false).await?;
    // checked with the variant, its places and the target box locked (an error rolls the transfer back)
    if let Some(o) = occupant(tx, box_id, &fach, Some(variant_id)).await? {
        if !confirm_occupied {
            return Err(conflict(format!("{o} – zum Umlagern trotzdem bestätigen oder ein anderes Fach wählen")));
        }
    }
    // the source may not go below zero (the booking checks the stock as locked)
    if a.menge_nachher < -1e-9 {
        return Err(invalid(format!("Am Quellplatz liegen nur {} Stück", fmt_qty(a.menge_vorher))));
    }
    let part_id = crud::get_tx(tx, "bauteilvariante", variant_id).await?.and_then(|r| r.int("bauteil_id")).unwrap_or(0);
    let part = name_of(tx, "bauteil", Some(part_id)).await?.unwrap_or_default();
    let var = super::stock::variant_name(tx, variant_id).await;
    let place = super::stock::place_text(tx, Some(box_id), &fach, None).await;
    let n = fmt_qty;
    let text = format!(
        "Bauteil {part}, Variante {var}: {} Stück von {from_text} ({} → {}) nach {place} ({} → {})",
        n(qty),
        n(a.menge_vorher),
        n(a.menge_nachher),
        n(b.menge_vorher),
        n(b.menge_nachher)
    );
    Ok(Stored { part_id, variant_id, bauteilkiste_id: b.bauteilkiste_id, before: b.menge_vorher, after: b.menge_nachher, text })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn db(dir: &std::path::Path) -> Db {
        let db = crate::db::test_db(dir).await;
        db.execute_raw(
            "INSERT INTO tree_typ (ID, Bezeichnung) VALUES (1, 'Steckverbinder');
             INSERT INTO kiste (ID, Bezeichnung, Groesse) VALUES (5, 'Sortiment', '4x2');
             INSERT INTO gehause (ID, Bezeichnung) VALUES (3, 'THT');
             INSERT INTO bauteil (ID, Bezeichnung, tree_typ_ID) VALUES (10, 'Stiftleiste 2x12', 1);
             INSERT INTO bauteilvariante (ID, Bauteil_ID, Bezeichnung, SMD, Status) VALUES (20, 10, 'RM 2.54', 0, 0);
             INSERT INTO bauteilkiste (ID, Bauteil_ID, BauteilVariante_ID, Kiste_ID, LagerNr, Menge, Status) VALUES (30, 10, 20, 5, '01', 4, 0);",
        )
        .await
        .unwrap();
        db
    }

    fn actor() -> Actor {
        Actor::new("anna")
    }

    fn new_card() -> Card {
        Card {
            part_name: Some("Wannenstecker 24-polig".into()),
            type_id: Some(1),
            variant_name: Some("RM 2.54 (unsicher: evtl. 1.27)".into()),
            package_id: Some(3),
            manufacturer_name: Some("Würth".into()),
            article_no: Some("61202421621".into()),
            box_id: Some(5),
            quantity: Some(20.0),
            ..Default::default()
        }
    }

    async fn count(db: &Db, table: &str) -> i64 {
        db.query(&format!("SELECT COUNT(*) AS n FROM {table}"), &[]).await.unwrap()[0].int("n").unwrap_or(0)
    }

    #[tokio::test]
    async fn check_names_things_and_proposes_a_free_compartment() {
        let d = tempfile::tempdir().unwrap();
        let db = db(d.path()).await;
        let v = check(&db, &new_card()).await.unwrap();
        assert_eq!(v.r#box, "Sortiment");
        assert_eq!(v.package, "THT");
        assert_eq!(v.card.compartment.as_deref(), Some("02"), "01 is taken");
        assert_eq!(v.free.first().map(String::as_str), Some("02"));
        assert!(v.occupied.is_none() && v.warnings.is_empty(), "{v:?}");
        // a part name that exists: the existing part is taken
        let v = check(&db, &Card { part_name: Some("stiftleiste 2X12".into()), compartment: Some("1".into()), ..new_card() }).await.unwrap();
        assert_eq!(v.card.part_id, Some(10));
        assert!(v.warnings.iter().any(|w| w.contains("gibt es schon")), "{v:?}");
        assert!(v.occupied.as_deref().is_some_and(|o| o.contains("Fach 01") && o.contains("Stiftleiste")), "{v:?}");
        // the same variant in its own compartment is not "occupied"
        let v = check(&db, &Card { variant_id: Some(20), compartment: Some("01".into()), ..Default::default() }).await.unwrap();
        assert!(v.occupied.is_none() && v.card.part_id == Some(10));
        assert!(v.warnings.iter().any(|w| w.contains("Menge")));
        assert_eq!(free_compartments(&db, 5).await.unwrap(), ["02", "03", "04", "05", "06", "07", "08"]);
    }

    #[tokio::test]
    async fn execute_creates_everything_in_one_transaction_and_reads_back() {
        let d = tempfile::tempdir().unwrap();
        let db = db(d.path()).await;
        let s = execute(&db, &actor(), &Card { compartment: Some("2".into()), ..new_card() }, false).await.unwrap();
        assert_eq!((s.before, s.after), (0.0, 20.0));
        assert_eq!(s.text, "Bauteil Wannenstecker 24-polig, Variante RM 2.54 (unsicher: evtl. 1.27), Kiste „Sortiment“, Fach 02: 0 → 20");
        let mv = db.query("SELECT Grund AS g, UserName AS u, PMMenge AS pm FROM bauteilbewegung WHERE BauteilKiste_ID = ?", &[Value::Int(s.bauteilkiste_id)]).await.unwrap();
        assert_eq!(mv.len(), 1);
        assert_eq!(mv[0].text("g").as_deref(), Some(REASON));
        assert_eq!(mv[0].text("u").as_deref(), Some("anna"));
        let maker = db.query("SELECT a.Bezeichnung AS n, a.Hersteller AS h FROM bauteilvariante v JOIN adr a ON a.ID = v.Adr_ID WHERE v.ID = ?", &[Value::Int(s.variant_id)]).await.unwrap();
        assert_eq!(maker[0].text("n").as_deref(), Some("Würth"));
        // again into the same place: booked onto it, the maker found again
        let again = execute(&db, &actor(), &Card { part_id: Some(s.part_id), part_name: None, variant_id: Some(s.variant_id), box_id: Some(5), compartment: Some("02".into()), quantity: Some(5.0), ..Default::default() }, false).await.unwrap();
        assert_eq!((again.bauteilkiste_id, again.before, again.after), (s.bauteilkiste_id, 20.0, 25.0));
        assert_eq!(count(&db, "adr").await, 1);
    }

    #[tokio::test]
    async fn a_failure_leaves_nothing_behind() {
        let d = tempfile::tempdir().unwrap();
        let db = db(d.path()).await;
        let before = [count(&db, "adr").await, count(&db, "bauteil").await, count(&db, "bauteilvariante").await, count(&db, "bauteilkiste").await, count(&db, "bauteilbewegung").await];
        // the box does not exist: maker, part and variant were already created in the transaction
        let e = execute(&db, &actor(), &Card { box_id: Some(99), ..new_card() }, false).await.unwrap_err();
        assert!(format!("{e:#}").contains("Kiste #99"), "{e:#}");
        // occupied compartment without confirmation
        let e = execute(&db, &actor(), &Card { compartment: Some("01".into()), ..new_card() }, false).await.unwrap_err();
        assert!(format!("{e:#}").contains("belegt"), "{e:#}");
        // a new part whose name exists
        let e = execute(&db, &actor(), &Card { part_name: Some("STIFTLEISTE 2x12".into()), ..new_card() }, false).await.unwrap_err();
        assert!(format!("{e:#}").contains("existiert bereits"), "{e:#}");
        // no type for a new part
        assert!(execute(&db, &actor(), &Card { type_id: None, ..new_card() }, false).await.is_err());
        // a quantity far beyond any bag or reel (a proposal off by orders of magnitude)
        let e = execute(&db, &actor(), &Card { quantity: Some(1e12), ..new_card() }, false).await.unwrap_err();
        assert!(format!("{e:#}").contains("unplausibel"), "{e:#}");
        assert!(check(&db, &Card { quantity: Some(1e12), ..new_card() }).await.unwrap().warnings.iter().any(|w| w.contains("unplausibel")));
        let after = [count(&db, "adr").await, count(&db, "bauteil").await, count(&db, "bauteilvariante").await, count(&db, "bauteilkiste").await, count(&db, "bauteilbewegung").await];
        assert_eq!(before, after, "rolled back");
        // confirmed: the occupied compartment is used
        let s = execute(&db, &actor(), &Card { compartment: Some("01".into()), ..new_card() }, true).await.unwrap();
        assert!(s.text.contains("Fach 01: 0 → 20"), "{}", s.text);
    }

    #[tokio::test]
    async fn transfer_card_checks_and_moves_booked_stock() {
        let d = tempfile::tempdir().unwrap();
        let db = db(d.path()).await;
        db.execute_raw("INSERT INTO kiste (ID, Bezeichnung, Groesse) VALUES (6, 'ESP Module', '2x2');").await.unwrap();
        // check: names, whole stock as quantity, the first free compartment
        let v = check_transfer(&db, &TransferCard { from_place_id: Some(30), box_id: Some(6), ..Default::default() }).await.unwrap();
        assert_eq!((v.part.as_str(), v.r#box.as_str(), v.available), ("Stiftleiste 2x12", "ESP Module", 4.0));
        assert_eq!(v.card.quantity, Some(4.0));
        assert_eq!(v.card.compartment.as_deref(), Some("01"));
        assert!(v.warnings.is_empty() && v.occupied.is_none(), "{v:?}");
        assert!(v.from.contains("Sortiment") && v.from.contains("01"), "{}", v.from);
        // too many pieces, the source itself as target
        let v = check_transfer(&db, &TransferCard { from_place_id: Some(30), box_id: Some(5), compartment: Some("1".into()), quantity: Some(9.0), ..Default::default() }).await.unwrap();
        assert!(v.warnings.iter().any(|w| w.contains("nur 4")), "{v:?}");
        assert!(v.warnings.iter().any(|w| w.contains("derselbe")), "{v:?}");
        // execute: out at the source, in at the target, both journaled, nothing new stored
        let s = execute_transfer(&db, &actor(), &TransferCard { from_place_id: Some(30), box_id: Some(6), compartment: Some("2".into()), quantity: Some(3.0), ..Default::default() }, false).await.unwrap();
        assert_eq!((s.before, s.after, s.variant_id), (0.0, 3.0, 20));
        assert!(s.text.contains("3 Stück von") && s.text.contains("(4 → 1)") && s.text.contains("Fach 02 (0 → 3)"), "{}", s.text);
        let total = db.query("SELECT SUM(Menge) AS m FROM bauteilkiste WHERE BauteilVariante_ID = 20", &[]).await.unwrap()[0].float("m").unwrap();
        assert_eq!(total, 4.0, "moved, not doubled");
        let mv = db.query("SELECT Grund AS g, UserName AS u FROM bauteilbewegung ORDER BY ID", &[]).await.unwrap();
        assert_eq!(mv.len(), 2);
        assert!(mv.iter().all(|r| r.text("g").unwrap_or_default().starts_with("Umlagerung") && r.text("u").as_deref() == Some("anna")));
        // again without a compartment: the check proposes the variant's own place in that box
        let v = check_transfer(&db, &TransferCard { from_place_id: Some(30), box_id: Some(6), ..Default::default() }).await.unwrap();
        assert_eq!(v.card.compartment.as_deref(), Some("02"));
    }

    #[tokio::test]
    async fn a_refused_transfer_leaves_nothing_behind() {
        let d = tempfile::tempdir().unwrap();
        let db = db(d.path()).await;
        db.execute_raw(
            "INSERT INTO kiste (ID, Bezeichnung, Groesse) VALUES (6, 'ESP Module', '2x2');
             INSERT INTO bauteilvariante (ID, Bauteil_ID, Bezeichnung, SMD, Status) VALUES (21, 10, 'RM 1.27', 0, 0);
             INSERT INTO bauteilkiste (ID, Bauteil_ID, BauteilVariante_ID, Kiste_ID, LagerNr, Menge, Status) VALUES (31, 10, 21, 6, '01', 2, 0);",
        )
        .await
        .unwrap();
        let rows = |db: Db| async move { (count(&db, "bauteilkiste").await, count(&db, "bauteilbewegung").await) };
        let before = rows(db.clone()).await;
        let card = |q: f64, f: &str| TransferCard { from_place_id: Some(30), box_id: Some(6), compartment: Some(f.into()), quantity: Some(q), ..Default::default() };
        // more than the source holds: the target place created in the transaction goes again
        let e = execute_transfer(&db, &actor(), &card(9.0, "03"), false).await.unwrap_err();
        assert!(format!("{e:#}").contains("4"), "{e:#}");
        // a compartment with another variant, unconfirmed
        let e = execute_transfer(&db, &actor(), &card(1.0, "01"), false).await.unwrap_err();
        assert!(format!("{e:#}").contains("belegt"), "{e:#}");
        // no such box / no such place
        assert!(execute_transfer(&db, &actor(), &TransferCard { box_id: Some(99), ..card(1.0, "03") }, false).await.is_err());
        assert!(execute_transfer(&db, &actor(), &TransferCard { from_place_id: Some(999), ..card(1.0, "03") }, false).await.is_err());
        assert_eq!(rows(db.clone()).await, before, "rolled back");
        let stock = db.query("SELECT Menge AS m FROM bauteilkiste WHERE ID = 30", &[]).await.unwrap()[0].float("m").unwrap();
        assert_eq!(stock, 4.0);
        // confirmed: into the occupied compartment
        execute_transfer(&db, &actor(), &card(1.0, "01"), true).await.unwrap();
    }

    #[test]
    fn master_data_needs_the_parts_right() {
        assert!(creates_master_data(&new_card()));
        assert!(!creates_master_data(&Card { variant_id: Some(20), ..Default::default() }));
        assert!(creates_master_data(&Card { part_id: Some(10), ..Default::default() }), "a new variant");
        // an existing variant: a maker name the model added is not used, so no right `teile` is needed
        assert!(!creates_master_data(&Card { variant_id: Some(20), manufacturer_name: Some("Würth".into()), part_name: Some("x".into()), ..Default::default() }));
    }
}
