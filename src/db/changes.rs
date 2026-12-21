// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Change events for the open GUIs: every write transaction of this process
//! notes which watched tables it wrote (stock, boxes, parts and variants,
//! orders, projects, incoming documents) and, only once it is committed,
//! reports them as one batch on the database's broadcast channel
//! ([`crate::db::Db::subscribe_changes`]). The UI hub sends each batch to all
//! connected tabs (`{"type":"changed","changes":[…]}`), which reload what is
//! affected. A change is kind, table and row id – never data – so it holds no
//! secrets. A rolled-back transaction reports nothing.
//!
//! `crud` notes the row it wrote; a statement written by hand
//! (`UPDATE bauteilkiste SET Menge = …`) only its table (id `None` = "some row
//! of this table"). More than [`MAX_IDS`] rows of one table in one
//! transaction also become `None`. Writes of other programs (EleLa, a second
//! ElagER) are not seen: one ElagER per database.

use serde::Serialize;
use std::sync::Arc;
use tokio::sync::broadcast;

/// One changed row (or table, `id` None).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Change {
    /// What the GUI reloads: stock, box, part, variant, order, project, incoming.
    pub kind: &'static str,
    /// Table written (lower case).
    pub table: String,
    /// Row written; None: some row(s) of the table.
    pub id: Option<i64>,
}

/// The changes of one committed transaction.
pub type Batch = Arc<Vec<Change>>;
pub type Sender = broadcast::Sender<Batch>;
pub type Receiver = broadcast::Receiver<Batch>;

/// Batches kept for a slow receiver before it misses some (it then reloads everything).
const QUEUE: usize = 256;
/// Rows of one table named one by one in a batch; more become "some rows".
pub const MAX_IDS: usize = 50;

pub fn channel() -> Sender {
    broadcast::channel(QUEUE).0
}

/// The kind of change a write to `table` is, None: not watched.
pub fn kind_of(table: &str) -> Option<&'static str> {
    let t = clean(table);
    Some(match t.as_str() {
        "bauteilkiste" | "bauteilbewegung" => "stock",
        "kiste" | "elager_fachraster" | "elager_reservekiste" | "elager_kistenart" => "box",
        "bauteil" => "part",
        "bauteilvariante" => "variant",
        "bestellen" => "order",
        t if t.starts_with("projekt") || t.starts_with("elager_projekt") => "project",
        t if t.starts_with("elager_eingangsbeleg") => "incoming",
        _ => return None,
    })
}

/// Table name without quotes and schema, lower case.
fn clean(table: &str) -> String {
    let t = table.trim().trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'));
    let t = t.rsplit('.').next().unwrap_or(t);
    t.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']')).to_ascii_lowercase()
}

/// The watched table an `INSERT`, `UPDATE` or `DELETE` statement writes, else None.
pub fn written_table(sql: &str) -> Option<String> {
    let mut w = sql.split_whitespace();
    let first = w.next()?;
    let name = if first.eq_ignore_ascii_case("INSERT") || first.eq_ignore_ascii_case("REPLACE") {
        // INSERT [OR IGNORE|OR REPLACE|IGNORE] INTO t
        let mut n = w.next()?;
        while !n.eq_ignore_ascii_case("INTO") {
            if !(n.eq_ignore_ascii_case("OR") || n.eq_ignore_ascii_case("IGNORE") || n.eq_ignore_ascii_case("REPLACE")) {
                return None;
            }
            n = w.next()?;
        }
        w.next()?
    } else if first.eq_ignore_ascii_case("UPDATE") {
        w.next()?
    } else if first.eq_ignore_ascii_case("DELETE") {
        let n = w.next()?;
        if !n.eq_ignore_ascii_case("FROM") {
            return None;
        }
        w.next()?
    } else {
        return None;
    };
    let name = name.split('(').next()?;
    kind_of(name).map(|_| clean(name))
}

