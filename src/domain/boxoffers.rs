// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Supplier offers of a box template (ElagER extension v12, table
//! `elager_kistenart_angebot`): a template has one maker but any number of
//! suppliers, each with its order number, order link, price per pack and pack
//! size, like the supplier offers of a variant (`bauteiladr`).

use super::{invalid, not_found, Actor};
use crate::db::{crud, Db, Row, RowExt, Tx, Value};
use anyhow::Result;

pub const TABLE: &str = "elager_kistenart_angebot";

/// Columns a client may set (besides the template, fixed on create).
const KEYS: &[&str] = &["lieferant_id", "bestellnr", "url", "preis", "vpe", "info"];

pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE) && schema.has_table(super::fachraster::KINDS)
}

fn require(schema: &crate::db::Schema) -> Result<()> {
    if !available(schema) {
        return Err(super::conflict(format!("Angebote zu Kistenvorlagen brauchen die ElagER-Erweiterung v12 (Tabelle {TABLE})")));
    }
    Ok(())
}

const SELECT: &str = "SELECT o.ID, o.Kistenart_ID, o.Lieferant_ID, o.Bestellnr, o.Url, o.Preis, o.VPE, o.Info, o.AendDatum, \
     l.Bezeichnung AS lieferant FROM elager_kistenart_angebot o LEFT JOIN adr l ON l.ID = o.Lieferant_ID";

/// The offers of template `kind_id`, cheapest first (no price last); an
/// unknown template is not found.
pub async fn list(db: &Db, kind_id: i64) -> Result<Vec<Row>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    if crud::get(db, super::fachraster::KINDS, kind_id).await?.is_none() {
        return Err(not_found(format!("Kistenvorlage #{kind_id} nicht gefunden")));
    }
    db.query(
        &format!("{SELECT} WHERE o.Kistenart_ID = ? ORDER BY CASE WHEN o.Preis IS NULL THEN 1 ELSE 0 END, o.Preis, o.ID"),
        &[Value::Int(kind_id)],
    )
    .await
}

/// All offers, for the template list (attached per template by the caller).
pub async fn list_all(db: &Db) -> Result<Vec<Row>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    db.query(&format!("{SELECT} ORDER BY o.Kistenart_ID, CASE WHEN o.Preis IS NULL THEN 1 ELSE 0 END, o.Preis, o.ID"), &[]).await
}

pub async fn get(db: &Db, id: i64) -> Result<Row> {
    require(&*db.schema().await)?;
    db.query(&format!("{SELECT} WHERE o.ID = ?"), &[Value::Int(id)])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| not_found(format!("Angebot #{id} nicht gefunden")))
}

