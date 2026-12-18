// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Writing mail: the form prefilled for reply, reply all and forward
//! ([`template`]), and the MIME message of a new mail or a draft ([`build`])
//! with Cc, Bcc, attachments and the reply headers In-Reply-To/References.

use super::parse::{self, Person};
use anyhow::{anyhow, bail, Result};
use lettre::message::header::ContentType;
use lettre::message::{Attachment as LAttachment, Mailbox, MultiPart, SinglePart};
use lettre::Message;
use mail_parser::MessageParser;
use serde::Serialize;

/// Most recipients of one mail (To, Cc and Bcc together).
pub const MAX_RECIPIENTS: usize = 50;

/// Most Message-IDs kept in References (the oldest and the newest ones).
const MAX_REFERENCES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Reply,
    ReplyAll,
    Forward,
}

impl Kind {
    pub fn parse(s: &str) -> Result<Kind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "antwort" | "reply" | "antworten" => Ok(Kind::Reply),
            "allen" | "reply-all" | "replyall" | "antwort-allen" => Ok(Kind::ReplyAll),
            "weiterleiten" | "forward" | "weiterleitung" => Ok(Kind::Forward),
            o => bail!("Unbekannte Art „{o}“: antwort, allen oder weiterleiten"),
        }
    }
}

/// The compose form as prefilled.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Template {
    pub an: String,
    pub cc: String,
    pub betreff: String,
    pub text: String,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
}

/// In-Reply-To and References of a reply to `raw`: its Message-ID, and its
/// References (else its In-Reply-To) followed by its Message-ID.
pub fn reply_headers(raw: &[u8]) -> (Option<String>, Vec<String>) {
    let Some(m) = MessageParser::default().parse_headers(raw) else { return (None, Vec::new()) };
    let ids = |v: &mail_parser::HeaderValue<'_>| -> Vec<String> {
        match v {
            mail_parser::HeaderValue::Text(t) => vec![t.to_string()],
            mail_parser::HeaderValue::TextList(l) => l.iter().map(|s| s.to_string()).collect(),
            _ => Vec::new(),
        }
    };
    let clean = |s: &str| format!("<{}>", s.trim().trim_start_matches('<').trim_end_matches('>'));
    let own = m.message_id().map(clean);
    let mut refs: Vec<String> = ids(m.references()).iter().map(|s| clean(s)).collect();
    if refs.is_empty() {
        refs = ids(m.in_reply_to()).iter().map(|s| clean(s)).collect();
    }
    if let Some(o) = &own {
        refs.retain(|r| r != o);
        refs.push(o.clone());
    }
    refs.dedup();
    if refs.len() > MAX_REFERENCES {
        // keep the thread's first message and the newest ones
        let first = refs[0].clone();
        let tail = refs.split_off(refs.len() - (MAX_REFERENCES - 1));
        refs = std::iter::once(first).chain(tail).collect();
    }
    (own, refs)
}

/// `subject` with the prefix of `kind` (none twice).
pub fn subject_for(subject: &str, kind: Kind) -> String {
    let s = subject.trim();
    let lower = s.to_lowercase();
    let (prefix, known): (&str, &[&str]) = match kind {
        Kind::Forward => ("WG: ", &["wg:", "fwd:", "fw:", "wtr:"]),
        _ => ("AW: ", &["aw:", "re:", "antw:"]),
    };
    if known.iter().any(|k| lower.starts_with(k)) {
        s.to_string()
    } else {
        format!("{prefix}{s}")
    }
}

fn date_text(rfc3339: Option<&str>) -> String {
    rfc3339
        .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
        .map(|d| d.format("%d.%m.%Y um %H:%M").to_string())
        .unwrap_or_else(|| "unbekanntem Datum".into())
}

fn join(p: &[Person]) -> String {
    p.iter().map(Person::display).collect::<Vec<_>>().join(", ")
}