/// Adds a change of `table` (row `id`) to `list` once; too many rows of a table become None.
pub fn note(list: &mut Vec<Change>, table: &str, id: Option<i64>) {
    let Some(kind) = kind_of(table) else { return };
    let table = clean(table);
    if list.iter().any(|c| c.table == table && (c.id.is_none() || c.id == id)) {
        return;
    }
    let rows = list.iter().filter(|c| c.table == table).count();
    if id.is_none() || rows >= MAX_IDS {
        list.retain(|c| c.table != table);
        list.push(Change { kind, table, id: None });
    } else {
        list.push(Change { kind, table, id });
    }
}

/// Reports the changes of a committed transaction (nobody listening: dropped).
pub fn send(tx: &Sender, mut list: Vec<Change>) {
    if list.is_empty() {
        return;
    }
    list.sort();
    let _ = tx.send(Arc::new(list));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{crud, Value};

    #[test]
    fn statements_name_their_watched_table() {
        assert_eq!(written_table("UPDATE bauteilkiste SET Menge = ? WHERE ID = ?").as_deref(), Some("bauteilkiste"));
        assert_eq!(written_table("  insert into BAUTEILBEWEGUNG(ID, Menge) VALUES (?, ?)").as_deref(), Some("bauteilbewegung"));
        assert_eq!(written_table("INSERT OR IGNORE INTO kiste (ID) VALUES (1)").as_deref(), Some("kiste"));
        assert_eq!(written_table("DELETE FROM \"public\".\"projektpos\" WHERE ID = 1").as_deref(), Some("projektpos"));
        assert_eq!(written_table("UPDATE `elager_eingangsbeleg` SET Status = 1").as_deref(), Some("elager_eingangsbeleg"));
        // not watched, or no write
        assert_eq!(written_table("UPDATE elager_session SET username = NULL"), None);
        assert_eq!(written_table("SELECT * FROM bauteilkiste"), None);
        assert_eq!(written_table("DELETE bauteilkiste"), None);
        assert_eq!(written_table("INSERT bauteilkiste"), None);
    }

    #[test]
    fn rows_are_noted_once_and_many_become_the_table() {
        let mut l = Vec::new();
        note(&mut l, "kiste", Some(3));
        note(&mut l, "KISTE", Some(3));
        note(&mut l, "elager_benutzer", Some(1));
        assert_eq!(l, vec![Change { kind: "box", table: "kiste".into(), id: Some(3) }]);
        note(&mut l, "kiste", None);
        note(&mut l, "kiste", Some(4));
        assert_eq!(l, vec![Change { kind: "box", table: "kiste".into(), id: None }]);
        let mut l = Vec::new();
        for i in 0..=MAX_IDS as i64 {
            note(&mut l, "bauteil", Some(i));
        }
        assert_eq!(l, vec![Change { kind: "part", table: "bauteil".into(), id: None }]);
    }

    #[tokio::test]
    async fn only_committed_changes_are_reported() {
        let d = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(d.path()).await;
        let mut rx = db.subscribe_changes();
        // rolled back: nothing
        {
            let mut tx = db.begin("anna").await.unwrap();
            crud::insert(&mut tx, "kiste", &crate::data! {"bezeichnung" => "Weg"}).await.unwrap();
        }
        // committed: the new box with its id, a hand-written statement as its table
        let mut tx = db.begin("anna").await.unwrap();
        let id = crud::insert(&mut tx, "kiste", &crate::data! {"bezeichnung" => "ESP Module"}).await.unwrap();
        tx.execute("UPDATE bauteil SET Info = ? WHERE ID = ?", &[Value::Text("x".into()), Value::Int(1)]).await.unwrap();
        crud::insert(&mut tx, "elager_etikett", &crate::data! {"bezeichnung" => "x"}).await.ok();
        tx.commit().await.unwrap();
        let b = rx.try_recv().unwrap();
        assert_eq!(*b, vec![Change { kind: "box", table: "kiste".into(), id: Some(id) }, Change { kind: "part", table: "bauteil".into(), id: None }]);
        assert!(rx.try_recv().is_err(), "one batch per commit, none for the rollback");
        // a read transaction reports nothing
        let mut r = db.begin_read().await.unwrap();
        r.query("SELECT 1", &[]).await.unwrap();
        r.commit().await.unwrap();
        assert!(rx.try_recv().is_err());
    }
}
