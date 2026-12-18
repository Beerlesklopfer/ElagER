// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The mail app's operations on any [`MailStore`]: the folder tree with the
//! special folders, a page of the message list by UID, reading, flags,
//! moving, deleting (into the trash; for good only there and only
//! confirmed) and drafts.

use super::parse::{self, ListItem};
use super::store::{FolderInfo, MailStore, Selected, Special};
use crate::domain::{conflict, invalid};
use anyhow::Result;
use serde::Serialize;

/// Most messages of one page of the list.
pub const MAX_PAGE: usize = 200;

/// One folder of the tree.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FolderView {
    /// the name on the server (modified UTF-7): the key in every request
    pub name: String,
    /// the full path as text (decoded)
    pub pfad: String,
    /// the last part of the path, as shown
    pub anzeige: String,
    /// depth in the tree (0: top level)
    pub ebene: usize,
    pub special: Option<Special>,
    pub noselect: bool,
    pub total: Option<u32>,
    pub unseen: Option<u32>,
}

/// Well-known names of the special folders, for servers without special-use
/// attributes (compared without case, also below `INBOX.`/`INBOX/`).
fn fallback_names(s: Special) -> &'static [&'static str] {
    match s {
        Special::Sent => &["Sent", "Gesendet", "Sent Items", "Sent Messages", "Gesendete Elemente", "Gesendete Objekte"],
        Special::Drafts => &["Drafts", "Entwürfe", "Draft"],
        Special::Trash => &["Trash", "Papierkorb", "Deleted Items", "Deleted Messages", "Gelöschte Elemente", "Gelöschte Objekte"],
        Special::Junk => &["Junk", "Spam", "Junk E-Mail", "Junk-E-Mail"],
        Special::Archive => &["Archive", "Archiv"],
        _ => &[],
    }
}

/// The folder of role `s`: the one marked so by the server, else a
/// well-known name (`configured_sent` first for Sent).
pub fn find_special<'a>(folders: &'a [FolderView], s: Special) -> Option<&'a FolderView> {
    if let Some(f) = folders.iter().find(|f| f.special == Some(s) && !f.noselect) {
        return Some(f);
    }
    None
}

/// What ElageR creates for a missing special folder: the usual English name
/// (below the server's prefix), the special-use attribute, the German label.
fn created_as(s: Special) -> Option<(&'static str, &'static str, &'static str)> {
    match s {
        Special::Drafts => Some(("Drafts", "\\Drafts", "Entwürfe")),
        Special::Trash => Some(("Trash", "\\Trash", "Papierkorb")),
        Special::Sent => Some(("Sent", "\\Sent", "Gesendet")),
        _ => None,
    }
}

/// The special folders ElageR needs (Entwürfe, Papierkorb, Gesendet) that
/// the server's list `list` lacks, as German labels (`configured_sent`: the
/// account's folder Gesendet).
pub fn missing_specials(list: &[FolderInfo], configured_sent: Option<&str>) -> Vec<String> {
    let tree = folder_tree(list, configured_sent);
    [Special::Drafts, Special::Trash, Special::Sent]
        .into_iter()
        .filter(|s| find_special(&tree, *s).is_none())
        .filter_map(|s| created_as(s).map(|(_, _, label)| label.to_string()))
        .collect()
}

/// The folder of role `s` (Drafts, Trash or Sent), created when the server
/// has none: the list is read again first (the tree may be old; a folder
/// named Drafts/Entwürfe … without attribute is used as it is), then
/// `<prefix>Drafts` is created – with the special-use attribute where the
/// server can set it – and subscribed. An existing folder is never renamed
/// or deleted; a refused CREATE stops with the server's answer.
pub async fn ensure_special<S: MailStore>(s: &mut S, folders: &[FolderView], sp: Special) -> Result<String> {
    if let Some(f) = find_special(folders, sp) {
        return Ok(f.name.clone());
    }
    let (base, attr, label) = created_as(sp).ok_or_else(|| invalid("Diesen Sonderordner legt ElageR nicht an"))?;
    let list = s.folders().await?;
    if let Some(f) = find_special(&folder_tree(&list, None), sp) {
        return Ok(f.name.clone());
    }
    let plain: Vec<crate::projectmail::Folder> = list.iter().map(|f| crate::projectmail::Folder { name: f.name.clone(), delimiter: f.delimiter.clone() }).collect();
    let name = format!("{}{base}", crate::projectmail::layout(&plain).prefix);
    let shown = crate::imaputf7::display(&name);
    if list.iter().any(|f| f.name.eq_ignore_ascii_case(&name)) {
        return Err(conflict(format!("{label}-Ordner: „{shown}“ gibt es, er ist aber nicht wählbar – bitte am Mailserver prüfen")));
    }
    let mark = s.caps().create_special_use.then_some(attr);
    s.create(&name, mark).await.map_err(|e| anyhow::anyhow!("{label}-Ordner fehlt, „{shown}“ ließ sich nicht anlegen: {e:#}"))?;
    Ok(name)
}