/// The form for answering or forwarding `raw`; `own`: the addresses of the
/// sending account (left out of "reply all").
pub fn template(raw: &[u8], kind: Kind, own: &[String]) -> Option<Template> {
    let v = parse::view(raw, false)?;
    let (in_reply_to, references) = reply_headers(raw);
    let body = v.text.clone().unwrap_or_default().replace("\r\n", "\n");
    let from = join(&v.von);
    let mut t = Template { betreff: subject_for(&v.betreff, kind), ..Default::default() };
    match kind {
        Kind::Forward => {
            let mut head = format!("\n\n-------- Weitergeleitete Nachricht --------\nBetreff: {}\nDatum: {}\nVon: {from}\nAn: {}\n", v.betreff, date_text(v.datum.as_deref()), join(&v.an));
            if !v.cc.is_empty() {
                head.push_str(&format!("Cc: {}\n", join(&v.cc)));
            }
            t.text = format!("{head}\n{body}");
        }
        _ => {
            let target = if v.antwort_an.is_empty() { &v.von } else { &v.antwort_an };
            let is_own = |e: &str| own.iter().any(|o| o.eq_ignore_ascii_case(e));
            let mut to: Vec<Person> = target.clone();
            // an answer to one's own sent mail goes to its recipients again
            if !to.is_empty() && to.iter().all(|p| is_own(&p.email)) {
                to = v.an.clone();
            }
            t.an = join(&to);
            if kind == Kind::ReplyAll {
                let mut cc: Vec<Person> = Vec::new();
                for p in v.an.iter().chain(v.cc.iter()) {
                    if is_own(&p.email) || to.iter().any(|x| x.email.eq_ignore_ascii_case(&p.email)) || cc.iter().any(|x| x.email.eq_ignore_ascii_case(&p.email)) {
                        continue;
                    }
                    cc.push(p.clone());
                }
                t.cc = join(&cc);
            }
            let quoted: String = body.lines().map(|l| if l.starts_with('>') { format!(">{l}\n") } else { format!("> {l}\n") }).collect();
            t.text = format!("\n\nAm {} schrieb {}:\n{quoted}", date_text(v.datum.as_deref()), if from.is_empty() { "unbekannt".into() } else { from });
            t.in_reply_to = in_reply_to;
            t.references = references;
        }
    }
    Some(t)
}

/// A new mail or a draft.
#[derive(Debug, Clone, Default)]
pub struct Outgoing {
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    pub subject: String,
    pub text: String,
    pub attachments: Vec<crate::mail::Attachment>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
}

/// A Message-ID as given by a client: `<…@…>` without spaces or control characters.
pub fn check_message_id(s: &str) -> Result<String> {
    let t = s.trim();
    let inner = t.trim_start_matches('<').trim_end_matches('>');
    if inner.is_empty() || inner.len() > 250 || !inner.contains('@') || inner.chars().any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>') {
        bail!("Ungültige Message-ID „{t}“");
    }
    Ok(format!("<{inner}>"))
}

/// Builds the message from `sender`; `draft`: no recipient needed, Bcc kept
/// in the header (so the draft remembers it). Returns it with its Message-ID.
pub fn build(sender: &Mailbox, o: &Outgoing, draft: bool) -> Result<(Message, String)> {
    let n = o.to.len() + o.cc.len() + o.bcc.len();
    if n == 0 && !draft {
        bail!("Kein Empfänger angegeben");
    }
    if n > MAX_RECIPIENTS {
        bail!("Zu viele Empfänger (höchstens {MAX_RECIPIENTS})");
    }
    if o.subject.contains(['\r', '\n']) {
        bail!("Der Betreff darf keinen Zeilenumbruch enthalten");
    }
    let size: usize = o.attachments.iter().map(|a| a.bytes.len()).sum();
    if size > crate::mail::MAX_SIZE {
        bail!("Anhänge zu groß ({} MB, höchstens {} MB)", size / 1_048_576, crate::mail::MAX_SIZE / 1_048_576);
    }
    let message_id = format!("<{}@{}>", uuid::Uuid::new_v4().simple(), sender.email.domain());
    let mut b = Message::builder().from(sender.clone()).subject(o.subject.trim()).message_id(Some(message_id.clone())).date_now();
    for m in &o.to {
        b = b.to(m.clone());
    }
    for m in &o.cc {
        b = b.cc(m.clone());
    }
    for m in &o.bcc {
        b = b.bcc(m.clone());
    }
    if draft {
        b = b.keep_bcc();
    }
    if let Some(r) = &o.in_reply_to {
        b = b.in_reply_to(check_message_id(r)?);
    }
    if !o.references.is_empty() {
        let refs = o.references.iter().map(|r| check_message_id(r)).collect::<Result<Vec<_>>>()?;
        b = b.references(refs.join(" "));
    }
    let text = o.text.replace("\r\n", "\n").replace('\n', "\r\n");
    let message = if o.attachments.is_empty() {
        b.singlepart(SinglePart::plain(text))
    } else {
        let mut parts = MultiPart::mixed().singlepart(SinglePart::plain(text));
        for a in &o.attachments {
            let ct = ContentType::parse(&a.content_type).map_err(|_| anyhow!("Unbekannter Inhaltstyp {}", a.content_type))?;
            parts = parts.singlepart(LAttachment::new(parse::safe_filename(&a.name)).body(a.bytes.clone(), ct));
        }
        b.multipart(parts)
    };
    let message = match message {
        Ok(m) => m,
        // a draft without any recipient: lettre wants an envelope, the draft is addressed to its sender
        Err(lettre::error::Error::MissingTo) if draft => return build(sender, &Outgoing { to: vec![sender.clone()], ..o.clone() }, true).map(|(m, id)| (strip_to(m), id)),
        Err(e) => bail!("E-Mail nicht erstellbar: {e}"),
    };
    Ok((message, message_id))
}

