// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the mail app needs from a mailbox, as a trait: the IMAP account
//! ([`super::imapstore::ImapStore`]) and, in the tests, an in-memory mailbox
//! ([`fake::FakeStore`]). All message addresses are UIDs of the selected
//! folder; folder names are the raw names of the server (modified UTF-7).

use anyhow::Result;
use serde::Serialize;
use std::future::Future;

/// The role of a folder (RFC 6154 special-use, or INBOX).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Special {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
    All,
    Flagged,
}

/// One folder as listed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FolderInfo {
    /// the name on the server (modified UTF-7), used in every request
    pub name: String,
    pub delimiter: Option<String>,
    pub special: Option<Special>,
    /// `\Noselect`: only a node of the tree, holds no messages
    pub noselect: bool,
    pub total: Option<u32>,
    pub unseen: Option<u32>,
}

/// A selected folder.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Selected {
    pub uidvalidity: u32,
    pub exists: u32,
}

/// The header of one message (for the list), with its flags.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderItem {
    pub uid: u32,
    /// IMAP flags as sent (`\Seen`, `\Flagged`, `$Forwarded` …)
    pub flags: Vec<String>,
    pub size: u32,
    /// the raw header block (RFC 5322)
    pub header: Vec<u8>,
}

/// What the server can do beyond IMAP4rev1 (CAPABILITY).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// MOVE (RFC 6851)
    pub mv: bool,
    /// UIDPLUS (RFC 4315): UID EXPUNGE removes exactly the given messages;
    /// without it ElagER never expunges (EXPUNGE would remove every
    /// message marked `\Deleted` in the folder, also other clients' ones).
    pub uidplus: bool,
    /// CREATE-SPECIAL-USE (RFC 6154): CREATE … (USE (\Drafts)) marks the new folder
    pub create_special_use: bool,
}

/// The operations of a mailbox. Every message operation works on the folder
/// chosen last by [`MailStore::select`].
pub trait MailStore: Send {
    /// All folders, with message and unseen counts where the server gives them.
    fn folders(&mut self) -> impl Future<Output = Result<Vec<FolderInfo>>> + Send;
    /// Opens `folder` (read-write when `write`).
    fn select(&mut self, folder: &str, write: bool) -> impl Future<Output = Result<Selected>> + Send;
    /// UIDs matching the IMAP search criteria `criteria` (built by the caller,
    /// e.g. `ALL` or `UID 1:99 FROM "x"`).
    fn search(&mut self, criteria: &str) -> impl Future<Output = Result<Vec<u32>>> + Send;
    /// Header, flags and size of the given messages (missing ones are skipped).
    fn fetch_headers(&mut self, uids: &[u32]) -> impl Future<Output = Result<Vec<HeaderItem>>> + Send;
    /// The whole message (without setting `\Seen`); None if it is gone.
    fn fetch_message(&mut self, uid: u32) -> impl Future<Output = Result<Option<Vec<u8>>>> + Send;
    /// Adds (`add`) or removes the flags (`\Seen`, `\Flagged` …, space separated).
    fn store_flags(&mut self, uids: &[u32], add: bool, flags: &str) -> impl Future<Output = Result<()>> + Send;
    /// The capabilities of the server.
    fn caps(&self) -> Caps;
    /// Moves the messages into `target` (UID MOVE; only with [`Caps::mv`]).
    fn move_to(&mut self, uids: &[u32], target: &str) -> impl Future<Output = Result<()>> + Send;
    /// Copies the messages into `target` (UID COPY).
    fn copy_to(&mut self, uids: &[u32], target: &str) -> impl Future<Output = Result<()>> + Send;
    /// Removes exactly these messages, which must carry `\Deleted` (UID
    /// EXPUNGE; only with [`Caps::uidplus`], refused otherwise).
    fn expunge(&mut self, uids: &[u32]) -> impl Future<Output = Result<()>> + Send;
    /// Puts `message` into `folder` with `flags` (e.g. `(\Seen \Draft)`).
    fn append(&mut self, folder: &str, flags: &str, message: &[u8]) -> impl Future<Output = Result<()>> + Send;
    /// Creates `folder` (CREATE, with the special-use attribute `special_use`
    /// such as `\Drafts` when given) and subscribes it (a refused SUBSCRIBE
    /// is only logged).
    fn create(&mut self, folder: &str, special_use: Option<&str>) -> impl Future<Output = Result<()>> + Send;
}

/// An in-memory mailbox for the tests.
#[cfg(test)]
pub mod fake {
    use super::*;
    use anyhow::{anyhow, bail};
    use std::collections::BTreeMap;

    #[derive(Debug, Clone, Default)]
    pub struct Folder {
        pub special: Option<Special>,
        pub noselect: bool,
        pub uidvalidity: u32,
        pub next_uid: u32,
        /// uid → (flags, raw message)
        pub messages: BTreeMap<u32, (Vec<String>, Vec<u8>)>,
    }