/// Which of several folders with the attribute of `s` keeps the role (the
/// smallest wins): selectable, then the usual English name (`Sent`, also
/// below `INBOX.`), then the name – nothing that changes between sessions
/// (the account's configured folder Gesendet wins before, see [`folder_tree`]).
fn special_preference(f: &FolderView, s: Special) -> (bool, bool, String) {
    let usual = match s {
        Special::Junk => "junk",
        Special::Archive => "archive",
        _ => created_as(s).map(|(n, _, _)| n).unwrap_or(""),
    };
    let p = f.pfad.to_lowercase();
    let short = p.strip_prefix("inbox.").or_else(|| p.strip_prefix("inbox/")).unwrap_or(&p);
    (f.noselect, !short.eq_ignore_ascii_case(usual), p.clone())
}

/// The tree from the server's list: specials marked (by attribute, else by
/// name), INBOX first, then the special folders, then the others by name;
/// children right after their parent.
pub fn folder_tree(list: &[FolderInfo], configured_sent: Option<&str>) -> Vec<FolderView> {
    let mut v: Vec<FolderView> = list
        .iter()
        .map(|f| {
            let pfad = if f.name.eq_ignore_ascii_case("INBOX") { "INBOX".to_string() } else { crate::imaputf7::display(&f.name) };
            let parts: Vec<&str> = match f.delimiter.as_deref().filter(|d| !d.is_empty()) {
                Some(d) => pfad.split(d).collect(),
                None => vec![pfad.as_str()],
            };
            let special = if f.name.eq_ignore_ascii_case("INBOX") { Some(Special::Inbox) } else { f.special };
            FolderView {
                name: f.name.clone(),
                anzeige: parts.last().copied().unwrap_or("").to_string(),
                ebene: parts.len().saturating_sub(1),
                pfad: pfad.clone(),
                special,
                noselect: f.noselect,
                total: f.total,
                unseen: f.unseen,
            }
        })
        .collect();
    // the account's own folder Gesendet wins
    if let Some(c) = configured_sent {
        if let Some(i) = v.iter().position(|f| f.name == c || f.pfad == c) {
            for f in v.iter_mut() {
                if f.special == Some(Special::Sent) {
                    f.special = None;
                }
            }
            v[i].special = Some(Special::Sent);
        }
    }
    // several folders with the same attribute (Dovecot: "Sent" and "Sent
    // Messages" both \Sent): one keeps the role, the others show their name
    for s in [Special::Sent, Special::Drafts, Special::Trash, Special::Junk, Special::Archive] {
        let marked: Vec<usize> = (0..v.len()).filter(|&i| v[i].special == Some(s)).collect();
        if marked.len() < 2 {
            continue;
        }
        let keep = marked.iter().copied().min_by_key(|&i| special_preference(&v[i], s)).unwrap_or(marked[0]);
        for i in marked {
            if i != keep {
                v[i].special = None;
            }
        }
    }
    for s in [Special::Sent, Special::Drafts, Special::Trash, Special::Junk, Special::Archive] {
        if v.iter().any(|f| f.special == Some(s)) {
            continue;
        }
        let names = fallback_names(s);
        let hit = v.iter().position(|f| {
            f.special.is_none() && !f.noselect && {
                let p = f.pfad.to_lowercase();
                let short = p.strip_prefix("inbox.").or_else(|| p.strip_prefix("inbox/")).unwrap_or(&p);
                names.iter().any(|n| n.to_lowercase() == short)
            }
        });
        if let Some(i) = hit {
            v[i].special = Some(s);
        }
    }
    let rank = |s: Option<Special>| match s {
        Some(Special::Inbox) => 0,
        Some(Special::Drafts) => 1,
        Some(Special::Sent) => 2,
        Some(Special::Archive) => 3,
        Some(Special::Junk) => 4,
        Some(Special::Trash) => 5,
        _ => 10,
    };
    // sort key: per level (rank of the folder at that level, its name)
    let by_path: std::collections::HashMap<String, Option<Special>> = v.iter().map(|f| (f.pfad.clone(), f.special)).collect();
    let delim: std::collections::HashMap<String, Option<String>> = list.iter().map(|f| (f.name.clone(), f.delimiter.clone())).collect();
    let key = |f: &FolderView| -> Vec<(i32, String)> {
        let d = delim.get(&f.name).cloned().flatten().filter(|d| !d.is_empty());
        let parts: Vec<&str> = match &d {
            Some(d) => f.pfad.split(d.as_str()).collect(),
            None => vec![f.pfad.as_str()],
        };
        let mut out = Vec::new();
        for i in 0..parts.len() {
            let prefix = match &d {
                Some(d) => parts[..=i].join(d),
                None => f.pfad.clone(),
            };
            out.push((rank(by_path.get(&prefix).copied().flatten()), parts[i].to_lowercase()));
        }
        out
    };
    v.sort_by_cached_key(key);
    v
}