/// A draft built with its sender as placeholder recipient keeps no To header.
fn strip_to(mut m: Message) -> Message {
    m.headers_mut().remove::<lettre::message::header::To>();
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIG: &str = "From: Anna <anna@example.com>\r\n\
To: werkstatt@example.org, bob@example.com\r\n\
Cc: Carl <carl@example.com>, werkstatt@example.org\r\n\
Subject: Platine Rev B\r\n\
Date: Fri, 18 Dec 2026 10:00:00 +0100\r\n\
Message-ID: <m2@example.com>\r\n\
In-Reply-To: <m1@example.org>\r\n\
References: <m0@example.org> <m1@example.org>\r\n\
\r\n\
Hallo,\r\n\
> alt\r\n\
geht das?\r\n";

    #[test]
    fn reply_headers_follow_the_thread() {
        let (irt, refs) = reply_headers(ORIG.as_bytes());
        assert_eq!(irt.as_deref(), Some("<m2@example.com>"));
        assert_eq!(refs, ["<m0@example.org>", "<m1@example.org>", "<m2@example.com>"]);
        // only In-Reply-To: it starts the References
        let (_, refs) = reply_headers(b"Message-ID: <b@x>\r\nIn-Reply-To: <a@x>\r\n\r\n");
        assert_eq!(refs, ["<a@x>", "<b@x>"]);
        let (irt, refs) = reply_headers(b"Subject: ohne\r\n\r\n");
        assert!(irt.is_none() && refs.is_empty());
    }

    #[test]
    fn reply_and_reply_all() {
        let own = vec!["werkstatt@example.org".to_string()];
        let t = template(ORIG.as_bytes(), Kind::Reply, &own).unwrap();
        assert_eq!(t.an, "Anna <anna@example.com>");
        assert_eq!(t.cc, "");
        assert_eq!(t.betreff, "AW: Platine Rev B");
        assert!(t.text.contains("Am 18.12.2026 um 10:00 schrieb Anna <anna@example.com>:\n> Hallo,\n>> alt\n> geht das?"), "{}", t.text);
        assert_eq!(t.in_reply_to.as_deref(), Some("<m2@example.com>"));
        let t = template(ORIG.as_bytes(), Kind::ReplyAll, &own).unwrap();
        assert_eq!(t.cc, "bob@example.com, Carl <carl@example.com>", "own address left out");
        let t = template(ORIG.as_bytes(), Kind::Forward, &own).unwrap();
        assert_eq!((t.betreff.as_str(), t.an.as_str(), t.in_reply_to.is_none()), ("WG: Platine Rev B", "", true));
        assert!(t.text.contains("Weitergeleitete Nachricht") && t.text.contains("Von: Anna <anna@example.com>"), "{}", t.text);
        assert_eq!(subject_for("Re: x", Kind::Reply), "Re: x");
        assert_eq!(subject_for("AW: x", Kind::ReplyAll), "AW: x");
        assert_eq!(subject_for("Fwd: x", Kind::Forward), "Fwd: x");
    }

    #[test]
    fn built_reply_carries_the_headers() {
        let sender: Mailbox = "Werkstatt <werkstatt@example.org>".parse().unwrap();
        let (irt, refs) = reply_headers(ORIG.as_bytes());
        let o = Outgoing {
            to: vec!["anna@example.com".parse().unwrap()],
            cc: vec!["carl@example.com".parse().unwrap()],
            bcc: vec!["geheim@example.org".parse().unwrap()],
            subject: "AW: Platine Rev B".into(),
            text: "Ja.\nGruß".into(),
            in_reply_to: irt,
            references: refs,
            ..Default::default()
        };
        let (m, id) = build(&sender, &o, false).unwrap();
        let s = String::from_utf8(m.formatted()).unwrap();
        assert!(s.contains("In-Reply-To: <m2@example.com>"), "{s}");
        assert!(s.contains("References: <m0@example.org> <m1@example.org> <m2@example.com>"), "{s}");
        assert!(s.contains("Cc: carl@example.com"), "{s}");
        assert!(!s.contains("geheim@example.org"), "Bcc never in the header: {s}");
        assert!(s.contains(&format!("Message-ID: {id}")) && id.ends_with("@example.org>"), "{s}");
        assert_eq!(m.envelope().to().len(), 3);
        // a draft keeps the Bcc and needs no recipient
        let (d, _) = build(&sender, &o, true).unwrap();
        assert!(String::from_utf8(d.formatted()).unwrap().contains("geheim@example.org"));
        let (d, _) = build(&sender, &Outgoing { subject: "Entwurf".into(), ..Default::default() }, true).unwrap();
        assert!(!String::from_utf8(d.formatted()).unwrap().contains("\r\nTo:"));
        assert!(build(&sender, &Outgoing::default(), false).is_err());
        assert!(build(&sender, &Outgoing { in_reply_to: Some("<a b@x>".into()), to: o.to.clone(), ..Default::default() }, false).is_err());
        assert!(build(&sender, &Outgoing { subject: "a\r\nBcc: x@y".into(), to: o.to.clone(), ..Default::default() }, false).is_err());
    }
}
