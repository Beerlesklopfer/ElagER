// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The material that confirmed customer order confirmations (AB) reserve,
//! seen from the part: per variant what is reserved, for which ABs, and what
//! is free (available stock less the open reservations). The claims are those
//! of `domain::customer_ab` (`elager_kundenab_reservierung`, v50): made when an
//! AB is confirmed, ended when it is invoiced or cancelled, consumed by
//! withdrawals booked for the AB's project. Nothing here books or writes;
//! EleLa's `bauteilkiste.MengeRes` stays untouched.
//!
//! A withdrawal that takes the free quantity below zero is booked anyway and
//! gets a warning naming the ABs ([`withdrawal_warning`]).

use super::customer_ab::{self as ab, de_qty, open_claims};
use crate::db::{Db, RowExt, Tx, Value};
use anyhow::Result;
use rust_decimal::Decimal;
use serde::Serialize;
use std::collections::BTreeMap;

/// One AB holding a reservation on a variant.
#[derive(Debug, Clone, Serialize)]
pub struct ReservedBy {
    pub kundenab_id: i64,
    /// AB<Jahr>-NNNN
    pub nummer: Option<String>,
    pub kunde: Option<String>,
    pub projekt_id: Option<i64>,
    /// pieces still reserved (not yet withdrawn for the AB's project)
    pub menge: Decimal,
}

/// The reservations on one variant.
#[derive(Debug, Clone, Serialize)]
pub struct VariantReservation {
    pub variante_id: i64,
    pub bauteil_id: Option<i64>,
    /// available stock (as EleLa counts it: without blocked places and project boxes)
    pub bestand: Decimal,
    /// pieces reserved by confirmed ABs and not yet withdrawn
    pub reserviert: Decimal,
    /// bestand − reserviert (negative: more reserved than there is)
    pub frei: Decimal,
    /// the ABs, first confirmed first
    pub auftraege: Vec<ReservedBy>,
}

impl VariantReservation {
    /// „AB2026-0003 (Kunde X): 5 Stück“ per AB, except those of `except_project`.
    pub fn text(&self, except_project: Option<i64>) -> Vec<String> {
        self.auftraege
            .iter()
            .filter(|a| except_project.is_none() || a.projekt_id != except_project)
            .map(|a| {
                let nr = a.nummer.clone().unwrap_or_else(|| format!("#{}", a.kundenab_id));
                match a.kunde.as_deref().filter(|k| !k.is_empty()) {
                    Some(k) => format!("{nr} ({k}): {} Stück", de_qty(a.menge)),
                    None => format!("{nr}: {} Stück", de_qty(a.menge)),
                }
            })
            .collect()
    }
}

