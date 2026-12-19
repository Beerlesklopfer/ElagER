// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! REST of the mail app under `/api/mail/…` (right `mail`, see
//! [`super::allowed`]; `api::route_right` maps the paths as well).

use super::compose::{self, Kind};
use super::store::{MailStore, Special};
use super::{account, account_of, allowed, load_ini, parse, service, with_store};
use crate::api::{Access, ApiError, Shared, User};
use crate::db::{RowExt, Value};
use crate::domain::{self, conflict, invalid, mail_links, Actor};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value as J};

type R<T> = Result<Json<T>, ApiError>;

/// Largest request of a mail with attachments (base64 of [`crate::mail::MAX_SIZE`]).
const MAX_BODY: usize = 30 * 1024 * 1024;

/// Most attachments of one mail.
const MAX_ATTACHMENTS: usize = 50;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/mail/accounts", get(accounts))
        .route("/mail/accounts/{id}/folders", get(folders))
        .route("/mail/accounts/{id}/messages", get(messages))
        .route("/mail/accounts/{id}/message", get(message))
        .route("/mail/accounts/{id}/attachment", get(attachment))
        .route("/mail/accounts/{id}/source", get(source))
        .route("/mail/accounts/{id}/template", get(template))
        .route("/mail/accounts/{id}/flags", post(flags))
        .route("/mail/accounts/{id}/move", post(move_messages))
        .route("/mail/accounts/{id}/delete", post(delete))
        .route("/mail/accounts/{id}/datasheet", post(datasheet))
        .route("/mail/send", post(send).layer(axum::extract::DefaultBodyLimit::max(MAX_BODY)))
        .route("/mail/drafts", post(save_draft).layer(axum::extract::DefaultBodyLimit::max(MAX_BODY)))
        .route("/mail/contacts", get(contacts))
        .route("/mail/links", get(links).post(link_add))
        .route("/mail/links/{id}", axum::routing::delete(link_delete))
}

/// The accounts of the app: all active ones the user may use (sending;
/// someone else's personal mailbox is left out), `imap` when they can be
/// read; `vorgabe`: the account a new mail starts with (the user's own
/// mailbox, else the default one); `fusszeile`: the footer of the
/// organisation for this user, filled into every new mail, reply and forward.
async fn accounts(State(st): State<Shared>, access: Access, User(actor): User) -> R<J> {
    allowed(&access)?;
    let list = domain::mail_accounts::list(&st.db).await?;
    let me = super::viewer(&st, &access).await;
    let own = me.and_then(|u| domain::mail_accounts::personal(&list, u)).and_then(|a| a.id);
    let usable: Vec<&domain::mail_accounts::MailAccount> = list.iter().filter(|a| a.aktiv && super::may_use(me, a)).collect();
    let actor = crate::api::acting(&st, &access, actor).await;
    let vorgabe = own.or_else(|| usable.iter().find(|a| a.standard).and_then(|a| a.id)).or_else(|| usable.first().and_then(|a| a.id));
    let konten: Vec<J> = usable
        .iter()
        .map(|a| {
            json!({
                "id": a.id, "kurzname": a.kurzname, "bezeichnung": a.bezeichnung,
                "absender": crate::mail::account_sender(a).map(|m| m.to_string()).unwrap_or_else(|_| a.absender_email.clone()),
                "absender_email": a.absender_email, "imap": a.imap_server.is_some(), "standard": a.standard,
                "persoenlich": a.benutzer_id.is_some(),
            })
        })
        .collect();
    let clerk = domain::clerk::of_user(&st.db, actor.person()).await?;
    Ok(Json(json!({
        "verfuegbar": domain::mail_accounts::available(&*st.db.schema().await),
        "konten": konten,
        "vorgabe": vorgabe,
        "fusszeile": domain::mail_footer::rendered(&st.db, clerk.as_ref()).await?,
    })))
}

/// `text` with the footer of the organisation for user `actor` (the clerk
/// block from their profile) – unchanged when it has it already or a
/// separator line of its own. A footer that cannot be read is left out
/// (logged): the mail goes out all the same.
pub async fn with_footer(st: &Shared, actor: &Actor, text: &str) -> String {
    let footer = async {
        let clerk = domain::clerk::of_user(&st.db, actor.person()).await?;
        domain::mail_footer::rendered(&st.db, clerk.as_ref()).await
    };
    match footer.await {
        Ok(f) => domain::mail_footer::ensure(text, f.as_deref()),
        Err(e) => {
            tracing::warn!("Mail-Fußzeile nicht lesbar: {e:#}");
            text.to_string()
        }
    }
}

async fn folders(State(st): State<Shared>, access: Access, Path(id): Path<i64>) -> R<J> {
    allowed(&access)?;
    let a = account_of(&st, &access, id).await?;
    let tree = super::fresh_tree(&st, &a).await?;
    Ok(Json(json!({"ordner": tree})))
}

#[derive(Deserialize)]
struct ListQ {
    ordner: String,
    #[serde(default)]
    vor_uid: Option<u32>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    suche: Option<String>,
    #[serde(default)]
    feld: Option<String>,
}

async fn messages(State(st): State<Shared>, access: Access, Path(id): Path<i64>, Query(q): Query<ListQ>) -> R<service::Page> {
    allowed(&access)?;
    let a = account_of(&st, &access, id).await?;
    let search = q.suche.clone().filter(|s| !s.trim().is_empty());
    let field = q.feld.clone().unwrap_or_else(|| "alle".into());
    let page = with_store(&st, &a, move |s| {
        Box::pin(async move {
            let sr = search.as_deref().map(|t| (field.as_str(), t));
            service::list_page(s, &q.ordner, q.vor_uid, q.limit.unwrap_or(100), sr).await
        })
    })
    .await?;
    Ok(Json(page))
}