/// Keeps the known keys and checks them: the supplier (when changed) an
/// existing address flagged as supplier, texts trimmed (empty = none), the
/// link an http(s) URL, price not negative, pack size above zero.
async fn check(tx: &mut Tx, stored: Option<&Row>, data: &mut crud::Data) -> Result<()> {
    data.retain(|k, _| KEYS.contains(&k.as_str()));
    for k in ["bestellnr", "url", "info"] {
        if let Some(v) = data.get(k) {
            let s = v.to_text().map(|s| s.trim().to_string()).unwrap_or_default();
            if k == "url" && !s.is_empty() && !(s.to_lowercase().starts_with("http://") || s.to_lowercase().starts_with("https://")) {
                return Err(invalid("Link: eine Adresse mit http:// oder https:// angeben"));
            }
            let v = if s.is_empty() { tx.schema.coerce(TABLE, k, Value::Null) } else { Value::Text(s) };
            if let Some(col) = super::misc::too_long(&tx.schema, TABLE, k, &v) {
                return Err(invalid(format!("Feld {}: höchstens {} Zeichen", col.0, col.1)));
            }
            data.insert(k.into(), v);
        }
    }
    for (k, label, zero_ok) in [("preis", "Preis", true), ("vpe", "VPE", false)] {
        match data.get(k) {
            None | Some(Value::Null | Value::NullOf(_)) => {}
            Some(Value::Text(s)) if s.trim().is_empty() => {
                data.insert(k.into(), tx.schema.coerce(TABLE, k, Value::Null));
            }
            Some(v) => {
                let n = v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| invalid(format!("{label}: eine Zahl angeben")))?;
                if n < 0.0 || (!zero_ok && n == 0.0) {
                    return Err(invalid(if zero_ok { format!("{label} darf nicht negativ sein") } else { format!("{label} muss größer als 0 sein") }));
                }
                data.insert(k.into(), Value::Float(n));
            }
        }
    }
    match data.get("lieferant_id") {
        None => {}
        Some(Value::Null | Value::NullOf(_)) => {
            data.insert("lieferant_id".into(), tx.schema.coerce(TABLE, "lieferant_id", Value::Null));
        }
        Some(v) => {
            let a = super::parts::whole(v).ok_or_else(|| invalid("Lieferant: eine Adressnummer angeben"))?;
            if stored.and_then(|r| r.int("lieferant_id")) == Some(a) {
                // unchanged: kept even if the address is gone or lost its flag meanwhile
                data.shift_remove("lieferant_id");
            } else if a <= 0 {
                data.insert("lieferant_id".into(), tx.schema.coerce(TABLE, "lieferant_id", Value::Null));
            } else {
                let Some(adr) = crud::lock_ref(tx, "adr", a).await? else {
                    return Err(not_found(format!("Lieferant: Adresse #{a} nicht gefunden")));
                };
                if adr.int("lieferant").unwrap_or(0) == 0 {
                    let name = adr.text("bezeichnung").unwrap_or_default();
                    return Err(invalid(format!("Lieferant: Adresse #{a} ({name}) ist nicht als Lieferant gekennzeichnet")));
                }
                data.insert("lieferant_id".into(), Value::Int(a));
            }
        }
    }
    Ok(())
}

/// Adds an offer to template `kind_id`.
pub async fn create(db: &Db, actor: &Actor, kind_id: i64, mut data: crud::Data) -> Result<i64> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    // the template stays while its offer is added
    if crud::lock_ref(&mut tx, super::fachraster::KINDS, kind_id).await?.is_none() {
        return Err(not_found(format!("Kistenvorlage #{kind_id} nicht gefunden")));
    }
    check(&mut tx, None, &mut data).await?;
    if data.values().all(|v| matches!(v, Value::Null | Value::NullOf(_))) {
        return Err(invalid("Leeres Angebot: Lieferant, Bestellnr., Link oder Preis angeben"));
    }
    data.insert("kistenart_id".into(), Value::Int(kind_id));
    let id = crud::insert(&mut tx, TABLE, &data).await?;
    tx.commit().await?;
    Ok(id)
}

