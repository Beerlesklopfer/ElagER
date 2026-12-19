// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The mail app (navigation "Mail", modelled on GNOME Evolution): read the
//! IMAP folders of all mail accounts, write, answer and forward through the
//! account's SMTP settings, move, flag and delete, and assign mails to
//! projects, invoices and purchase orders.
//!
//! * [`store`]: the mailbox operations as a trait; [`imapstore`]: over IMAP
//!   with a small connection pool; [`service`]: the logic (folder tree,
//!   paging by UID, trash rules, drafts); [`parse`]: MIME and HTML
//!   sanitising; [`compose`]: replies and outgoing messages; [`api`]: REST
//!   under `/api/mail/…`; [`mcp`]: the MCP tools `mail_*`; folder
//!   names: `crate::imaputf7`.
//! * Right `mail` (`auth::Right::Mail`): only users with it see the app and
//!   may use all accounts; this computer and the token as for every right; an
//!   open network server (no token, no users) refuses the app.
//! * Passwords stay in the server's elager.ini (`[Mail.<Kurzname>]`, bound to
//!   the server named there, see `crate::mail::account_imap`); nothing of
//!   them reaches an answer, a log or an error text.

pub mod api;
pub mod compose;
pub mod imapstore;
pub mod mcp;
pub mod parse;
pub mod service;
pub mod store;

use crate::api::{Access, AppState};
use crate::domain::mail_accounts::{self, MailAccount};
use crate::domain::{conflict, not_found, DomainError};
use anyhow::{anyhow, Result};
use futures_util::future::BoxFuture;
use imapstore::ImapStore;
use service::FolderView;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Seconds for one IMAP request (after the login).
const OP_SECS: u64 = 60;

/// How long the folder tree of an account is reused for moving and deleting.
const TREE_KEEP: Duration = Duration::from_secs(300);

/// Refusal on an open network server.
pub const OPEN_NETWORK: &str = "Im Netzwerk ohne --token gesperrt: die Mail-App nur lokal, mit Token oder angemeldet";

/// The right `mail`: a session needs it; this computer and the token may; an
/// open network server never.
pub fn allowed(access: &Access) -> Result<()> {
    match access {
        Access::Session(u) if u.may(crate::auth::Right::Mail) => Ok(()),
        Access::Session(u) => Err(DomainError::Forbidden(format!("Keine Berechtigung: dafür fehlt das Recht „Mail“ (Rolle {})", u.rolle.as_deref().unwrap_or("keine"))).into()),
        Access::Open => Err(conflict(OPEN_NETWORK)),
        Access::Local | Access::Token => Ok(()),
    }
}

/// Refusal of someone else's personal mailbox.
pub const NOT_YOURS: &str = "Dieses Postfach ist das persönliche Postfach eines anderen Benutzers";

/// The user whose personal mailbox `access` may use (v45): a session its
/// user; any other access (token, MCP, this computer) only the user of
/// `[Mail] KiBenutzer` (`crate::api::bound_user`). None: nobody's.
pub async fn viewer(st: &AppState, access: &Access) -> Option<i64> {
    match access {
        Access::Session(u) => Some(u.id),
        _ => match crate::api::bound_user(st).await {
            Some(n) => crate::api::user_id_of(st, &n).await,
            None => None,
        },
    }
}

/// A personal mailbox (v45) serves only its owner (`viewer`); the
/// accounts of the company anyone with the right „Mail“.
pub fn may_use(viewer: Option<i64>, a: &MailAccount) -> bool {
    a.benutzer_id.is_none() || a.benutzer_id == viewer
}

/// An active mail account `access` may use ([`may_use`]).
pub async fn account_of(st: &AppState, access: &Access, id: i64) -> Result<MailAccount> {
    let a = account(st, id).await?;
    if !may_use(viewer(st, access).await, &a) {
        return Err(DomainError::Forbidden(NOT_YOURS.into()).into());
    }
    Ok(a)
}

/// An active mail account.
pub async fn account(st: &AppState, id: i64) -> Result<MailAccount> {
    let a = mail_accounts::get(&st.db, id).await?;
    if !a.aktiv {
        return Err(conflict(format!("Mailkonto „{}“ ist nicht aktiv", a.kurzname)));
    }
    Ok(a)
}