#[derive(Deserialize, Clone)]
struct MsgQ {
    ordner: String,
    uid: u32,
    /// remote pictures
    #[serde(default)]
    bilder: Option<u8>,
    /// mark read (default yes)
    #[serde(default)]
    gelesen: Option<u8>,
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    art: Option<String>,
}

/// The raw message (read through the pool).
async fn raw(st: &Shared, a: &domain::mail_accounts::MailAccount, folder: &str, uid: u32, mark: bool) -> anyhow::Result<(u32, Vec<u8>)> {
    let folder = folder.to_string();
    with_store(st, a, move |s| Box::pin(async move { service::read(s, &folder, uid, mark).await })).await
}

/// Addresses of ElageR whose e-mail (adr.EMail/EMail2 or the e-mail list) is `email`.
pub async fn addresses_of(db: &crate::db::Db, email: &str) -> anyhow::Result<Vec<J>> {
    let e = email.trim().to_lowercase();
    if e.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids: Vec<i64> = db
        .query("SELECT ID FROM adr WHERE COALESCE(Geloescht, 0) = 0 AND (LOWER(EMail) = ? OR LOWER(EMail2) = ?)", &[Value::Text(e.clone()), Value::Text(e.clone())])
        .await?
        .iter()
        .filter_map(|r| r.int("id"))
        .collect();
    if domain::address_emails::available(&*db.schema().await) {
        for r in db.query(&format!("SELECT Adr_ID FROM {} WHERE LOWER(Email) = ?", domain::address_emails::TABLE), &[Value::Text(e.clone())]).await? {
            if let Some(i) = r.int("adr_id") {
                ids.push(i);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    let mut out = Vec::new();
    for id in ids.into_iter().take(10) {
        if let Some(r) = db.query_one("SELECT ID, Bezeichnung, Firma, Kunde, Lieferant, Hersteller FROM adr WHERE ID = ? AND COALESCE(Geloescht, 0) = 0", &[Value::Int(id)]).await? {
            let flag = |k: &str| r.int(k).unwrap_or(0) != 0;
            out.push(json!({
                "adr_id": id,
                "name": r.text("firma").filter(|s| !s.trim().is_empty()).or_else(|| r.text("bezeichnung")).unwrap_or_default(),
                "kunde": flag("kunde"), "lieferant": flag("lieferant"), "hersteller": flag("hersteller"),
            }));
        }
    }
    Ok(out)
}

async fn message(State(st): State<Shared>, access: Access, Path(id): Path<i64>, Query(q): Query<MsgQ>) -> R<J> {
    allowed(&access)?;
    let a = account_of(&st, &access, id).await?;
    let (uidvalidity, bytes) = raw(&st, &a, &q.ordner, q.uid, q.gelesen.unwrap_or(1) != 0).await?;
    let v = tokio::task::spawn_blocking(move || parse::view(&bytes, q.bilder.unwrap_or(0) != 0)).await.map_err(anyhow::Error::from)?.ok_or_else(|| invalid("Nachricht nicht lesbar"))?;
    let sender = v.von.first().map(|p| p.email.clone()).unwrap_or_default();
    let adressen = addresses_of(&st.db, &sender).await?;
    let links = match &v.message_id {
        Some(m) => mail_links::list_for_message(&st.db, a.id, m).await?,
        None => Vec::new(),
    };
    let mut out = serde_json::to_value(&v)?;
    if let Some(o) = out.as_object_mut() {
        o.insert("uid".into(), json!(q.uid));
        o.insert("uidvalidity".into(), json!(uidvalidity));
        o.insert("ordner".into(), json!(q.ordner));
        o.insert("konto_id".into(), json!(id));
        o.insert("absender_adressen".into(), json!(adressen));
        o.insert("zuordnungen".into(), serde_json::to_value(links)?);
    }
    Ok(Json(out))
}

/// The bytes of a file to download: safe name, never shown inline.
fn download(name: &str, mime: &str, bytes: Vec<u8>) -> Result<Response, ApiError> {
    // types a browser would run or render as a page are sent as plain bytes
    let lower = mime.to_ascii_lowercase();
    let ct = if lower.contains("html") || lower.contains("xml") || lower.contains("javascript") || lower.contains("svg") || !lower.contains('/') || lower.contains(['\r', '\n']) {
        "application/octet-stream".to_string()
    } else {
        lower
    };
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, ct.parse().map_err(anyhow::Error::from)?);
    h.insert(header::CONTENT_DISPOSITION, parse::content_disposition(name).parse().map_err(anyhow::Error::from)?);
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    h.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static("sandbox"));
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    Ok((h, bytes).into_response())
}

async fn attachment(State(st): State<Shared>, access: Access, Path(id): Path<i64>, Query(q): Query<MsgQ>) -> Result<Response, ApiError> {
    allowed(&access)?;
    let a = account_of(&st, &access, id).await?;
    let index = q.index.ok_or_else(|| invalid("index fehlt"))?;
    let (_, bytes) = raw(&st, &a, &q.ordner, q.uid, false).await?;
    let (name, mime, data) = tokio::task::spawn_blocking(move || parse::attachment(&bytes, index)).await.map_err(anyhow::Error::from)?.ok_or_else(|| domain::not_found(format!("Anhang {index} gibt es nicht")))?;
    download(&name, &mime, data)
}

async fn source(State(st): State<Shared>, access: Access, Path(id): Path<i64>, Query(q): Query<MsgQ>) -> Result<Response, ApiError> {
    allowed(&access)?;
    let a = account_of(&st, &access, id).await?;
    let (_, bytes) = raw(&st, &a, &q.ordner, q.uid, false).await?;
    download(&format!("nachricht-{}.eml", q.uid), "message/rfc822", bytes)
}

async fn template(State(st): State<Shared>, access: Access, Path(id): Path<i64>, Query(q): Query<MsgQ>) -> R<compose::Template> {
    allowed(&access)?;
    let a = account_of(&st, &access, id).await?;
    let kind = Kind::parse(q.art.as_deref().unwrap_or("antwort")).map_err(|e| invalid(e.to_string()))?;
    let (_, bytes) = raw(&st, &a, &q.ordner, q.uid, false).await?;
    let own = vec![a.absender_email.clone()];
    Ok(Json(compose::template(&bytes, kind, &own).ok_or_else(|| invalid("Nachricht nicht lesbar"))?))
}

#[derive(Deserialize)]
struct UidsReq {
    ordner: String,
    uids: Vec<u32>,
    #[serde(default)]
    flag: Option<String>,
    #[serde(default)]
    wert: Option<bool>,
    #[serde(default)]
    ziel: Option<String>,
    #[serde(default)]
    endgueltig: bool,
    #[serde(default)]
    bestaetigt: bool,
    /// UIDVALIDITY the UIDs were listed with (409 when the folder changed)
    #[serde(default)]
    uidvalidity: Option<u32>,
}

async fn flags(State(st): State<Shared>, access: Access, Path(id): Path<i64>, Json(b): Json<UidsReq>) -> R<J> {
    allowed(&access)?;
    let a = account_of(&st, &access, id).await?;
    let flag = b.flag.clone().ok_or_else(|| invalid("flag fehlt (gelesen, markiert …)"))?;
    let on = b.wert.unwrap_or(true);
    with_store(&st, &a, move |s| Box::pin(async move { service::set_flag(s, &b.ordner, &b.uids, &flag, on, b.uidvalidity).await })).await?;
    Ok(Json(json!({"ok": true})))
}

async fn move_messages(State(st): State<Shared>, access: Access, Path(id): Path<i64>, Json(b): Json<UidsReq>) -> R<J> {
    allowed(&access)?;
    let a = account_of(&st, &access, id).await?;
    let target = b.ziel.clone().ok_or_else(|| invalid("ziel fehlt"))?;
    let tree = super::tree(&st, &a).await?;
    let t2 = target.clone();
    with_store(&st, &a, move |s| Box::pin(async move { service::move_to(s, &tree, &b.ordner, &b.uids, &t2, b.uidvalidity).await })).await?;
    Ok(Json(json!({"ok": true, "ziel": target})))
}

async fn delete(State(st): State<Shared>, access: Access, User(actor): User, Path(id): Path<i64>, Json(b): Json<UidsReq>) -> R<service::Deleted> {
    allowed(&access)?;
    let a = account_of(&st, &access, id).await?;
    let tree = super::tree(&st, &a).await?;
    let (folder, n) = (b.ordner.clone(), b.uids.len());
    let t2 = tree.clone();
    let d = with_store(&st, &a, move |s| Box::pin(async move { service::delete(s, &t2, &b.ordner, &b.uids, b.endgueltig, b.bestaetigt, b.uidvalidity).await })).await;
    super::forget_tree_without(&a, &tree, Special::Trash);
    let d = d?;
    if d.endgueltig {
        tracing::info!("Mail-App: {n} Nachricht(en) in „{}“ von Konto „{}“ endgültig gelöscht von {}", crate::imaputf7::display(&folder), a.kurzname, actor.user);
    }
    Ok(Json(d))
}

#[derive(Deserialize)]
struct DatasheetReq {
    ordner: String,
    uid: u32,
    index: usize,
    #[serde(default)]
    part_id: Option<i64>,
    #[serde(default)]
    variant_id: Option<i64>,
    #[serde(default)]
    bezeichnung: Option<String>,
}

/// "Als Datenblatt übernehmen": the attachment as a datasheet file of a part
/// or variant (stored in the database); needs the right `teile` as well.
async fn datasheet(State(st): State<Shared>, access: Access, User(actor): User, Path(id): Path<i64>, Json(b): Json<DatasheetReq>) -> R<J> {
    allowed(&access)?;
    crate::api::server_tools_allowed(&st, &access, &[crate::auth::Right::Teile])?;
    let owner = domain::datasheets::Owner::from_ids(b.part_id, b.variant_id)?;
    let a = account_of(&st, &access, id).await?;
    let (_, bytes) = raw(&st, &a, &b.ordner, b.uid, false).await?;
    let index = b.index;
    let (name, _, data) = tokio::task::spawn_blocking(move || parse::attachment(&bytes, index)).await.map_err(anyhow::Error::from)?.ok_or_else(|| domain::not_found(format!("Anhang {index} gibt es nicht")))?;
    let bez = b.bezeichnung.clone().filter(|s| !s.trim().is_empty());
    let ds = domain::datasheets::add_file(&st.db, &actor, owner, &name, data, bez).await?;
    Ok(Json(json!({"ok": true, "datenblatt_id": ds, "name": name})))
}

/// A message to refer to (answered, forwarded, a draft being edited).
#[derive(Deserialize, Clone, Debug)]
pub struct MsgRef {
    pub konto_id: i64,
    pub ordner: String,
    pub uid: u32,
    /// UIDVALIDITY the UID was read with (checked where the message is changed)
    #[serde(default)]
    pub uidvalidity: Option<u32>,
}

/// The draft being edited (`entwurf`): only a message of the Drafts folder
/// of the sending account, else 400 – a send or save must never remove
/// another message.
pub fn draft_ref(entwurf: Option<&MsgRef>, konto_id: i64, tree: &[service::FolderView]) -> anyhow::Result<Option<MsgRef>> {
    let Some(e) = entwurf else { return Ok(None) };
    let drafts = service::find_special(tree, Special::Drafts).map(|f| f.name.as_str());
    if e.konto_id != konto_id || drafts != Some(e.ordner.as_str()) || e.uid == 0 {
        return Err(invalid("Entwurf: nur eine Nachricht im Entwürfe-Ordner des sendenden Kontos"));
    }
    Ok(Some(e.clone()))
}

#[derive(Deserialize, Clone)]
pub struct UploadAtt {
    pub name: String,
    #[serde(default)]
    pub mime: Option<String>,
    /// base64
    pub daten: String,
}

/// A mail as written in the compose window.
#[derive(Deserialize, Clone, Default)]
pub struct ComposeReq {
    pub konto_id: i64,
    #[serde(default)]
    pub an: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    #[serde(default)]
    pub betreff: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub anhaenge: Vec<UploadAtt>,
    /// the message answered or forwarded (or the draft being edited)
    #[serde(default)]
    pub bezug: Option<MsgRef>,
    /// antwort | allen | weiterleiten (None: a new mail or a draft)
    #[serde(default)]
    pub art: Option<String>,
    /// attachments of `bezug` taken over (forward inline, a draft)
    #[serde(default)]
    pub original_anhaenge: Vec<usize>,
    /// forward `bezug` as an attachment (.eml)
    #[serde(default)]
    pub als_anhang: bool,
    /// the draft this mail comes from (deleted after sending, replaced on saving)
    #[serde(default)]
    pub entwurf: Option<MsgRef>,
    /// reply headers of a draft being edited (when `art` is not a reply)
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
}

/// The message to send from the request and the referred message.
pub fn outgoing(b: &ComposeReq, original: Option<&[u8]>) -> anyhow::Result<compose::Outgoing> {
    use base64::Engine;
    let list = |s: &str, what: &str| crate::mail::mailboxes(s).map_err(|e| invalid(format!("{what}: {e}")));
    let mut o = compose::Outgoing {
        to: list(&b.an, "An")?,
        cc: list(&b.cc, "Cc")?,
        bcc: list(&b.bcc, "Bcc")?,
        subject: b.betreff.trim().to_string(),
        text: b.text.clone(),
        ..Default::default()
    };
    if b.anhaenge.len() + b.original_anhaenge.len() > MAX_ATTACHMENTS {
        return Err(invalid(format!("Höchstens {MAX_ATTACHMENTS} Anhänge")));
    }
    for a in &b.anhaenge {
        let bytes = base64::engine::general_purpose::STANDARD.decode(a.daten.trim()).map_err(|_| invalid(format!("Anhang „{}“: kein gültiges base64", a.name)))?;
        let mime = a.mime.clone().filter(|m| !m.trim().is_empty() && lettre::message::header::ContentType::parse(m).is_ok()).unwrap_or_else(|| "application/octet-stream".into());
        o.attachments.push(crate::mail::Attachment { name: parse::safe_filename(&a.name), content_type: mime, bytes });
    }
    let kind = b.art.as_deref().filter(|s| !s.trim().is_empty()).map(Kind::parse).transpose().map_err(|e| invalid(e.to_string()))?;
    if let Some(raw) = original {
        if matches!(kind, Some(Kind::Reply | Kind::ReplyAll)) {
            let (irt, refs) = compose::reply_headers(raw);
            o.in_reply_to = irt;
            o.references = refs;
        }
        for i in &b.original_anhaenge {
            let (name, mime, bytes) = parse::attachment(raw, *i).ok_or_else(|| invalid(format!("Anhang {i} der Nachricht gibt es nicht")))?;
            o.attachments.push(crate::mail::Attachment { name, content_type: mime, bytes });
        }
        if b.als_anhang {
            let subject = parse::view(raw, false).map(|v| v.betreff).filter(|s| !s.is_empty()).unwrap_or_else(|| "nachricht".into());
            // a draft's token and blind copies stay in the house
            let bytes = domain::doc_drafts::without_private_headers(raw);
            o.attachments.push(crate::mail::Attachment { name: parse::safe_filename(&format!("{subject}.eml")), content_type: "message/rfc822".into(), bytes });
        }
    }
    if o.in_reply_to.is_none() {
        if let Some(r) = b.in_reply_to.as_deref().filter(|s| !s.trim().is_empty()) {
            o.in_reply_to = Some(compose::check_message_id(r).map_err(|e| invalid(e.to_string()))?);
            o.references = b.references.iter().map(|r| compose::check_message_id(r)).collect::<anyhow::Result<Vec<_>>>().map_err(|e| invalid(e.to_string()))?;
        }
    }
    Ok(o)
}

/// The referred message, if any.
async fn referred(st: &Shared, access: &Access, r: Option<&MsgRef>) -> anyhow::Result<Option<Vec<u8>>> {
    let Some(r) = r else { return Ok(None) };
    let a = account_of(st, access, r.konto_id).await?;
    Ok(Some(raw(st, &a, &r.ordner, r.uid, false).await?.1))
}

/// Sends a mail through account `b.konto_id` and does the rest in the
/// background: copy into Sent (the account's folder Gesendet, else the
/// special-use Sent folder), \Answered or $Forwarded on the original, the
/// draft removed. Returns the Message-ID.
pub async fn send_mail(st: &Shared, actor: &Actor, access: &Access, b: &ComposeReq) -> anyhow::Result<J> {
    let a = account_of(st, access, b.konto_id).await?;
    let ini = load_ini(st).await?;
    let mut cfg = crate::mail::Config::from_account(&a, &ini, true).map_err(|e| conflict(format!("{e:#}")))?;
    let draft = match &b.entwurf {
        Some(_) => draft_ref(b.entwurf.as_ref(), b.konto_id, &super::tree(st, &a).await?)?,
        None => None,
    };
    // a document mail ElageR stored as draft: its send is entered at the document
    let doc = match &draft {
        Some(d) => doc_draft(st, &a, d).await,
        None => None,
    };
    if doc.is_some() && domain::projectmail::available(&*st.db.schema().await) {
        cfg.filer = Some(crate::projectmail::filer(crate::api::mail_ctx(st)));
    }
    let original = referred(st, access, b.bezug.as_ref()).await?;
    let mut out = outgoing(b, original.as_deref())?;
    // the footer of the organisation under every mail (not twice: see `mail_footer::ensure`)
    out.text = with_footer(st, actor, &out.text).await;
    let (msg, id) = compose::build(&cfg.sender, &out, false).map_err(|e| invalid(e.to_string()))?;
    let bytes = msg.formatted();
    let n = out.to.len() + out.cc.len() + out.bcc.len();
    let (id, copy) = crate::mail::send_prepared(&cfg, msg, id, &out.subject).await?;
    tracing::info!("Mail-App: {id} über Konto „{}“ an {n} Empfänger versendet von {}", a.kurzname, actor.user);
    let mut warnungen = Vec::new();
    let mut filing = None;
    if let Some(r) = &doc {
        let store = crate::api::invoice_store(st).map_err(|e| e.into_inner());
        let (f, w) = record_doc_send(&st.db, store, actor, may_record(access, &r.beleg), r, &out, &id, &cfg.sender.to_string(), Some(&a.kurzname)).await;
        filing = f;
        warnungen.extend(w);
    }
    let mut kopie = None;
    // the account's folder Gesendet (and the project folders of a document mail)
    if let Some(c) = copy {
        kopie = a.ordner_gesendet.clone();
        match filing {
            Some((projects, beleg, beleg_id)) => c.spawn_for(projects, beleg, beleg_id),
            None => c.spawn(),
        }
    }
    match a.ordner_gesendet {
        Some(_) => {}
        None if a.imap_server.is_some() => {
            let (st2, a2) = (st.clone(), a.clone());
            let id2 = id.clone();
            tokio::spawn(async move {
                let r = async {
                    let tree = super::tree(&st2, &a2).await?;
                    let t2 = tree.clone();
                    // a missing Sent folder is created
                    let r = with_store(&st2, &a2, move |s| {
                        Box::pin(async move {
                            let sent = service::ensure_special(s, &t2, Special::Sent).await?;
                            s.append(&sent, "(\\Seen)", &bytes).await
                        })
                    })
                    .await;
                    super::forget_tree_without(&a2, &tree, Special::Sent);
                    r
                };
                if let Err(e) = r.await {
                    tracing::warn!("{id2} versendet, aber nicht in „Gesendet“ abgelegt: {e:#}");
                }
            });
            kopie = Some("Sent".into());
        }
        None => {}
    }
    // the original gets \Answered / $Forwarded, a sent draft goes away (best effort)
    let kind = b.art.as_deref().and_then(|k| Kind::parse(k).ok());
    let mark = match (&b.bezug, kind) {
        (Some(r), Some(Kind::Reply | Kind::ReplyAll)) => Some((r.clone(), "\\Answered")),
        (Some(r), Some(Kind::Forward)) => Some((r.clone(), "$Forwarded")),
        _ => None,
    };
    if mark.is_some() || draft.is_some() {
        let st2 = st.clone();
        tokio::spawn(async move {
            if let Some((r, flag)) = mark {
                if let Ok(acc) = account(&st2, r.konto_id).await {
                    let _ = with_store(&st2, &acc, move |s| {
                        Box::pin(async move {
                            service::select_write(s, &r.ordner, r.uidvalidity).await?;
                            s.store_flags(&[r.uid], true, flag).await
                        })
                    })
                    .await;
                }
            }
            if let Some(d) = draft {
                if let Ok(acc) = account(&st2, d.konto_id).await {
                    if let Err(e) = with_store(&st2, &acc, move |s| {
                        Box::pin(async move {
                            service::select_write(s, &d.ordner, d.uidvalidity).await?;
                            service::discard(s, &[d.uid]).await.map(|_| ())
                        })
                    })
                    .await
                    {
                        tracing::warn!("Entwurf nach dem Versand nicht gelöscht: {e:#}");
                    }
                }
            }
        });
    }
    Ok(json!({"ok": true, "message_id": id, "kopie": kopie, "warnung": (!warnungen.is_empty()).then(|| warnungen.join(" "))}))
}

/// The document draft row behind the draft `d` (header `X-ElageR-Beleg`
/// with a token ElageR stored), if any; problems are only logged.
async fn doc_draft(st: &Shared, a: &crate::domain::mail_accounts::MailAccount, d: &MsgRef) -> Option<domain::doc_drafts::Row> {
    let raw = match raw(st, a, &d.ordner, d.uid, false).await {
        Ok((_, r)) => r,
        Err(e) => {
            tracing::warn!("Entwurf {} nicht lesbar: {e:#}", d.uid);
            return None;
        }
    };
    doc_draft_of(&st.db, &raw, d.konto_id).await
}

/// The open document draft (`doc_drafts`) the raw draft of account
/// `konto_id` belongs to: its header, token and account must match.
pub async fn doc_draft_of(db: &crate::db::Db, raw: &[u8], konto_id: i64) -> Option<domain::doc_drafts::Row> {
    let (beleg, id, token) = domain::doc_drafts::header_of(raw)?;
    match domain::doc_drafts::find(db, &beleg, id, &token, konto_id).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("Belegentwurf {beleg} #{id} nicht lesbar: {e:#}");
            None
        }
    }
}