/// One page of the list.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Page {
    pub uidvalidity: u32,
    /// messages in the folder
    pub gesamt: u32,
    /// matching messages (the whole folder without a search)
    pub treffer: usize,
    pub nachrichten: Vec<ListItem>,
    /// for the next page: `vor_uid` (None: this was the last)
    pub naechste_vor_uid: Option<u32>,
}

/// An IMAP quoted string of user input (no control characters, at most 200).
fn quoted(s: &str) -> Result<String> {
    let t = s.trim();
    if t.is_empty() {
        return Err(invalid("Suchtext fehlt"));
    }
    if t.chars().count() > 200 || t.chars().any(char::is_control) {
        return Err(invalid("Suchtext: höchstens 200 Zeichen, keine Steuerzeichen"));
    }
    Ok(format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// The IMAP search criteria for `text` in `field` (von | betreff | text | alle).
pub fn search_criteria(field: &str, text: &str) -> Result<String> {
    let q = quoted(text)?;
    let c = match field.trim().to_ascii_lowercase().as_str() {
        "von" | "from" => format!("FROM {q}"),
        "betreff" | "subject" => format!("SUBJECT {q}"),
        "text" | "body" => format!("BODY {q}"),
        "" | "alle" | "all" => format!("OR OR FROM {q} SUBJECT {q} BODY {q}"),
        o => return Err(invalid(format!("Suchfeld „{o}“ unbekannt: von, betreff, text oder alle"))),
    };
    Ok(match text.is_ascii() {
        true => c,
        false => format!("CHARSET UTF-8 {c}"),
    })
}

/// A page of `folder`, newest UID first: the messages below `before` (all
/// without), at most `limit`, matching `search` (field, text) if given.
pub async fn list_page<S: MailStore>(s: &mut S, folder: &str, before: Option<u32>, limit: usize, search: Option<(&str, &str)>) -> Result<Page> {
    let limit = limit.clamp(1, MAX_PAGE);
    let sel = s.select(folder, false).await?;
    let mut page = Page { uidvalidity: sel.uidvalidity, gesamt: sel.exists, ..Default::default() };
    if before == Some(0) || before == Some(1) || sel.exists == 0 {
        return Ok(page);
    }
    // messages only marked \Deleted (a server without UIDPLUS) are not shown
    let mut criteria = match before {
        Some(b) => format!("UID 1:{} UNDELETED", b - 1),
        None => "UNDELETED".to_string(),
    };
    if let Some((field, text)) = search {
        let c = search_criteria(field, text)?;
        // CHARSET must come first
        criteria = match c.strip_prefix("CHARSET UTF-8 ") {
            Some(rest) => format!("CHARSET UTF-8 {criteria} {rest}"),
            None => format!("{criteria} {c}"),
        };
    }
    let mut uids = s.search(&criteria).await?;
    // a server answers UID n:* with the highest UID even when it is below n
    if let Some(b) = before {
        uids.retain(|u| *u < b);
    }
    uids.sort_unstable_by(|a, b| b.cmp(a));
    uids.dedup();
    page.treffer = uids.len();
    let chunk: Vec<u32> = uids.iter().take(limit).copied().collect();
    if uids.len() > limit {
        page.naechste_vor_uid = chunk.last().copied();
    }
    let mut items: Vec<ListItem> = s.fetch_headers(&chunk).await?.iter().map(parse::list_item).collect();
    items.sort_by(|a, b| b.uid.cmp(&a.uid));
    page.nachrichten = items;
    Ok(page)
}

/// The raw message `uid` of `folder`; `mark_seen` sets `\Seen` (Evolution
/// marks a mail read when it is shown).
pub async fn read<S: MailStore>(s: &mut S, folder: &str, uid: u32, mark_seen: bool) -> Result<(u32, Vec<u8>)> {
    let sel = s.select(folder, mark_seen).await?;
    let raw = s.fetch_message(uid).await?.ok_or_else(|| crate::domain::not_found(format!("Nachricht {uid} ist nicht mehr im Ordner")))?;
    if mark_seen {
        s.store_flags(&[uid], true, "\\Seen").await?;
    }
    Ok((sel.uidvalidity, raw))
}

/// The IMAP flag of a flag name of the GUI.
pub fn flag_name(f: &str) -> Result<&'static str> {
    match f.trim().to_ascii_lowercase().as_str() {
        "gelesen" | "seen" => Ok("\\Seen"),
        "markiert" | "flagged" => Ok("\\Flagged"),
        "beantwortet" | "answered" => Ok("\\Answered"),
        "weitergeleitet" | "forwarded" => Ok("$Forwarded"),
        o => Err(invalid(format!("Unbekannte Markierung „{o}“: gelesen, markiert, beantwortet oder weitergeleitet"))),
    }
}

fn check_uids(uids: &[u32]) -> Result<()> {
    if uids.is_empty() {
        return Err(invalid("Keine Nachricht gewählt"));
    }
    if uids.len() > 1000 {
        return Err(invalid("Höchstens 1000 Nachrichten auf einmal"));
    }
    if uids.contains(&0) {
        return Err(invalid("UID 0 gibt es nicht"));
    }
    Ok(())
}

/// Refusal of a permanent delete on a server without UIDPLUS.
pub const NO_UIDPLUS: &str = "Server unterstützt UIDPLUS nicht – endgültiges Löschen nicht möglich";

/// Refusal when the folder changed (UIDVALIDITY) since the GUI listed it.
pub const STALE: &str = "Ordner wurde zwischenzeitlich verändert, bitte neu laden";

/// Opens `folder` for writing; `expect`: the UIDVALIDITY the caller listed
/// the UIDs with (a different one means other messages: 409).
pub async fn select_write<S: MailStore>(s: &mut S, folder: &str, expect: Option<u32>) -> Result<Selected> {
    let sel = s.select(folder, true).await?;
    if expect.is_some_and(|v| v != sel.uidvalidity) {
        return Err(conflict(STALE));
    }
    Ok(sel)
}

/// Removes messages of the selected folder: `\Deleted`, then UID EXPUNGE
/// where the server has UIDPLUS; without it they stay marked only (never a
/// plain EXPUNGE, which would take other `\Deleted` messages along).
/// Returns whether they are gone.
pub async fn discard<S: MailStore>(s: &mut S, uids: &[u32]) -> Result<bool> {
    s.store_flags(uids, true, "\\Deleted").await?;
    if !s.caps().uidplus {
        return Ok(false);
    }
    s.expunge(uids).await?;
    Ok(true)
}

/// Moves messages of the selected folder into `target`: MOVE, else COPY and
/// [`discard`].
pub async fn relocate<S: MailStore>(s: &mut S, uids: &[u32], target: &str) -> Result<()> {
    if s.caps().mv {
        return s.move_to(uids, target).await;
    }
    s.copy_to(uids, target).await?;
    discard(s, uids).await?;
    Ok(())
}

/// Sets or clears a flag.
pub async fn set_flag<S: MailStore>(s: &mut S, folder: &str, uids: &[u32], flag: &str, on: bool, expect: Option<u32>) -> Result<()> {
    check_uids(uids)?;
    let f = flag_name(flag)?;
    select_write(s, folder, expect).await?;
    s.store_flags(uids, on, f).await
}

/// Moves messages into `target` (a selectable folder of the tree).
pub async fn move_to<S: MailStore>(s: &mut S, folders: &[FolderView], folder: &str, uids: &[u32], target: &str, expect: Option<u32>) -> Result<()> {
    check_uids(uids)?;
    if folder == target {
        return Err(invalid("Quell- und Zielordner sind gleich"));
    }
    if !folders.iter().any(|f| f.name == target && !f.noselect) {
        return Err(invalid(format!("Zielordner „{}“ gibt es nicht", crate::imaputf7::display(target))));
    }
    select_write(s, folder, expect).await?;
    relocate(s, uids, target).await
}

/// What [`delete`] did.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Deleted {
    /// moved into this folder (the trash)
    pub papierkorb: Option<String>,
    /// deleted for good
    pub endgueltig: bool,
    pub anzahl: usize,
}