/// An active account by id or short name (MCP).
pub async fn account_by(st: &AppState, access: &Access, key: &serde_json::Value) -> Result<MailAccount> {
    let me = viewer(st, access).await;
    let list: Vec<MailAccount> = mail_accounts::list(&st.db).await?.into_iter().filter(|a| may_use(me, a)).collect();
    let found = match key {
        serde_json::Value::Number(n) => list.into_iter().find(|a| a.id == n.as_i64()),
        serde_json::Value::String(s) => {
            let s = s.trim();
            list.into_iter().find(|a| a.kurzname.eq_ignore_ascii_case(s) || s.parse::<i64>().ok().is_some_and(|n| a.id == Some(n)))
        }
        // without a key: the own mailbox, else the default (company) account
        serde_json::Value::Null => list.into_iter().filter(|a| a.aktiv && a.imap_server.is_some()).min_by_key(|a| (a.benutzer_id.is_none(), !a.standard, a.id)),
        _ => None,
    };
    let a = found.ok_or_else(|| not_found("Mailkonto nicht gefunden (Kurzname oder ID, siehe mail_folders ohne account)"))?;
    if !a.aktiv {
        return Err(conflict(format!("Mailkonto „{}“ ist nicht aktiv", a.kurzname)));
    }
    Ok(a)
}

/// The elager.ini, read off the async runtime.
pub async fn load_ini(st: &AppState) -> Result<crate::settings::ElagerIni> {
    let path = st.elager_ini.clone();
    tokio::task::spawn_blocking(move || crate::settings::ElagerIni::load(path)).await?
}

/// The IMAP settings of `a` (password from the ini, bound to its server).
pub async fn imap_settings(st: &AppState, a: &MailAccount) -> Result<crate::imap::Settings> {
    if a.imap_server.is_none() {
        return Err(conflict(format!("Mailkonto „{}“ hat keinen IMAP-Server", a.kurzname)));
    }
    let ini = load_ini(st).await?;
    crate::mail::account_imap(a, &ini).map_err(|e| conflict(format!("{e:#}")))
}

/// Runs `f` on a pooled connection of account `a` with a time limit. The
/// connection goes back to the pool after success or a refusal of ElagER
/// itself; after an IMAP or network error it is closed.
pub async fn with_store<T: Send>(st: &AppState, a: &MailAccount, f: impl for<'s> FnOnce(&'s mut ImapStore) -> BoxFuture<'s, Result<T>>) -> Result<T> {
    let settings = imap_settings(st, a).await?;
    let id = a.id.ok_or_else(|| anyhow!("Mailkonto ohne ID"))?;
    let mut lease = imapstore::checkout(id, &settings).await?;
    match tokio::time::timeout(Duration::from_secs(OP_SECS), f(&mut lease)).await {
        Ok(Ok(v)) => {
            lease.release();
            Ok(v)
        }
        Ok(Err(e)) => {
            if e.downcast_ref::<DomainError>().is_some() {
                lease.release();
            }
            Err(e)
        }
        Err(_) => Err(anyhow!("IMAP-Server {} antwortet nicht (Zeitüberschreitung nach {OP_SECS} s)", settings.host)),
    }
}

fn trees() -> &'static Mutex<HashMap<i64, (Instant, Vec<FolderView>)>> {
    static T: OnceLock<Mutex<HashMap<i64, (Instant, Vec<FolderView>)>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// Remembers the tree of an account.
pub fn remember_tree(id: i64, tree: &[FolderView]) {
    trees().lock().unwrap_or_else(|e| e.into_inner()).insert(id, (Instant::now(), tree.to_vec()));
}

/// Forgets the remembered tree of an account (after a folder was created).
pub fn forget_tree(id: i64) {
    trees().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
}

/// Forgets the tree of `a` when it lacked the special folder `s` (which the
/// operation just created or found anew).
pub fn forget_tree_without(a: &MailAccount, tree: &[FolderView], s: store::Special) {
    if let (Some(id), None) = (a.id, service::find_special(tree, s)) {
        forget_tree(id);
    }
}

/// The remembered tree of an account if it is recent.
pub fn cached_tree(id: i64) -> Option<Vec<FolderView>> {
    trees().lock().unwrap_or_else(|e| e.into_inner()).get(&id).filter(|(t, _)| t.elapsed() < TREE_KEEP).map(|(_, v)| v.clone())
}

/// The folder tree of `a`, fresh from the server (and remembered).
pub async fn fresh_tree(st: &AppState, a: &MailAccount) -> Result<Vec<FolderView>> {
    let sent = a.ordner_gesendet.clone();
    let tree = with_store(st, a, move |s| {
        Box::pin(async move {
            use store::MailStore;
            let list = s.folders().await?;
            Ok(service::folder_tree(&list, sent.as_deref()))
        })
    })
    .await?;
    if let Some(id) = a.id {
        remember_tree(id, &tree);
    }
    Ok(tree)
}

/// The tree of `a`: remembered, else fresh.
pub async fn tree(st: &AppState, a: &MailAccount) -> Result<Vec<FolderView>> {
    match a.id.and_then(cached_tree) {
        Some(t) => Ok(t),
        None => fresh_tree(st, a).await,
    }
}