/// The user may enter a send at document `beleg` (the right of its send
/// route: invoices and offers like Verkauf, purchase orders Bestellungen).
pub fn may_record(access: &Access, beleg: &str) -> bool {
    let path = match beleg {
        "rechnung" => "/sales/invoices/0/send",
        "angebot" => "/sales/offers/0/send",
        _ => "/purchase-orders/0/send",
    };
    match (access, crate::api::route_right(&axum::http::Method::POST, path)) {
        (Access::Session(u), Some(r)) => u.may(r),
        (Access::Session(_), None) | (Access::Local | Access::Token, _) => true,
        (Access::Open, _) => false,
    }
}

/// After the mail app sent the document draft `r` as `out`: enters the send
/// at the document (`doc_drafts::record_send`) – unless the user lacks the
/// document's right (`may`) or the document's PDF did not go out; the mail
/// is sent all the same, then with a warning. Returns the filing of the copy
/// (projects, document) and warnings.
#[allow(clippy::too_many_arguments)]
pub async fn record_doc_send(
    db: &crate::db::Db,
    store: anyhow::Result<crate::domain::invoice::Store>,
    actor: &Actor,
    may: bool,
    r: &domain::doc_drafts::Row,
    out: &compose::Outgoing,
    message_id: &str,
    absender: &str,
    konto: Option<&str>,
) -> (Option<(Vec<i64>, &'static str, i64)>, Vec<String>) {
    let what = format!("{} #{}", r.beleg, r.beleg_id);
    if !may {
        tracing::warn!("{message_id} von {} versendet, ohne Recht für {what}: nicht am Beleg eingetragen", actor.user);
        return (None, vec!["Versendet, aber nicht am Beleg eingetragen: dafür fehlt das Recht des Belegs".into()]);
    }
    if !domain::doc_drafts::carries_pdf(r, &out.attachments) {
        tracing::warn!("{message_id} versendet ohne das PDF von {what}: nicht am Beleg eingetragen");
        return (None, vec!["Versendet, aber nicht am Beleg eingetragen: das PDF des Belegs war nicht (unverändert) angehängt".into()]);
    }
    let names = |v: &[lettre::message::Mailbox]| v.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", ");
    let an = [names(&out.to), names(&out.cc)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    let info = domain::doc_drafts::SentInfo { message_id: message_id.to_string(), an, bcc: (!out.bcc.is_empty()).then(|| names(&out.bcc)), absender: absender.to_string(), betreff: out.subject.clone(), konto: konto.map(str::to_string) };
    let recorded = match store {
        Ok(store) => domain::doc_drafts::record_send(db, &store, actor, r, &info).await,
        Err(e) => Err(e),
    };
    match recorded {
        Ok((projects, w)) => {
            let beleg: &'static str = match r.beleg.as_str() {
                "rechnung" => "rechnung",
                "angebot" => "angebot",
                _ => "bestellung",
            };
            (Some((projects, beleg, r.beleg_id)), w)
        }
        Err(e) => {
            tracing::error!("{message_id} versendet, aber nicht am Beleg ({what}) eingetragen: {e:#}");
            (None, vec![format!("Versendet, aber nicht am Beleg eingetragen: {e:#}")])
        }
    }
}