    #[derive(Debug, Default)]
    pub struct FakeStore {
        pub folders: BTreeMap<String, Folder>,
        pub selected: Option<String>,
        /// commands seen (for assertions)
        pub log: Vec<String>,
        /// the server lacks MOVE / UIDPLUS
        pub no_move: bool,
        pub no_uidplus: bool,
        /// the server sets special-use attributes on CREATE
        pub create_special_use: bool,
        /// CREATE is refused
        pub no_create: bool,
        /// the hierarchy delimiter listed (None: `/`)
        pub delimiter: Option<&'static str>,
    }

    impl FakeStore {
        pub fn new(names: &[(&str, Option<Special>)]) -> FakeStore {
            let mut s = FakeStore::default();
            for (i, (n, sp)) in names.iter().enumerate() {
                s.folders.insert(n.to_string(), Folder { special: *sp, uidvalidity: 100 + i as u32, next_uid: 1, ..Default::default() });
            }
            s
        }

        pub fn put(&mut self, folder: &str, flags: &[&str], raw: &str) -> u32 {
            let f = self.folders.get_mut(folder).expect("folder");
            let uid = f.next_uid;
            f.next_uid += 1;
            f.messages.insert(uid, (flags.iter().map(|x| x.to_string()).collect(), raw.as_bytes().to_vec()));
            uid
        }

        fn cur(&mut self) -> Result<&mut Folder> {
            let name = self.selected.clone().ok_or_else(|| anyhow!("kein Ordner gewählt"))?;
            self.folders.get_mut(&name).ok_or_else(|| anyhow!("Ordner {name} fehlt"))
        }

        pub fn uids(&self, folder: &str) -> Vec<u32> {
            self.folders[folder].messages.keys().copied().collect()
        }
    }

    /// The few search criteria the app builds: `ALL`, `UID a:b`, and one
    /// `FROM`/`SUBJECT`/`BODY`/`TEXT` "…" (case-insensitive substring).
    fn matches(criteria: &str, uid: u32, flags: &[String], raw: &str) -> bool {
        let mut ok = true;
        let mut rest = criteria.trim();
        while !rest.is_empty() {
            let (word, tail) = rest.split_once(' ').unwrap_or((rest, ""));
            match word.to_ascii_uppercase().as_str() {
                "ALL" | "CHARSET" | "UTF-8" => rest = tail.trim_start(),
                // dates are not checked: every message of the double is recent
                "SINCE" | "BEFORE" | "ON" => {
                    rest = tail.split_once(' ').map(|(_, t)| t).unwrap_or("").trim_start();
                }
                "UNDELETED" => {
                    ok &= !flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted"));
                    rest = tail.trim_start();
                }
                "UID" => {
                    let (range, t) = tail.split_once(' ').unwrap_or((tail, ""));
                    let (a, b) = range.split_once(':').unwrap_or((range, range));
                    let a: u32 = a.parse().unwrap_or(1);
                    let b: u32 = if b == "*" { u32::MAX } else { b.parse().unwrap_or(u32::MAX) };
                    ok &= (a.min(b)..=a.max(b)).contains(&uid);
                    rest = t.trim_start();
                }
                key @ ("FROM" | "SUBJECT" | "BODY" | "TEXT") => {
                    let t = tail.trim_start().strip_prefix('"').unwrap_or(tail);
                    let end = t.find('"').unwrap_or(t.len());
                    let needle = t[..end].replace("\\\"", "\"").to_lowercase();
                    let lower = raw.to_lowercase();
                    let (head, body) = lower.split_once("\r\n\r\n").unwrap_or((&lower, ""));
                    let line = |h: &str| head.lines().find(|l| l.starts_with(&format!("{h}:"))).unwrap_or("").to_string();
                    ok &= match key {
                        "FROM" => line("from").contains(&needle),
                        "SUBJECT" => line("subject").contains(&needle),
                        "BODY" => body.contains(&needle),
                        _ => lower.contains(&needle),
                    };
                    rest = t.get(end + 1..).unwrap_or("").trim_start();
                }
                _ => return false,
            }
        }
        ok
    }