/// Changes offer `id`: only the given fields, null or "" clears.
pub async fn update(db: &Db, actor: &Actor, id: i64, mut data: crud::Data) -> Result<()> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    let Some(stored) = crud::lock_row(&mut tx, TABLE, id).await? else {
        return Err(not_found(format!("Angebot #{id} nicht gefunden")));
    };
    check(&mut tx, Some(&stored), &mut data).await?;
    if data.is_empty() {
        return Ok(());
    }
    crud::update(&mut tx, TABLE, id, &data).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn delete(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    if crud::delete(&mut tx, TABLE, id).await? == 0 {
        return Err(not_found(format!("Angebot #{id} nicht gefunden")));
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::crud::data_from_json;
    use serde_json::json;

    async fn adr(db: &Db, a: &Actor, v: serde_json::Value) -> i64 {
        super::super::misc::generic_save(db, a, "adr", None, data_from_json(&v).unwrap()).await.unwrap()
    }

    /// Offers of a template: added, listed with the supplier's name, changed,
    /// checked, removed; the supplier cannot be deleted while an offer names it,
    /// and the offers go with their template.
    #[tokio::test]
    async fn offers_add_list_change_delete() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("test");
        let reichelt = adr(&db, &a, json!({"bezeichnung": "Reichelt", "lieferant": 1})).await;
        let conrad = adr(&db, &a, json!({"bezeichnung": "Conrad", "lieferant": 1})).await;
        let maker = adr(&db, &a, json!({"bezeichnung": "Lockweiler", "hersteller": 1})).await;
        let tpl = super::super::misc::generic_save(&db, &a, super::super::fachraster::KINDS, None, data_from_json(&json!({"bezeichnung": "Sortimentsbox"})).unwrap())
            .await
            .unwrap();

        let o1 = create(&db, &a, tpl, data_from_json(&json!({"lieferant_id": reichelt, "bestellnr": " SK 4x3 ", "url": "https://example.org/r", "preis": 4.5})).unwrap()).await.unwrap();
        let o2 = create(&db, &a, tpl, data_from_json(&json!({"lieferant_id": conrad, "preis": 3.9, "vpe": 2})).unwrap()).await.unwrap();
        let l = list(&db, tpl).await.unwrap();
        assert_eq!(l.iter().map(|r| r.int("id").unwrap()).collect::<Vec<_>>(), vec![o2, o1], "cheapest first");
        assert_eq!((l[1].text("lieferant").as_deref(), l[1].text("bestellnr").as_deref()), (Some("Reichelt"), Some("SK 4x3")));

        update(&db, &a, o1, data_from_json(&json!({"bestellnr": "", "preis": 2.5})).unwrap()).await.unwrap();
        let r = get(&db, o1).await.unwrap();
        assert_eq!((r.text("bestellnr"), r.float("preis"), r.text("url").as_deref()), (None, Some(2.5), Some("https://example.org/r")));

        // checked: unknown template, unknown or non-supplier address, bad link, negative price, zero pack
        let e = create(&db, &a, 9999, crud::Data::new()).await.unwrap_err().to_string();
        assert!(e.contains("Kistenvorlage #9999"), "{e}");
        let e = list(&db, 9999).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::NotFound(_))), "{e}");
        // an offer without anything in it is refused
        let e = create(&db, &a, tpl, data_from_json(&json!({"bestellnr": " ", "url": "", "preis": null})).unwrap()).await.unwrap_err().to_string();
        assert!(e.contains("Leeres Angebot"), "{e}");
        for (v, msg) in [
            (json!({"lieferant_id": 9999}), "Adresse #9999"),
            (json!({"lieferant_id": maker}), "nicht als Lieferant gekennzeichnet"),
            (json!({"url": "javascript:alert(1)"}), "http"),
            (json!({"preis": -1}), "negativ"),
            (json!({"vpe": 0}), "größer als 0"),
        ] {
            let e = update(&db, &a, o2, data_from_json(&v).unwrap()).await.unwrap_err().to_string();
            assert!(e.contains(msg), "{v}: {e}");
        }

        // the supplier stays while an offer names it
        let e = super::super::misc::generic_delete(&db, &a, "adr", conrad).await.unwrap_err().to_string();
        assert!(e.contains("Kistenvorlagen-Angebot"), "{e}");
        // in the template list
        let kinds = super::super::misc::box_kinds(&db).await.unwrap();
        let Some(Value::Json(off)) = kinds[0].get("angebote") else { panic!("no angebote: {:?}", kinds[0]) };
        assert_eq!(off.as_array().unwrap().len(), 2);
        // a box of this template names the cheapest offer as where to get it
        let k = super::super::misc::generic_save(&db, &a, "kiste", None, data_from_json(&json!({"bezeichnung": "Kiste A"})).unwrap()).await.unwrap();
        super::super::fachraster::save(&db, &a, k, &super::super::fachraster::LayoutInput { kistenart_id: Some(Some(tpl)), ..Default::default() }).await.unwrap();
        let bx = super::super::misc::boxes(&db).await.unwrap();
        let r = bx.iter().find(|r| r.int("id") == Some(k)).unwrap();
        assert_eq!((r.text("bezug_lieferant").as_deref(), r.float("bezug_preis")), (Some("Conrad"), Some(3.9)), "1.95 per piece beats 2.50");
        // an offer without a supplier does not win, even when cheaper; per piece counts
        let cheap = create(&db, &a, tpl, data_from_json(&json!({"bestellnr": "ohne Lieferant", "preis": 0.5})).unwrap()).await.unwrap();
        update(&db, &a, o2, data_from_json(&json!({"preis": 6.0})).unwrap()).await.unwrap();
        let bx = super::super::misc::boxes(&db).await.unwrap();
        let r = bx.iter().find(|r| r.int("id") == Some(k)).unwrap();
        assert_eq!((r.text("bezug_lieferant").as_deref(), r.float("bezug_preis")), (Some("Reichelt"), Some(2.5)), "2.50 beats 3.00 per piece");
        delete(&db, &a, cheap).await.unwrap();

        delete(&db, &a, o2).await.unwrap();
        assert!(delete(&db, &a, o2).await.unwrap_err().to_string().contains("nicht gefunden"));
        super::super::misc::generic_delete(&db, &a, "adr", conrad).await.unwrap();
        // deleting the template takes its offers along (once no box uses it)
        super::super::misc::generic_delete(&db, &a, "kiste", k).await.unwrap();
        super::super::misc::generic_delete(&db, &a, super::super::fachraster::KINDS, tpl).await.unwrap();
        assert!(list_all(&db).await.unwrap().is_empty());
    }

    /// The upgrade to v12 takes the single procurement fields over once: with a
    /// supplier they become its offer, without one the link is the maker's
    /// product page.
    #[tokio::test]
    async fn migration_of_single_fields() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("test");
        let reichelt = adr(&db, &a, json!({"bezeichnung": "Reichelt", "lieferant": 1})).await;
        // as a v11 database holds them (written past the checks)
        db.execute_raw(&format!(
            "INSERT INTO elager_kistenart (ID, Bezeichnung, Lieferant_ID, Bestellnr, Url, Preis) VALUES \
             (1, 'Mit Lieferant', {reichelt}, 'SK 4x3', 'https://shop.example.org/sk', 4.5), \
             (2, 'Nur Herstellerlink', NULL, NULL, 'https://www.lockweiler-werke.com/to2', NULL), \
             (3, 'Leer', 0, '', '', NULL)"
        ))
        .await
        .unwrap();
        db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}'", crate::db::ddl::BOX_OFFERS_MIGRATED)).await.unwrap();
        db.execute_raw("UPDATE elager_meta SET val = 11 WHERE name = 'ddl_version'").await.unwrap();
        db.reload_schema().await.unwrap();
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(11));

        let o = list(&db, 1).await.unwrap();
        assert_eq!(o.len(), 1);
        assert_eq!(
            (o[0].int("lieferant_id"), o[0].text("bestellnr").as_deref(), o[0].text("url").as_deref(), o[0].float("preis")),
            (Some(reichelt), Some("SK 4x3"), Some("https://shop.example.org/sk"), Some(4.5))
        );
        assert!(o[0].get("aenddatum").is_some_and(|v| !matches!(v, Value::Null | Value::NullOf(_))), "migrated offer has a change date: {:?}", o[0]);
        assert!(list(&db, 2).await.unwrap().is_empty(), "no supplier: no offer");
        assert!(list(&db, 3).await.unwrap().is_empty());
        let k = |id| crud::get(&db, super::super::fachraster::KINDS, id);
        assert_eq!(k(2).await.unwrap().unwrap().text("hersteller_url").as_deref(), Some("https://www.lockweiler-werke.com/to2"));
        assert_eq!(k(1).await.unwrap().unwrap().text("hersteller_url"), None);

        // only once: a removed offer does not come back with the next upgrade
        delete(&db, &a, o[0].int("id").unwrap()).await.unwrap();
        db.execute_raw("UPDATE elager_meta SET val = 11 WHERE name = 'ddl_version'").await.unwrap();
        db.reload_schema().await.unwrap();
        crate::db::ddl::upgrade(&db).await.unwrap();
        assert!(list(&db, 1).await.unwrap().is_empty());
    }
}