async fn send(State(st): State<Shared>, access: Access, User(actor): User, Json(b): Json<ComposeReq>) -> R<J> {
    allowed(&access)?;
    let actor = crate::api::acting(&st, &access, actor).await;
    Ok(Json(send_mail(&st, &actor, &access, &b).await?))
}

async fn save_draft(State(st): State<Shared>, access: Access, User(actor): User, Json(b): Json<ComposeReq>) -> R<J> {
    allowed(&access)?;
    let a = account_of(&st, &access, b.konto_id).await?;
    let sender = crate::mail::account_sender(&a).map_err(|e| invalid(format!("{e:#}")))?;
    let original = referred(&st, &access, b.bezug.as_ref()).await?;
    let mut out = outgoing(&b, original.as_deref())?;
    let actor = crate::api::acting(&st, &access, actor).await;
    out.text = with_footer(&st, &actor, &out.text).await;
    let (mut msg, _) = compose::build(&sender, &out, true).map_err(|e| invalid(e.to_string()))?;
    let tree = super::tree(&st, &a).await?;
    // the older version is replaced only when it lies in this account's Drafts folder
    let older = draft_ref(b.entwurf.as_ref(), b.konto_id, &tree)?;
    // a document draft keeps its link to the document when edited
    if let Some(e) = &older {
        if let Ok((_, old)) = raw(&st, &a, &e.ordner, e.uid, false).await {
            if let Some(h) = domain::doc_drafts::header_line(&old) {
                msg.headers_mut().set(crate::mail::DocHeader(h));
            }
        }
    }
    let bytes = msg.formatted();
    let replace = older.map(|e| (e.uid, e.uidvalidity));
    let t2 = tree.clone();
    let folder = with_store(&st, &a, move |s| Box::pin(async move { service::save_draft(s, &t2, &bytes, replace).await })).await;
    super::forget_tree_without(&a, &tree, Special::Drafts);
    let folder = folder?;
    Ok(Json(json!({"ok": true, "ordner": folder})))
}

