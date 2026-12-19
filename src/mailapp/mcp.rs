// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! MCP tools of the mail app: `mail_folders`, `mail_list`, `mail_read` (text
//! only; attachments listed, never their content) and `mail_send`
//! (`confirm: true`, marked destructive).
//!
//! Who may: never on an open network server; a client that names its user
//! (`--user`) while ElagER has users needs that user's right `mail`; the
//! token and this computer otherwise, as for every other tool.

use super::api::{send_mail, ComposeReq, MsgRef};
use super::{account_by, parse, service, with_store};
use crate::api::Shared;
use crate::domain::{self, conflict, invalid, Actor};
use anyhow::Result;
use serde_json::{json, Value as J};

/// The names of the tools (for `mcp::call_readonly`, which refuses them).
pub const TOOLS: &[&str] = &["mail_folders", "mail_list", "mail_read", "mail_send"];

/// Longest text returned by `mail_read` (characters).
const MAX_TEXT: usize = 100_000;

/// Whether this MCP session may use the mail app.
pub async fn check(st: &Shared, user: Option<&str>) -> Result<()> {
    if crate::api::open_network(st).await {
        return Err(conflict(super::OPEN_NETWORK));
    }
    if let Some(u) = user.map(str::trim).filter(|u| !u.is_empty()) {
        if st.auth.login_enabled(&st.db).await {
            match crate::auth::user_rights(&st.db, u).await? {
                Some(r) if r.contains(&crate::auth::Right::Mail) => {}
                Some(_) => return Err(domain::DomainError::Forbidden(format!("Keine Berechtigung: Benutzer „{u}“ fehlt das Recht „Mail“")).into()),
                None => return Err(domain::DomainError::Forbidden(format!("Keine Berechtigung: Benutzer „{u}“ ist unbekannt oder nicht aktiv")).into()),
            }
        }
    }
    Ok(())
}

fn s(a: &J, k: &str) -> Option<String> {
    a.get(k).and_then(J::as_str).map(str::to_string).filter(|s| !s.trim().is_empty())
}

fn u(a: &J, k: &str) -> Result<Option<u32>> {
    match a.get(k) {
        None | Some(J::Null) => Ok(None),
        Some(v) => v.as_u64().and_then(|n| u32::try_from(n).ok()).map(Some).ok_or_else(|| invalid(format!("Parameter {k}: positive ganze Zahl erwartet"))),
    }
}

/// Runs a mail tool (the caller checked the name and read-only mode).
pub async fn call(st: &Shared, user: Option<&str>, actor: &Actor, name: &str, a: &J) -> Result<J> {
    check(st, user).await?;
    if name == "mail_send" && a.get("confirm").and_then(J::as_bool) != Some(true) {
        return Err(invalid("E-Mail senden nur mit confirm=true – erst dem Nutzer Empfänger, Betreff und Text zeigen und seine ausdrückliche Zustimmung einholen"));
    }
    if name == "mail_folders" && a.get("account").is_none_or(J::is_null) {
        // without account: the accounts
        let me = super::viewer(st, &crate::api::Access::Token).await;
        let list = domain::mail_accounts::list(&st.db).await?;
        return Ok(json!({"konten": list.iter().filter(|x| x.aktiv && super::may_use(me, x)).map(|x| json!({"id": x.id, "kurzname": x.kurzname, "absender": x.absender_email, "imap": x.imap_server.is_some(), "standard": x.standard})).collect::<Vec<_>>()}));
    }
    // the AI sees the company accounts and only the personal mailbox of `[Mail] KiBenutzer`
    let acc = account_by(st, &crate::api::Access::Token, a.get("account").unwrap_or(&J::Null)).await?;
    match name {
        "mail_folders" => {
            let tree = super::fresh_tree(st, &acc).await?;
            Ok(json!({"konto": acc.kurzname, "ordner": tree}))
        }
        "mail_list" => {
            let folder = s(a, "folder").unwrap_or_else(|| "INBOX".into());
            let before = u(a, "before_uid")?;
            let limit = a.get("limit").and_then(J::as_u64).unwrap_or(30).clamp(1, 100) as usize;
            let query = s(a, "query");
            let field = s(a, "field").unwrap_or_else(|| "alle".into());
            let f2 = folder.clone();
            let page = with_store(st, &acc, move |s| {
                Box::pin(async move { service::list_page(s, &f2, before, limit, query.as_deref().map(|q| (field.as_str(), q))).await })
            })
            .await?;
            Ok(json!({"konto": acc.kurzname, "ordner": folder, "seite": page}))
        }
        "mail_read" => {
            let folder = s(a, "folder").unwrap_or_else(|| "INBOX".into());
            let uid = u(a, "uid")?.ok_or_else(|| invalid("Parameter uid fehlt"))?;
            let mark = a.get("mark_read").and_then(J::as_bool).unwrap_or(false);
            let f2 = folder.clone();
            let (_, raw) = with_store(st, &acc, move |s| Box::pin(async move { service::read(s, &f2, uid, mark).await })).await?;
            let v = parse::view(&raw, false).ok_or_else(|| invalid("Nachricht nicht lesbar"))?;
            let mut text = v.text.clone().unwrap_or_default();
            let cut = text.chars().count() > MAX_TEXT;
            if cut {
                text = text.chars().take(MAX_TEXT).collect();
            }
            Ok(json!({
                "konto": acc.kurzname, "ordner": folder, "uid": uid,
                "betreff": v.betreff, "von": v.von, "an": v.an, "cc": v.cc, "datum": v.datum, "message_id": v.message_id,
                "text": text, "gekuerzt": cut,
                // listed only: their content never goes to the AI
                "anhaenge": v.anhaenge.iter().map(|x| json!({"index": x.index, "name": x.name, "mime": x.mime, "groesse": x.groesse})).collect::<Vec<_>>(),
                "absender_adressen": super::api::addresses_of(&st.db, v.von.first().map(|p| p.email.as_str()).unwrap_or("")).await?,
            }))
        }
        "mail_send" => {
            let reply = match u(a, "reply_to_uid")? {
                Some(uid) => Some(MsgRef { konto_id: acc.id.unwrap_or(0), ordner: s(a, "folder").unwrap_or_else(|| "INBOX".into()), uid, uidvalidity: None }),
                None => None,
            };
            let art = reply.as_ref().map(|_| if a.get("reply_all").and_then(J::as_bool) == Some(true) { "allen" } else { "antwort" }.to_string());
            let b = ComposeReq {
                konto_id: acc.id.unwrap_or(0),
                an: s(a, "to").unwrap_or_default(),
                cc: s(a, "cc").unwrap_or_default(),
                bcc: s(a, "bcc").unwrap_or_default(),
                betreff: s(a, "subject").ok_or_else(|| invalid("Parameter subject fehlt"))?,
                text: a.get("text").and_then(J::as_str).unwrap_or_default().to_string(),
                bezug: reply,
                art,
                ..Default::default()
            };
            // MCP sends no drafts: no document send to enter
            send_mail(st, actor, &crate::api::Access::Token, &b).await
        }
        o => Err(invalid(format!("Unbekanntes Werkzeug {o}"))),
    }
}