/// Deletes messages: into the trash (special-use `\Trash`, else a folder
/// named Trash/Papierkorb …); inside the trash only for good, and only with
/// `confirmed` (the GUI asks first).
pub async fn delete<S: MailStore>(s: &mut S, folders: &[FolderView], folder: &str, uids: &[u32], permanent: bool, confirmed: bool, expect: Option<u32>) -> Result<Deleted> {
    check_uids(uids)?;
    let trash = find_special(folders, Special::Trash);
    let in_trash = trash.is_some_and(|t| t.name == folder);
    if permanent || in_trash {
        if !in_trash {
            return Err(invalid("Endgültig löschen geht nur im Papierkorb – sonst wird die Nachricht in den Papierkorb verschoben"));
        }
        if !confirmed {
            return Err(invalid("Endgültig löschen nur nach Bestätigung (bestaetigt: true): die Nachrichten sind danach unwiederbringlich weg"));
        }
        if !s.caps().uidplus {
            return Err(conflict(NO_UIDPLUS));
        }
        select_write(s, folder, expect).await?;
        discard(s, uids).await?;
        return Ok(Deleted { papierkorb: None, endgueltig: true, anzahl: uids.len() });
    }
    // no trash yet: created (nothing is deleted when that fails)
    let t = ensure_special(s, folders, Special::Trash).await?;
    select_write(s, folder, expect).await?;
    relocate(s, uids, &t).await?;
    Ok(Deleted { papierkorb: Some(t), endgueltig: false, anzahl: uids.len() })
}