#[derive(Deserialize)]
struct ContactsQ {
    #[serde(default)]
    q: String,
}

/// Address suggestions for To/Cc/Bcc from the addresses and their e-mail list.
async fn contacts(State(st): State<Shared>, access: Access, Query(q): Query<ContactsQ>) -> R<J> {
    allowed(&access)?;
    let needle: String = q.q.trim().to_lowercase().chars().filter(|c| !matches!(c, '%' | '_' | '\\')).take(60).collect();
    if needle.chars().count() < 2 {
        return Ok(Json(json!([])));
    }
    let like = Value::Text(format!("%{needle}%"));
    let mut out: Vec<J> = Vec::new();
    let mut push = |name: String, email: String, adr_id: Option<i64>| {
        let email = email.trim().to_string();
        if email.contains('@') && !out.iter().any(|o| o["email"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(&email))) && out.len() < 20 {
            out.push(json!({"name": name.trim(), "email": email, "adr_id": adr_id}));
        }
    };
    let rows = st
        .db
        .query(
            "SELECT ID, Bezeichnung, Firma, Name, EMail, EMail2 FROM adr WHERE COALESCE(Geloescht, 0) = 0 AND \
             (LOWER(Bezeichnung) LIKE ? OR LOWER(Firma) LIKE ? OR LOWER(Name) LIKE ? OR LOWER(EMail) LIKE ? OR LOWER(EMail2) LIKE ?) ORDER BY Bezeichnung LIMIT 40",
            &[like.clone(), like.clone(), like.clone(), like.clone(), like.clone()],
        )
        .await?;
    for r in &rows {
        let name = r.text("firma").filter(|s| !s.trim().is_empty()).or_else(|| r.text("bezeichnung")).unwrap_or_default();
        for k in ["email", "email2"] {
            if let Some(e) = r.text(k) {
                push(name.clone(), e, r.int("id"));
            }
        }
    }
    let schema = st.db.schema().await.clone();
    if domain::address_emails::available(&schema) {
        let contact = domain::address_emails::has_contact(&schema);
        let cols = if contact { "e.Email, e.Vorname, e.Nachname, e.Bemerkung" } else { "e.Email, e.Bemerkung" };
        let rows = st
            .db
            .query(
                &format!(
                    "SELECT e.Adr_ID, {cols}, a.Bezeichnung, a.Firma FROM {} e JOIN adr a ON a.ID = e.Adr_ID WHERE COALESCE(a.Geloescht, 0) = 0 AND \
                     (LOWER(e.Email) LIKE ? OR LOWER(a.Bezeichnung) LIKE ? OR LOWER(a.Firma) LIKE ?{}) LIMIT 40",
                    domain::address_emails::TABLE,
                    if contact { " OR LOWER(e.Vorname) LIKE ? OR LOWER(e.Nachname) LIKE ?" } else { "" }
                ),
                &if contact { vec![like.clone(), like.clone(), like.clone(), like.clone(), like.clone()] } else { vec![like.clone(), like.clone(), like.clone()] },
            )
            .await?;
        for r in &rows {
            let firm = r.text("firma").filter(|s| !s.trim().is_empty()).or_else(|| r.text("bezeichnung")).unwrap_or_default();
            let person = [r.text("vorname"), r.text("nachname")].into_iter().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            let name = if person.is_empty() { firm } else { format!("{person} ({firm})") };
            if let Some(e) = r.text("email") {
                push(name, e, r.int("adr_id"));
            }
        }
    }
    Ok(Json(J::Array(out)))
}