    impl MailStore for FakeStore {
        async fn folders(&mut self) -> Result<Vec<FolderInfo>> {
            self.log.push("LIST".into());
            Ok(self
                .folders
                .iter()
                .map(|(n, f)| FolderInfo {
                    name: n.clone(),
                    delimiter: Some(self.delimiter.unwrap_or("/").into()),
                    special: f.special,
                    noselect: f.noselect,
                    total: Some(f.messages.len() as u32),
                    unseen: Some(f.messages.values().filter(|(fl, _)| !fl.iter().any(|x| x == "\\Seen")).count() as u32),
                })
                .collect())
        }
        async fn select(&mut self, folder: &str, write: bool) -> Result<Selected> {
            self.log.push(format!("{} {folder}", if write { "SELECT" } else { "EXAMINE" }));
            let f = self.folders.get(folder).ok_or_else(|| anyhow!("NO Ordner {folder} gibt es nicht"))?;
            if f.noselect {
                bail!("NO {folder} ist nicht wählbar");
            }
            self.selected = Some(folder.to_string());
            Ok(Selected { uidvalidity: f.uidvalidity, exists: f.messages.len() as u32 })
        }
        async fn search(&mut self, criteria: &str) -> Result<Vec<u32>> {
            self.log.push(format!("SEARCH {criteria}"));
            let f = self.cur()?;
            Ok(f.messages.iter().filter(|(u, (fl, raw))| matches(criteria, **u, fl, &String::from_utf8_lossy(raw))).map(|(u, _)| *u).collect())
        }
        async fn fetch_headers(&mut self, uids: &[u32]) -> Result<Vec<HeaderItem>> {
            self.log.push(format!("FETCH {}", uids.len()));
            let f = self.cur()?;
            Ok(uids
                .iter()
                .filter_map(|u| {
                    let (flags, raw) = f.messages.get(u)?;
                    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4).unwrap_or(raw.len());
                    Some(HeaderItem { uid: *u, flags: flags.clone(), size: raw.len() as u32, header: raw[..end].to_vec() })
                })
                .collect())
        }
        async fn fetch_message(&mut self, uid: u32) -> Result<Option<Vec<u8>>> {
            Ok(self.cur()?.messages.get(&uid).map(|(_, r)| r.clone()))
        }
        async fn store_flags(&mut self, uids: &[u32], add: bool, flags: &str) -> Result<()> {
            self.log.push(format!("STORE {}{flags}", if add { "+" } else { "-" }));
            let f = self.cur()?;
            for u in uids {
                if let Some((fl, _)) = f.messages.get_mut(u) {
                    for x in flags.split_whitespace() {
                        fl.retain(|y| !y.eq_ignore_ascii_case(x));
                        if add {
                            fl.push(x.to_string());
                        }
                    }
                }
            }
            Ok(())
        }
        fn caps(&self) -> Caps {
            Caps { mv: !self.no_move, uidplus: !self.no_uidplus, create_special_use: self.create_special_use }
        }
        async fn copy_to(&mut self, uids: &[u32], target: &str) -> Result<()> {
            self.log.push(format!("COPY {target}"));
            let copies: Vec<_> = {
                let f = self.cur()?;
                uids.iter().filter_map(|u| f.messages.get(u).cloned()).collect()
            };
            let t = self.folders.get_mut(target).ok_or_else(|| anyhow!("NO [TRYCREATE] {target} fehlt"))?;
            for (mut fl, raw) in copies {
                fl.retain(|x| !x.eq_ignore_ascii_case("\\Deleted"));
                t.messages.insert(t.next_uid, (fl, raw));
                t.next_uid += 1;
            }
            Ok(())
        }
        async fn move_to(&mut self, uids: &[u32], target: &str) -> Result<()> {
            self.log.push(format!("MOVE {target}"));
            if self.no_move {
                bail!("BAD MOVE nicht unterstützt");
            }
            if !self.folders.contains_key(target) {
                bail!("NO [TRYCREATE] {target} fehlt");
            }
            let mut moved = Vec::new();
            {
                let f = self.cur()?;
                for u in uids {
                    if let Some(m) = f.messages.remove(u) {
                        moved.push(m);
                    }
                }
            }
            let t = self.folders.get_mut(target).unwrap();
            for m in moved {
                t.messages.insert(t.next_uid, m);
                t.next_uid += 1;
            }
            Ok(())
        }
        async fn expunge(&mut self, uids: &[u32]) -> Result<()> {
            self.log.push("EXPUNGE".into());
            if self.no_uidplus {
                bail!("BAD UID EXPUNGE nicht unterstützt");
            }
            let f = self.cur()?;
            for u in uids {
                if f.messages.get(u).is_some_and(|(fl, _)| fl.iter().any(|x| x.eq_ignore_ascii_case("\\Deleted"))) {
                    f.messages.remove(u);
                }
            }
            Ok(())
        }
        async fn append(&mut self, folder: &str, flags: &str, message: &[u8]) -> Result<()> {
            self.log.push(format!("APPEND {folder} {flags}"));
            let f = self.folders.get_mut(folder).ok_or_else(|| anyhow!("NO [TRYCREATE] {folder} fehlt"))?;
            let fl = flags.trim_matches(['(', ')']).split_whitespace().map(String::from).collect();
            f.messages.insert(f.next_uid, (fl, message.to_vec()));
            f.next_uid += 1;
            Ok(())
        }
        async fn create(&mut self, folder: &str, special_use: Option<&str>) -> Result<()> {
            self.log.push(match special_use {
                Some(u) => format!("CREATE {folder} (USE ({u}))"),
                None => format!("CREATE {folder}"),
            });
            if self.no_create {
                bail!("NO [NOPERM] Ordner anlegen nicht erlaubt");
            }
            if self.folders.contains_key(folder) {
                bail!("NO [ALREADYEXISTS] {folder} gibt es schon");
            }
            let special = match special_use {
                Some("\\Drafts") => Some(Special::Drafts),
                Some("\\Trash") => Some(Special::Trash),
                Some("\\Sent") => Some(Special::Sent),
                _ => None,
            };
            let uidvalidity = 500 + self.folders.len() as u32;
            self.folders.insert(folder.to_string(), Folder { special, uidvalidity, next_uid: 1, ..Default::default() });
            self.log.push(format!("SUBSCRIBE {folder}"));
            Ok(())
        }
    }
}