/// Stores a draft in the Drafts folder (flags `\Draft \Seen`); `replace`:
/// the UID of the older version there (with the UIDVALIDITY it was read
/// with), removed afterwards (see [`discard`]). A missing Drafts folder is
/// created ([`ensure_special`]). Returns the folder.
pub async fn save_draft<S: MailStore>(s: &mut S, folders: &[FolderView], message: &[u8], replace: Option<(u32, Option<u32>)>) -> Result<String> {
    let name = ensure_special(s, folders, Special::Drafts).await?;
    // a stale UID would hit another message: check before anything is stored
    let replace = replace.filter(|(u, _)| *u > 0);
    if let Some((_, v)) = replace {
        select_write(s, &name, v).await?;
    }
    s.append(&name, "(\\Draft \\Seen)", message).await?;
    if let Some((old, v)) = replace {
        select_write(s, &name, v).await?;
        discard(s, &[old]).await?;
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::super::store::fake::FakeStore;
    use super::*;

    fn info(name: &str, special: Option<Special>) -> FolderInfo {
        FolderInfo { name: name.into(), delimiter: Some("/".into()), special, noselect: false, total: None, unseen: None }
    }

    #[test]
    fn tree_with_special_folders() {
        let list = vec![
            info("Archiv/2026", None),
            info("Gel&APY-schte Elemente", Some(Special::Trash)),
            info("INBOX", None),
            info("Entw&APw-rfe", None),
            info("Sent", Some(Special::Sent)),
            info("Archiv", None),
            info("INBOX/Lieferanten", None),
            FolderInfo { noselect: true, ..info("Projekte", None) },
            info("Projekte/Gr&APYA3w-e", None),
        ];
        let t = folder_tree(&list, None);
        let names: Vec<&str> = t.iter().map(|f| f.pfad.as_str()).collect();
        assert_eq!(names, ["INBOX", "INBOX/Lieferanten", "Entwürfe", "Sent", "Archiv", "Archiv/2026", "Gelöschte Elemente", "Projekte", "Projekte/Größe"]);
        let sp = |n: &str| t.iter().find(|f| f.pfad == n).unwrap().special;
        assert_eq!(sp("INBOX"), Some(Special::Inbox));
        assert_eq!(sp("Entwürfe"), Some(Special::Drafts), "by name");
        assert_eq!(sp("Gelöschte Elemente"), Some(Special::Trash), "by attribute");
        assert_eq!(sp("Archiv"), Some(Special::Archive));
        let g = t.iter().find(|f| f.pfad == "Projekte/Größe").unwrap();
        assert_eq!((g.anzeige.as_str(), g.ebene, g.name.as_str()), ("Größe", 1, "Projekte/Gr&APYA3w-e"));
        // the account's configured folder Gesendet wins over the attribute
        let t = folder_tree(&[info("Sent", Some(Special::Sent)), info("Gesendet", None)], Some("Gesendet"));
        assert_eq!(find_special(&t, Special::Sent).unwrap().name, "Gesendet");
        // Dovecot marks "Sent" and "Sent Messages" both \Sent: one Gesendet only
        let both = [info("Sent Messages", Some(Special::Sent)), info("INBOX", None), info("Sent", Some(Special::Sent))];
        let t = folder_tree(&both, None);
        assert_eq!(t.iter().filter(|f| f.special == Some(Special::Sent)).count(), 1);
        assert_eq!(find_special(&t, Special::Sent).unwrap().name, "Sent", "the usual name wins");
        assert_eq!(t.iter().find(|f| f.name == "Sent Messages").unwrap().special, None, "shown by its own name");
        let mut swapped = both.clone();
        swapped.reverse();
        assert_eq!(find_special(&folder_tree(&swapped, None), Special::Sent).unwrap().name, "Sent", "independent of the order");
        // without the usual name: by name, never by the message count; the configured one always
        let t = folder_tree(&[FolderInfo { total: Some(9), ..info("Sent Items", Some(Special::Sent)) }, FolderInfo { total: Some(0), ..info("Gesendet", Some(Special::Sent)) }], None);
        assert_eq!(find_special(&t, Special::Sent).unwrap().name, "Gesendet");
        assert_eq!(find_special(&folder_tree(&both, Some("Sent Messages")), Special::Sent).unwrap().name, "Sent Messages");
        // INBOX.Trash style
        let t = folder_tree(&[FolderInfo { delimiter: Some(".".into()), ..info("INBOX.Trash", None) }], None);
        assert_eq!(t[0].special, Some(Special::Trash));
    }

    fn mail(n: u32, from: &str, subject: &str) -> String {
        format!("From: {from}\r\nSubject: {subject}\r\nMessage-ID: <m{n}@x>\r\nDate: Fri, 18 Dec 2026 10:00:00 +0100\r\n\r\nText {n}\r\n")
    }

    fn store() -> (FakeStore, Vec<FolderView>) {
        let mut s = FakeStore::new(&[("INBOX", None), ("Trash", Some(Special::Trash)), ("Drafts", Some(Special::Drafts)), ("Archiv", None)]);
        for i in 1..=7u32 {
            s.put("INBOX", if i % 2 == 0 { &["\\Seen"] } else { &[] }, &mail(i, if i == 3 { "Reichelt <shop@reichelt.de>" } else { "anna@example.com" }, &format!("Nachricht {i}")));
        }
        let tree = folder_tree(&futures_util::FutureExt::now_or_never(s.folders()).unwrap().unwrap(), None);
        (s, tree)
    }

    #[tokio::test]
    async fn list_pages_by_uid() {
        let (mut s, _) = store();
        let p = list_page(&mut s, "INBOX", None, 3, None).await.unwrap();
        assert_eq!(p.nachrichten.iter().map(|m| m.uid).collect::<Vec<_>>(), [7, 6, 5]);
        assert_eq!((p.gesamt, p.treffer, p.naechste_vor_uid, p.uidvalidity), (7, 7, Some(5), 100));
        assert!(p.nachrichten[1].gelesen && !p.nachrichten[0].gelesen);
        let p = list_page(&mut s, "INBOX", Some(5), 3, None).await.unwrap();
        assert_eq!(p.nachrichten.iter().map(|m| m.uid).collect::<Vec<_>>(), [4, 3, 2]);
        let p = list_page(&mut s, "INBOX", Some(2), 3, None).await.unwrap();
        assert_eq!(p.nachrichten.iter().map(|m| m.uid).collect::<Vec<_>>(), [1]);
        assert_eq!(p.naechste_vor_uid, None);
        // search by sender, only headers fetched
        let p = list_page(&mut s, "INBOX", None, 50, Some(("von", "reichelt"))).await.unwrap();
        assert_eq!(p.nachrichten.iter().map(|m| m.uid).collect::<Vec<_>>(), [3]);
        assert!(s.log.iter().any(|l| l.starts_with("SEARCH UNDELETED FROM \"reichelt\"")), "{:?}", s.log);
        assert!(s.log.iter().all(|l| !l.starts_with("SELECT")), "the list examines, never selects: {:?}", s.log);
    }

    #[test]
    fn search_criteria_are_quoted() {
        assert_eq!(search_criteria("betreff", "a \"b\" \\c").unwrap(), "SUBJECT \"a \\\"b\\\" \\\\c\"");
        assert_eq!(search_criteria("von", "Jörg").unwrap(), "CHARSET UTF-8 FROM \"Jörg\"");
        assert!(search_criteria("von", "a\r\nb").is_err());
        assert!(search_criteria("x", "a").is_err());
        assert!(search_criteria("alle", "  ").is_err());
    }

    #[tokio::test]
    async fn delete_moves_to_trash_and_purges_only_there() {
        let (mut s, tree) = store();
        let d = delete(&mut s, &tree, "INBOX", &[7, 6], false, false, None).await.unwrap();
        assert_eq!(d, Deleted { papierkorb: Some("Trash".into()), endgueltig: false, anzahl: 2 });
        assert_eq!(s.uids("INBOX"), [1, 2, 3, 4, 5]);
        assert_eq!(s.uids("Trash").len(), 2);
        // for good: not outside the trash, not without confirmation
        let e = delete(&mut s, &tree, "INBOX", &[5], true, true, None).await.unwrap_err().to_string();
        assert!(e.contains("nur im Papierkorb"), "{e}");
        assert_eq!(s.uids("INBOX").len(), 5);
        let e = delete(&mut s, &tree, "Trash", &[1], false, false, None).await.unwrap_err().to_string();
        assert!(e.contains("Bestätigung"), "{e}");
        assert_eq!(s.uids("Trash").len(), 2);
        let d = delete(&mut s, &tree, "Trash", &[1], true, true, None).await.unwrap();
        assert!(d.endgueltig);
        assert_eq!(s.uids("Trash"), [2]);
        // no trash at all: created (with \Trash where the server can), then used
        let mut bare = FakeStore::new(&[("INBOX", None)]);
        bare.create_special_use = true;
        bare.put("INBOX", &[], &mail(1, "a@b", "x"));
        let t = folder_tree(&[info("INBOX", None)], None);
        let d = delete(&mut bare, &t, "INBOX", &[1], false, false, None).await.unwrap();
        assert_eq!(d.papierkorb.as_deref(), Some("Trash"));
        assert!(bare.log.contains(&"CREATE Trash (USE (\\Trash))".to_string()), "{:?}", bare.log);
        assert!(bare.log.contains(&"SUBSCRIBE Trash".to_string()));
        assert_eq!(bare.uids("Trash"), [1]);
        assert!(bare.uids("INBOX").is_empty());
        // CREATE refused: a clear message, nothing deleted
        let mut bare = FakeStore::new(&[("INBOX", None)]);
        bare.no_create = true;
        bare.put("INBOX", &[], &mail(1, "a@b", "x"));
        let e = delete(&mut bare, &t, "INBOX", &[1], false, false, None).await.unwrap_err().to_string();
        assert!(e.contains("Papierkorb-Ordner fehlt") && e.contains("„Trash“") && e.contains("NOPERM"), "{e}");
        assert_eq!(bare.uids("INBOX"), [1]);
    }

    fn tree_of(s: &mut FakeStore) -> Vec<FolderView> {
        folder_tree(&futures_util::FutureExt::now_or_never(s.folders()).unwrap().unwrap(), None)
    }

    /// A missing Drafts folder is created on the first save (without USE on a
    /// server that cannot set it) and used; the second save finds it.
    #[tokio::test]
    async fn missing_drafts_folder_is_created() {
        let mut s = FakeStore::new(&[("INBOX", None), ("Sent", Some(Special::Sent))]);
        let tree = tree_of(&mut s);
        let f = save_draft(&mut s, &tree, b"Subject: E\r\n\r\nx", None).await.unwrap();
        assert_eq!(f, "Drafts");
        assert!(s.log.contains(&"CREATE Drafts".to_string()), "{:?}", s.log);
        assert_eq!(s.uids("Drafts").len(), 1);
        // a newer tree knows it (by name): nothing created again
        let tree = tree_of(&mut s);
        let n = s.log.len();
        save_draft(&mut s, &tree, b"Subject: E2\r\n\r\nx", None).await.unwrap();
        assert!(s.log[n..].iter().all(|l| !l.starts_with("CREATE")), "{:?}", s.log);
        assert_eq!(s.uids("Drafts").len(), 2);
        // an old tree (without Drafts): the server is asked again, nothing created
        let old = folder_tree(&[info("INBOX", None)], None);
        let n = s.log.len();
        save_draft(&mut s, &old, b"Subject: E3\r\n\r\nx", None).await.unwrap();
        assert!(s.log[n..].iter().any(|l| l == "LIST") && s.log[n..].iter().all(|l| !l.starts_with("CREATE")), "{:?}", s.log);
    }

    /// A server keeping every folder below `INBOX.`: the folder goes there too.
    #[tokio::test]
    async fn created_below_the_namespace_prefix() {
        let mut s = FakeStore::new(&[("INBOX", None), ("INBOX.Archiv", None), ("INBOX.Sent", None)]);
        s.delimiter = Some(".");
        s.create_special_use = true;
        let tree = tree_of(&mut s);
        let f = save_draft(&mut s, &tree, b"Subject: E\r\n\r\nx", None).await.unwrap();
        assert_eq!(f, "INBOX.Drafts");
        assert!(s.log.contains(&"CREATE INBOX.Drafts (USE (\\Drafts))".to_string()), "{:?}", s.log);
        assert!(s.log.contains(&"SUBSCRIBE INBOX.Drafts".to_string()));
        assert_eq!(s.uids("INBOX.Drafts").len(), 1);
    }

    /// „Entwürfe“ without attribute is the Drafts folder: used, nothing created.
    #[tokio::test]
    async fn existing_named_drafts_folder_is_used() {
        let mut s = FakeStore::new(&[("INBOX", None), ("Entw&APw-rfe", None)]);
        let tree = tree_of(&mut s);
        let f = save_draft(&mut s, &tree, b"Subject: E\r\n\r\nx", None).await.unwrap();
        assert_eq!(f, "Entw&APw-rfe");
        assert!(s.log.iter().all(|l| !l.starts_with("CREATE")), "{:?}", s.log);
        assert_eq!(s.folders.len(), 2);
    }

    /// CREATE refused: the message names the folder and the server's answer,
    /// nothing is stored.
    #[tokio::test]
    async fn refused_create_stores_nothing() {
        let mut s = FakeStore::new(&[("INBOX", None)]);
        s.no_create = true;
        let tree = tree_of(&mut s);
        let e = save_draft(&mut s, &tree, b"Subject: E\r\n\r\nx", None).await.unwrap_err().to_string();
        assert!(e.contains("Entwürfe-Ordner fehlt") && e.contains("„Drafts“") && e.contains("NOPERM"), "{e}");
        assert!(s.log.iter().all(|l| !l.starts_with("APPEND")), "{:?}", s.log);
        assert_eq!(s.folders.len(), 1);
        // a \Noselect node of that name is never touched
        let mut s = FakeStore::new(&[("INBOX", None), ("Drafts", None)]);
        s.folders.get_mut("Drafts").unwrap().noselect = true;
        let tree = tree_of(&mut s);
        let e = save_draft(&mut s, &tree, b"x", None).await.unwrap_err().to_string();
        assert!(e.contains("nicht wählbar"), "{e}");
        assert!(s.log.iter().all(|l| !l.starts_with("CREATE") && !l.starts_with("APPEND")), "{:?}", s.log);
    }

    #[test]
    fn missing_specials_for_the_connection_test() {
        let list = [info("INBOX", None), info("Gesendet", None), info("M&APw-ll", Some(Special::Trash))];
        assert_eq!(missing_specials(&list, None), ["Entwürfe"]);
        assert_eq!(missing_specials(&[info("INBOX", None), info("Ausgang", None)], Some("Ausgang")), ["Entwürfe", "Papierkorb"]);
    }

    #[tokio::test]
    async fn flags_move_read_and_drafts() {
        let (mut s, tree) = store();
        set_flag(&mut s, "INBOX", &[1], "markiert", true, None).await.unwrap();
        assert!(s.folders["INBOX"].messages[&1].0.contains(&"\\Flagged".to_string()));
        assert!(set_flag(&mut s, "INBOX", &[1], "geloescht", true, None).await.is_err(), "\\Deleted is never set this way");
        let (_, raw) = read(&mut s, "INBOX", 1, true).await.unwrap();
        assert!(String::from_utf8_lossy(&raw).contains("Text 1"));
        assert!(s.folders["INBOX"].messages[&1].0.contains(&"\\Seen".to_string()));
        move_to(&mut s, &tree, "INBOX", &[1], "Archiv", None).await.unwrap();
        assert_eq!(s.uids("Archiv").len(), 1);
        assert!(move_to(&mut s, &tree, "INBOX", &[2], "Gibtsnicht", None).await.is_err());
        assert!(read(&mut s, "INBOX", 1, false).await.is_err(), "moved away");
        let f = save_draft(&mut s, &tree, b"Subject: E\r\n\r\nx", None).await.unwrap();
        assert_eq!(f, "Drafts");
        let first = s.uids("Drafts")[0];
        save_draft(&mut s, &tree, b"Subject: E2\r\n\r\nx", Some((first, None))).await.unwrap();
        assert_eq!(s.uids("Drafts").len(), 1, "the older draft is replaced");
        assert!(s.folders["Drafts"].messages.values().all(|(f, _)| f.contains(&"\\Draft".to_string())));
    }

    /// Without UIDPLUS ElageR never expunges: moving (no MOVE either) and
    /// replacing a draft only mark \Deleted, the marked ones disappear from
    /// the list, deleting for good is refused.
    #[tokio::test]
    async fn no_expunge_without_uidplus() {
        let (mut s, tree) = store();
        s.no_move = true;
        s.no_uidplus = true;
        let d = delete(&mut s, &tree, "INBOX", &[7], false, false, None).await.unwrap();
        assert_eq!(d.papierkorb.as_deref(), Some("Trash"));
        assert_eq!(s.uids("Trash").len(), 1, "copied into the trash");
        assert!(s.folders["INBOX"].messages[&7].0.iter().any(|f| f == "\\Deleted"), "only marked");
        move_to(&mut s, &tree, "INBOX", &[6], "Archiv", None).await.unwrap();
        assert_eq!(s.uids("Archiv").len(), 1);
        let p = list_page(&mut s, "INBOX", None, 50, None).await.unwrap();
        assert_eq!(p.nachrichten.iter().map(|m| m.uid).collect::<Vec<_>>(), [5, 4, 3, 2, 1], "marked ones hidden");
        save_draft(&mut s, &tree, b"Subject: E\r\n\r\nx", None).await.unwrap();
        let first = s.uids("Drafts")[0];
        save_draft(&mut s, &tree, b"Subject: E2\r\n\r\nx", Some((first, None))).await.unwrap();
        assert!(s.folders["Drafts"].messages[&first].0.iter().any(|f| f == "\\Deleted"));
        let e = delete(&mut s, &tree, "Trash", &[1], true, true, None).await.unwrap_err().to_string();
        assert!(e.contains("UIDPLUS"), "{e}");
        assert!(s.log.iter().all(|l| l != "EXPUNGE" && !l.starts_with("MOVE")), "{:?}", s.log);
        assert_eq!(s.uids("Trash").len(), 1, "nothing deleted for good");
    }

    /// A UIDVALIDITY other than the one the GUI listed with: 409, nothing changed.
    #[tokio::test]
    async fn stale_uidvalidity_is_refused() {
        let (mut s, tree) = store();
        let v = s.folders["INBOX"].uidvalidity;
        let e = set_flag(&mut s, "INBOX", &[1], "markiert", true, Some(v + 1)).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<crate::domain::DomainError>(), Some(crate::domain::DomainError::Conflict(_))), "{e}");
        assert!(e.to_string().contains("neu laden"));
        assert!(move_to(&mut s, &tree, "INBOX", &[1], "Archiv", Some(v + 1)).await.is_err());
        assert!(delete(&mut s, &tree, "INBOX", &[1], false, false, Some(v + 1)).await.is_err());
        assert_eq!(s.uids("INBOX").len(), 7);
        assert!(s.folders["INBOX"].messages[&1].0.is_empty());
        set_flag(&mut s, "INBOX", &[1], "markiert", true, Some(v)).await.unwrap();
        save_draft(&mut s, &tree, b"Subject: E\r\n\r\nx", None).await.unwrap();
        let dv = s.folders["Drafts"].uidvalidity;
        assert!(save_draft(&mut s, &tree, b"Subject: E2\r\n\r\nx", Some((1, Some(dv + 1)))).await.is_err());
        assert_eq!(s.uids("Drafts").len(), 1, "nothing stored on a stale draft");
    }
}