#[derive(Deserialize)]
struct LinksQ {
    #[serde(default)]
    konto_id: Option<i64>,
    #[serde(default)]
    message_id: Option<String>,
    #[serde(default)]
    ziel_art: Option<String>,
    #[serde(default)]
    ziel_id: Option<i64>,
}

/// Links of a mail (`message_id`, optional `konto_id`) or of a target (`ziel_art`, `ziel_id`).
async fn links(State(st): State<Shared>, access: Access, Query(q): Query<LinksQ>) -> R<Vec<mail_links::MailLink>> {
    allowed(&access)?;
    Ok(Json(match (&q.ziel_art, q.ziel_id, &q.message_id) {
        (Some(art), Some(id), _) => mail_links::list_for_target(&st.db, art, id).await?,
        (_, _, Some(m)) => mail_links::list_for_message(&st.db, q.konto_id, m).await?,
        _ => return Err(invalid("message_id oder ziel_art und ziel_id angeben").into()),
    }))
}

async fn link_add(State(st): State<Shared>, access: Access, User(actor): User, Json(b): Json<mail_links::NewLink>) -> R<mail_links::MailLink> {
    allowed(&access)?;
    // the account must exist (its short name is kept as text)
    let a = domain::mail_accounts::get(&st.db, b.konto_id).await?;
    let n = mail_links::NewLink { konto: Some(a.kurzname), ..b };
    Ok(Json(mail_links::add(&st.db, &actor, &n).await?))
}