fn ids(v: &[i64]) -> String {
    v.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// The reservations per variant: of the variants in `only` (all reserved
/// variants with `None`). Variants without open reservations are left out;
/// without the AB tables (before v50) the map is empty.
pub async fn of_variants(db: &Db, only: Option<&[i64]>) -> Result<BTreeMap<i64, VariantReservation>> {
    if only.is_some_and(<[i64]>::is_empty) {
        return Ok(BTreeMap::new());
    }
    let mut tx = db.begin_read().await?;
    of_variants_tx(&mut tx, only).await
}

async fn of_variants_tx(tx: &mut Tx, only: Option<&[i64]>) -> Result<BTreeMap<i64, VariantReservation>> {
    let mut out = BTreeMap::new();
    if !ab::available(&tx.schema) {
        return Ok(out);
    }
    let filter = only.map(|v| format!(" AND BauteilVariante_ID IN ({})", ids(v))).unwrap_or_default();
    let rows = tx
        .query(&format!("SELECT DISTINCT BauteilVariante_ID FROM {} WHERE Status = 'aktiv'{filter}", ab::RESERVATIONS), &[])
        .await?;
    let variants: Vec<i64> = rows.iter().filter_map(|r| r.int("bauteilvariante_id")).collect();
    if variants.is_empty() {
        return Ok(out);
    }
    // per variant and AB what is still open, in the order the claims were made
    let mut per: BTreeMap<i64, Vec<(i64, Decimal)>> = BTreeMap::new();
    for v in &variants {
        let mut list: Vec<(i64, Decimal)> = Vec::new();
        for c in open_claims(tx, *v).await? {
            match list.iter_mut().find(|(a, _)| *a == c.ab) {
                Some(e) => e.1 += c.open,
                None => list.push((c.ab, c.open)),
            }
        }
        list.retain(|(_, m)| *m > Decimal::ZERO);
        if !list.is_empty() {
            per.insert(*v, list);
        }
    }
    if per.is_empty() {
        return Ok(out);
    }
    let abs: Vec<i64> = per.values().flatten().map(|(a, _)| *a).collect();
    let heads = tx.query(&format!("SELECT ID, Nummer, Kunde_Name, Projekt_ID FROM {} WHERE ID IN ({})", ab::TABLE, ids(&abs)), &[]).await?;
    let head = |id: i64| heads.iter().find(|h| h.int("id") == Some(id));
    let vs: Vec<i64> = per.keys().copied().collect();
    let stock = tx
        .query(
            &format!("SELECT v.ID, v.Bauteil_ID, {} AS bestand FROM bauteilvariante v WHERE v.ID IN ({})", super::parts::avail_sql("v.ID"), ids(&vs)),
            &[],
        )
        .await?;
    for (v, list) in per {
        let s = stock.iter().find(|r| r.int("id") == Some(v));
        let bestand = Decimal::try_from(s.and_then(|r| r.float("bestand")).unwrap_or(0.0)).unwrap_or_default().round_dp(4);
        let auftraege: Vec<ReservedBy> = list
            .into_iter()
            .map(|(a, menge)| {
                let h = head(a);
                ReservedBy {
                    kundenab_id: a,
                    nummer: h.and_then(|h| h.text("nummer")).filter(|s| !s.is_empty()),
                    kunde: h.and_then(|h| h.text("kunde_name")).filter(|s| !s.is_empty()),
                    projekt_id: h.and_then(|h| h.int("projekt_id")).filter(|p| *p > 0),
                    menge: menge.round_dp(4),
                }
            })
            .collect();
        let reserviert: Decimal = auftraege.iter().map(|a| a.menge).sum();
        out.insert(
            v,
            VariantReservation { variante_id: v, bauteil_id: s.and_then(|r| r.int("bauteil_id")), bestand, reserviert, frei: bestand - reserviert, auftraege },
        );
    }
    Ok(out)
}

/// The reservations on variant `v` (None: nothing reserved).
pub async fn of_variant(db: &Db, v: i64) -> Result<Option<VariantReservation>> {
    Ok(of_variants(db, Some(&[v])).await?.remove(&v))
}

/// The variant a booking goes to (place or variant given).
pub async fn variant_of_place(db: &Db, bauteilkiste_id: i64) -> Result<Option<i64>> {
    Ok(db.scalar("SELECT BauteilVariante_ID FROM bauteilkiste WHERE ID = ?", &[Value::Int(bauteilkiste_id)]).await?.as_i64())
}

/// The warning after a withdrawal of variant `v` (for project `projekt`) when
/// it took the free quantity below zero: `before` is the state before it
/// (None: nothing was reserved, no warning). ABs of the withdrawing project
/// are not named – the withdrawal consumes their reservation.
/// `details`: name the ABs and customers (only for those who may see sales
/// documents); else only the quantity and the number of ABs.
pub async fn withdrawal_warning(db: &Db, v: i64, projekt: Option<i64>, before: Option<&VariantReservation>, details: bool) -> Result<Option<String>> {
    let Some(before) = before else { return Ok(None) };
    let Some(after) = of_variant(db, v).await? else { return Ok(None) };
    if after.frei >= Decimal::ZERO || after.frei >= before.frei {
        return Ok(None);
    }
    let names = after.text(projekt);
    if names.is_empty() {
        return Ok(None);
    }
    let whom = if details {
        names.join(", ")
    } else {
        let n: Decimal = after.auftraege.iter().filter(|a| projekt.is_none() || a.projekt_id != projekt).map(|a| a.menge).sum();
        format!("{} Stück in {} Auftragsbestätigung(en)", de_qty(n), names.len())
    };
    Ok(Some(format!("Entnahme aus reserviertem Material (frei jetzt {}): reserviert für {whom}", de_qty(after.frei))))
}

impl ReservedBy {
    /// Without AB and customer (for those who may not see sales documents).
    fn redact(&mut self) {
        self.kundenab_id = 0;
        self.nummer = None;
        self.kunde = None;
        self.projekt_id = None;
    }
}

impl VariantReservation {
    /// Only the quantities: no AB, no customer.
    pub fn redact(&mut self) {
        self.auftraege.iter_mut().for_each(ReservedBy::redact);
    }
}

/// [`annotate`]d rows without AB and customer, only the quantities.
pub fn redact_rows(rows: &mut [crate::db::Row]) {
    for r in rows.iter_mut() {
        if let Some(Value::Json(serde_json::Value::Array(list))) = r.get_mut("ab_auftraege") {
            for a in list.iter_mut() {
                if let Some(o) = a.as_object_mut() {
                    o.retain(|k, _| k == "menge");
                }
            }
        }
    }
}

fn num(d: Decimal) -> Value {
    use rust_decimal::prelude::ToPrimitive;
    Value::Float(d.to_f64().unwrap_or(0.0))
}

/// Adds `ab_reserviert`, `ab_frei` and `ab_auftraege` (the ABs) to rows of
/// variants or storage places; `key` names the variant column. Rows of
/// variants without reservations stay as they are.
pub async fn annotate(db: &Db, rows: &mut [crate::db::Row], key: &str) -> Result<()> {
    let mut vs: Vec<i64> = rows.iter().filter_map(|r| r.int(key)).collect();
    vs.sort_unstable();
    vs.dedup();
    let map = of_variants(db, Some(&vs)).await?;
    for r in rows.iter_mut() {
        let Some(res) = r.int(key).and_then(|v| map.get(&v)) else { continue };
        r.insert("ab_reserviert".into(), num(res.reserviert));
        r.insert("ab_frei".into(), num(res.frei));
        r.insert("ab_auftraege".into(), Value::Json(serde_json::to_value(&res.auftraege)?));
    }
    Ok(())
}

/// Adds `ab_reserviert` (sum over the part's variants) to rows of parts. Only
/// the parts of these rows and only the open claims (no AB headers, no stock):
/// the part list runs on every search.
pub async fn annotate_parts(db: &Db, rows: &mut [crate::db::Row]) -> Result<()> {
    let parts: Vec<i64> = rows.iter().filter_map(|r| r.int("id")).collect();
    if parts.is_empty() {
        return Ok(());
    }
    let mut tx = db.begin_read().await?;
    if !ab::available(&tx.schema) {
        return Ok(());
    }
    let reserved = tx
        .query(
            &format!(
                "SELECT DISTINCT r.BauteilVariante_ID, v.Bauteil_ID FROM {} r JOIN bauteilvariante v ON v.ID = r.BauteilVariante_ID \
                 WHERE r.Status = 'aktiv' AND v.Bauteil_ID IN ({})",
                ab::RESERVATIONS,
                ids(&parts)
            ),
            &[],
        )
        .await?;
    let mut per: BTreeMap<i64, Decimal> = BTreeMap::new();
    for r in &reserved {
        let (Some(v), Some(b)) = (r.int("bauteilvariante_id"), r.int("bauteil_id")) else { continue };
        let open: Decimal = open_claims(&mut tx, v).await?.iter().map(|c| c.open).sum();
        if open > Decimal::ZERO {
            *per.entry(b).or_default() += open;
        }
    }
    for r in rows.iter_mut() {
        if let Some(m) = r.int("id").and_then(|b| per.get(&b)) {
            r.insert("ab_reserviert".into(), num(m.round_dp(4)));
        }
    }
    Ok(())
}

/// [`redact_rows`] on JSON (anywhere in it): for the AI chat of the GUI, whose
/// users may lack the right for sales documents and whose model may be external.
pub fn redact_json(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                if k == "ab_auftraege" || k == "auftraege" {
                    if let serde_json::Value::Array(list) = x {
                        for a in list.iter_mut() {
                            if let Some(o) = a.as_object_mut() {
                                o.retain(|k, _| k == "menge");
                            }
                        }
                        continue;
                    }
                }
                redact_json(x);
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(redact_json),
        _ => {}
    }
}
