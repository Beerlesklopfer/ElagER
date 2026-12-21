// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! REST endpoints of the supplier interfaces (`/api/shops/…`, shop `digikey`
//! or `mouser`), merged into the
//! `/api` router inside its login layer. Rights ([`crate::api::route_right`]):
//! searching and product details need a login (reading); status and the
//! connection test `einstellungen` (and, like the other server tools, only
//! locally, with the token or logged in); offers and the refresh
//! `bestellungen` (creating the shop's address also `teile`); taking data
//! over into a part `teile`.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value as J};

use super::apply::{self, AdoptRequest, OfferRequest, Scope};
use super::{digikey, mouser, Client, ShopClient};
use crate::api::{server_tools_allowed, Access, ApiError, Shared, User};
use crate::auth::Right;
use crate::domain::DomainError;
use crate::settings::ElagerIni;

type R<T> = std::result::Result<Json<T>, ApiError>;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/shops", get(list))
        .route("/shops/{shop}/status", get(status))
        .route("/shops/{shop}/test", post(test))
        .route("/shops/{shop}/search", get(search))
        .route("/shops/{shop}/product", get(product))
        .route("/shops/{shop}/offer", post(offer))
        .route("/shops/{shop}/adopt", post(adopt))
        .route("/shops/{shop}/refresh", post(refresh))
}

fn ini(st: &Shared) -> Result<ElagerIni, ApiError> {
    Ok(ElagerIni::load(st.elager_ini.clone())?)
}

/// The client of shop `shop` (DigiKey, Mouser) or a clear refusal.
fn client(st: &Shared, shop: &str) -> Result<Client, ApiError> {
    Ok(Client::from_ini(&ini(st)?, shop)?)
}

fn is_mouser(shop: &str) -> bool {
    shop.trim().eq_ignore_ascii_case(mouser::SHOP)
}

fn writable(st: &Shared) -> Result<(), ApiError> {
    if st.db.readonly {
        return Err(DomainError::Conflict("ElagER läuft schreibgeschützt (--readonly): nichts wird übernommen".into()).into());
    }
    Ok(())
}

/// The shops and whether they are set up (no keys, no counters).
async fn list(State(st): State<Shared>) -> R<J> {
    let ini = ini(&st)?;
    let d = digikey::settings(&ini);
    let m = mouser::settings(&ini);
    Ok(Json(json!([
        {"id": digikey::SHOP, "name": "DigiKey", "configured": d.configured, "sandbox": d.sandbox},
        {"id": mouser::SHOP, "name": "Mouser", "configured": m.configured, "sandbox": false},
    ])))
}

async fn status(State(st): State<Shared>, access: Access, Path(shop): Path<String>) -> R<J> {
    server_tools_allowed(&st, &access, &[Right::Einstellungen])?;
    super::shop_name(&shop)?;
    let ini = ini(&st)?;
    let v = if is_mouser(&shop) { serde_json::to_value(mouser::status(&ini).await) } else { serde_json::to_value(digikey::status(&ini).await) };
    Ok(Json(v.map_err(anyhow::Error::from)?))
}

/// DigiKey: fetches a new token (proves client id, secret and the
/// subscription, no product call). Mouser: one part number search (proves the
/// Search API key, counts as one call).
async fn test(State(st): State<Shared>, access: Access, Path(shop): Path<String>) -> R<J> {
    server_tools_allowed(&st, &access, &[Right::Einstellungen])?;
    match client(&st, &shop)? {
        Client::DigiKey(c) => {
            let valid = c.test().await?;
            Ok(Json(json!({"ok": true, "shop": digikey::SHOP, "sandbox": c.config().sandbox, "token_valid_s": valid.as_secs()})))
        }
        Client::Mouser(c) => {
            let currency = c.test().await?;
            Ok(Json(json!({"ok": true, "shop": mouser::SHOP, "currency": currency})))
        }
    }
}

#[derive(Deserialize)]
struct SearchQ {
    q: String,
    limit: Option<usize>,
}

async fn search(State(st): State<Shared>, Path(shop): Path<String>, Query(q): Query<SearchQ>) -> R<super::SearchResult> {
    let c = client(&st, &shop)?;
    Ok(Json(c.search(&q.q, q.limit.unwrap_or(10), false).await?))
}

#[derive(Deserialize)]
struct ProductQ {
    nr: String,
}

async fn product(State(st): State<Shared>, Path(shop): Path<String>, Query(q): Query<ProductQ>) -> R<super::Product> {
    let c = client(&st, &shop)?;
    Ok(Json(c.details(&q.nr, false).await?))
}

async fn offer(State(st): State<Shared>, access: Access, User(a): User, Path(shop): Path<String>, Json(b): Json<OfferRequest>) -> R<apply::OfferResult> {
    writable(&st)?;
    // a new address is master data
    if let Access::Session(u) = &access {
        if b.create_supplier && !u.may(Right::Teile) {
            return Err(DomainError::Forbidden(format!("Keine Berechtigung: die Adresse anlegen braucht das Recht „{}“", Right::Teile.label())).into());
        }
    }
    let c = client(&st, &shop)?;
    Ok(Json(apply::create_offer(&st.db, &a, &c, &b).await?))
}

async fn adopt(State(st): State<Shared>, User(a): User, Path(shop): Path<String>, Json(b): Json<AdoptRequest>) -> R<apply::AdoptReport> {
    writable(&st)?;
    let c = client(&st, &shop)?;
    Ok(Json(apply::adopt(&st.db, &a, &c, &b).await?))
}

#[derive(Deserialize, Default)]
struct RefreshB {
    part_id: Option<i64>,
    variant_id: Option<i64>,
}

async fn refresh(State(st): State<Shared>, User(a): User, Path(shop): Path<String>, Json(b): Json<RefreshB>) -> R<apply::RefreshReport> {
    writable(&st)?;
    let ini = ini(&st)?;
    let c = Client::from_ini(&ini, &shop)?;
    let (scope, max) = match (b.variant_id, b.part_id) {
        (Some(v), _) => (Scope::Variant(v), u32::MAX),
        (None, Some(p)) => (Scope::Part(p), u32::MAX),
        // all offers: at most as many calls as a nightly run
        (None, None) => (Scope::All, super::nightly(&ini, super::ShopClient::shop(&c)).max),
    };
    Ok(Json(apply::refresh(&st.db, &a, &c, scope, max).await?))
}

/// Tests: the offer handler with a given access (rights of a session).
#[cfg(test)]
pub(crate) async fn offer_for_test(st: Shared, access: Access, b: J) -> Result<apply::OfferResult, ApiError> {
    offer_for_test_at(st, access, "digikey", b).await
}

/// Tests: the offer handler of shop `shop` with a given access.
#[cfg(test)]
pub(crate) async fn offer_for_test_at(st: Shared, access: Access, shop: &str, b: J) -> Result<apply::OfferResult, ApiError> {
    let b: OfferRequest = serde_json::from_value(b).map_err(anyhow::Error::from)?;
    offer(State(st), access, User(crate::domain::Actor::new("t")), Path(shop.into()), Json(b)).await.map(|j| j.0)
}