async fn link_delete(State(st): State<Shared>, access: Access, User(actor): User, Path(id): Path<i64>) -> R<J> {
    allowed(&access)?;
    mail_links::delete(&st.db, &actor, id).await?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// send and save take a draft only from the Drafts folder of the sending account.
    #[test]
    fn draft_only_from_the_drafts_folder() {
        let info = |n: &str, sp| super::super::store::FolderInfo { name: n.into(), delimiter: Some("/".into()), special: sp, noselect: false, total: None, unseen: None };
        let tree = service::folder_tree(&[info("INBOX", None), info("Entw&APw-rfe", Some(Special::Drafts))], None);
        let r = |konto_id, ordner: &str, uid| MsgRef { konto_id, ordner: ordner.into(), uid, uidvalidity: Some(5) };
        assert!(draft_ref(None, 1, &tree).unwrap().is_none());
        let ok = draft_ref(Some(&r(1, "Entw&APw-rfe", 3)), 1, &tree).unwrap().unwrap();
        assert_eq!((ok.uid, ok.uidvalidity), (3, Some(5)));
        for bad in [r(1, "INBOX", 3), r(2, "Entw&APw-rfe", 3), r(1, "Entwürfe", 3), r(1, "Entw&APw-rfe", 0)] {
            let e = draft_ref(Some(&bad), 1, &tree).unwrap_err();
            assert!(matches!(e.downcast_ref::<domain::DomainError>(), Some(domain::DomainError::Invalid(_))), "{e}");
        }
        // no Drafts folder at all: no draft
        assert!(draft_ref(Some(&r(1, "Drafts", 3)), 1, &service::folder_tree(&[info("INBOX", None)], None)).is_err());
    }

    /// A document draft forwarded as attachment keeps neither its token nor its Bcc.
    #[test]
    fn forward_as_attachment_without_private_headers() {
        let raw = b"Bcc: buero@example.org\r\nFrom: a@example.org\r\nX-ElageR-Beleg: rechnung 4 Rechnung 0123456789abcdef0123456789abcdef\r\nSubject: Rechnung\r\n\r\nText\r\n";
        let b = ComposeReq { konto_id: 1, an: "b@example.com".into(), betreff: "WG: Rechnung".into(), art: Some("weiterleiten".into()), als_anhang: true, ..Default::default() };
        let o = outgoing(&b, Some(raw)).unwrap();
        let eml = String::from_utf8_lossy(&o.attachments[0].bytes).to_string();
        assert_eq!(eml, "From: a@example.org\r\nSubject: Rechnung\r\n\r\nText\r\n");
    }

    #[test]
    fn outgoing_of_a_forward_and_reply() {
        let raw = b"From: a@example.com\r\nSubject: Datenblatt\r\nMessage-ID: <o@example.com>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nanbei\r\n--B\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"../../x.pdf\"\r\n\r\n%PDF\r\n--B--\r\n";
        let b = ComposeReq { konto_id: 1, an: "b@example.com".into(), betreff: "WG: Datenblatt".into(), art: Some("weiterleiten".into()), original_anhaenge: vec![0], als_anhang: true, ..Default::default() };
        let o = outgoing(&b, Some(raw)).unwrap();
        assert_eq!(o.attachments.len(), 2);
        assert_eq!(o.attachments[0].name, "x.pdf");
        assert_eq!((o.attachments[1].name.as_str(), o.attachments[1].content_type.as_str()), ("Datenblatt.eml", "message/rfc822"));
        assert!(o.in_reply_to.is_none(), "a forward is no reply");
        let r = ComposeReq { art: Some("antwort".into()), original_anhaenge: vec![], als_anhang: false, ..b.clone() };
        let o = outgoing(&r, Some(raw)).unwrap();
        assert_eq!(o.in_reply_to.as_deref(), Some("<o@example.com>"));
        assert_eq!(o.references, ["<o@example.com>"]);
        // uploads: base64, unsafe names cleaned, bad mime replaced
        let u = ComposeReq { anhaenge: vec![UploadAtt { name: "..\\boese.txt".into(), mime: Some("text/plain\r\nX: y".into()), daten: "SGFsbG8=".into() }], ..ComposeReq { konto_id: 1, an: "b@example.com".into(), ..Default::default() } };
        let o = outgoing(&u, None).unwrap();
        assert_eq!((o.attachments[0].name.as_str(), o.attachments[0].content_type.as_str(), o.attachments[0].bytes.as_slice()), ("boese.txt", "application/octet-stream", &b"Hallo"[..]));
        assert!(outgoing(&ComposeReq { an: "kein-at".into(), ..Default::default() }, None).is_err());
        assert!(outgoing(&ComposeReq { in_reply_to: Some("<x y@z>".into()), ..Default::default() }, None).is_err());
    }

    #[test]
    fn mail_paths_need_the_right() {
        use axum::http::Method;
        for (m, p) in [(Method::GET, "/mail/accounts"), (Method::GET, "/mail/accounts/1/messages"), (Method::POST, "/mail/send"), (Method::POST, "/mail/accounts/1/delete"), (Method::DELETE, "/mail/links/3")] {
            assert_eq!(crate::api::route_right(&m, p), Some(crate::auth::Right::Mail), "{m} {p}");
        }
        let user = |rights: Vec<crate::auth::Right>| Access::Session(crate::auth::SessionUser { id: 1, name: "Lea".into(), rolle: Some("lesen".into()), rechte: rights, client: None });
        let e = allowed(&user(vec![crate::auth::Right::Teile])).unwrap_err().to_string();
        assert!(e.contains("Mail"), "{e}");
        assert!(allowed(&user(vec![crate::auth::Right::Mail])).is_ok());
        assert!(allowed(&Access::Local).is_ok() && allowed(&Access::Token).is_ok());
        assert!(allowed(&Access::Open).unwrap_err().to_string().contains("--token"));
    }
}
