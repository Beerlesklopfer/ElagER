// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reading messages: header lines of the list, the full view of one message
//! (text, sanitised HTML, attachments), attachment file names.
//!
//! HTML of a mail never reaches the browser as sent: [`sanitize_html`] keeps
//! formatting tags only (no scripts, forms, frames, objects, event handlers,
//! style blocks or links to style sheets), turns `cid:` pictures into `data:`
//! URLs from the message itself and drops remote pictures unless the user
//! asked for them. The page it returns carries its own Content-Security-Policy
//! and is shown in a sandboxed iframe without scripts.

use super::store::HeaderItem;
use mail_parser::{Address, MessageParser, MimeHeaders, PartType};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// A name and an address.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Person {
    pub name: Option<String>,
    pub email: String,
}

impl Person {
    /// `Name <address>` (or the address), for headers and the compose form.
    pub fn display(&self) -> String {
        match self.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) if n.contains([',', ';', '"', '<', '>', '@', '(', ')']) => format!("\"{}\" <{}>", n.replace(['"', '\\'], ""), self.email),
            Some(n) => format!("{n} <{}>", self.email),
            None => self.email.clone(),
        }
    }
}

/// One row of the message list.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct ListItem {
    pub uid: u32,
    /// RFC 3339; None without a Date header
    pub datum: Option<String>,
    pub von: Option<Person>,
    pub an: Vec<Person>,
    pub betreff: String,
    pub message_id: Option<String>,
    pub gelesen: bool,
    pub markiert: bool,
    pub beantwortet: bool,
    pub weitergeleitet: bool,
    pub entwurf: bool,
    /// probably with attachments (multipart/mixed or a Content-Disposition attachment)
    pub anhang: bool,
    pub groesse: u32,
}

fn persons(a: Option<&Address<'_>>) -> Vec<Person> {
    a.map(|a| {
        a.iter()
            .filter_map(|x| {
                let email = x.address.as_deref()?.trim().to_string();
                (!email.is_empty()).then(|| Person { name: x.name.as_deref().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()), email })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The Message-ID with angle brackets.
fn angle(id: &str) -> String {
    let t = id.trim().trim_start_matches('<').trim_end_matches('>');
    format!("<{t}>")
}

/// A list row from the header of a message.
pub fn list_item(h: &HeaderItem) -> ListItem {
    let has = |f: &str| h.flags.iter().any(|x| x.eq_ignore_ascii_case(f));
    let mut item = ListItem {
        uid: h.uid,
        gelesen: has("\\Seen"),
        markiert: has("\\Flagged"),
        beantwortet: has("\\Answered"),
        weitergeleitet: has("$Forwarded"),
        entwurf: has("\\Draft"),
        groesse: h.size,
        ..Default::default()
    };
    if let Some(m) = MessageParser::default().parse_headers(&h.header) {
        item.datum = m.date().map(|d| d.to_rfc3339());
        item.von = persons(m.from()).into_iter().next();
        item.an = persons(m.to());
        item.betreff = m.subject().unwrap_or_default().trim().to_string();
        item.message_id = m.message_id().map(angle);
        item.anhang = m.content_type().is_some_and(|c| c.ctype().eq_ignore_ascii_case("multipart") && c.subtype().is_some_and(|s| s.eq_ignore_ascii_case("mixed")));
    }
    item
}

/// An attachment as listed.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AttachmentInfo {
    /// position among the message's attachments (download, datasheet)
    pub index: usize,
    pub name: String,
    pub mime: String,
    pub groesse: usize,
    /// shown inside the HTML (cid:) rather than as a file
    pub inline: bool,
}

/// One message as the preview shows it.
#[derive(Debug, Clone, Serialize, Default)]
pub struct MessageView {
    pub betreff: String,
    pub von: Vec<Person>,
    pub an: Vec<Person>,
    pub cc: Vec<Person>,
    /// only in drafts and sent mail kept with it
    pub bcc: Vec<Person>,
    pub antwort_an: Vec<Person>,
    pub datum: Option<String>,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// the plain text (from the HTML when there is no text part)
    pub text: Option<String>,
    /// the sanitised HTML page (own CSP), None for plain-text mail
    pub html: Option<String>,
    /// remote pictures left out (button "Bilder laden")
    pub bilder_blockiert: usize,
    pub anhaenge: Vec<AttachmentInfo>,
}

/// Most bytes of `cid:` pictures put into one page as `data:` URLs.
const MAX_INLINE_BYTES: usize = 10 * 1024 * 1024;

fn mime_of(p: &mail_parser::MessagePart<'_>) -> String {
    match p.content_type() {
        Some(c) => format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")).to_ascii_lowercase(),
        None => match &p.body {
            PartType::Text(_) => "text/plain".into(),
            PartType::Html(_) => "text/html".into(),
            PartType::Message(_) => "message/rfc822".into(),
            _ => "application/octet-stream".into(),
        },
    }
}

fn attachment_label(p: &mail_parser::MessagePart<'_>, index: usize, mime: &str) -> String {
    let given = p.attachment_name().map(str::to_string).or_else(|| match &p.body {
        PartType::Message(m) => m.subject().map(|s| format!("{s}.eml")),
        _ => None,
    });
    let fallback = match mime {
        "message/rfc822" => format!("nachricht-{}.eml", index + 1),
        m if m.starts_with("image/") => format!("bild-{}.{}", index + 1, m.trim_start_matches("image/").split(['+', ';']).next().unwrap_or("bin")),
        _ => format!("anhang-{}", index + 1),
    };
    safe_filename(given.as_deref().unwrap_or(&fallback))
}

/// The content of attachment `index` of `raw`: (file name, mime, bytes).
pub fn attachment(raw: &[u8], index: usize) -> Option<(String, String, Vec<u8>)> {
    let m = MessageParser::default().parse(raw)?;
    let p = m.attachments().nth(index)?;
    let mime = mime_of(p);
    let bytes = match &p.body {
        // a forwarded message: its raw bytes as sent
        PartType::Message(inner) => inner.raw_message().to_vec(),
        _ => p.contents().to_vec(),
    };
    Some((attachment_label(p, index, &mime), mime, bytes))
}

/// The full view of a message; `images`: remote pictures allowed.
pub fn view(raw: &[u8], images: bool) -> Option<MessageView> {
    let m = MessageParser::default().parse(raw)?;
    let mut v = MessageView {
        betreff: m.subject().unwrap_or_default().trim().to_string(),
        von: persons(m.from()),
        an: persons(m.to()),
        cc: persons(m.cc()),
        bcc: persons(m.bcc()),
        antwort_an: persons(m.reply_to()),
        datum: m.date().map(|d| d.to_rfc3339()),
        message_id: m.message_id().map(angle),
        in_reply_to: m.in_reply_to().as_text_list().and_then(|l| l.first().map(|s| angle(s))).or_else(|| m.in_reply_to().as_text().map(angle)),
        references: super::compose::reply_headers(raw).1.into_iter().filter(|r| Some(r) != m.message_id().map(angle).as_ref()).collect(),
        text: m.body_text(0).map(|t| t.into_owned()),
        ..Default::default()
    };
    // cid: pictures of the message as data: URLs
    let mut cids: HashMap<String, String> = HashMap::new();
    let mut inline_bytes = 0usize;
    let mut cid_names = Vec::new();
    for (i, p) in m.attachments().enumerate() {
        let mime = mime_of(p);
        let cid = p.content_id().map(|c| c.trim().trim_start_matches('<').trim_end_matches('>').to_string());
        let bytes = p.contents();
        if let Some(c) = &cid {
            if mime.starts_with("image/") && !mime.contains("svg") && inline_bytes + bytes.len() <= MAX_INLINE_BYTES {
                use base64::Engine;
                inline_bytes += bytes.len();
                cids.insert(c.to_ascii_lowercase(), format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)));
                cid_names.push((i, c.clone()));
            }
        }
        v.anhaenge.push(AttachmentInfo { index: i, name: attachment_label(p, i, &mime), mime, groesse: bytes.len(), inline: false });
    }
    if let Some(html) = m.body_html(0) {
        // only a real HTML part: mail-parser renders text-only mail as HTML too
        if m.html_bodies().any(|p| matches!(p.body, PartType::Html(_))) {
            let (page, blocked, used) = sanitize_html(&html, images, cids);
            v.html = Some(page);
            v.bilder_blockiert = blocked;
            for (i, c) in cid_names {
                if used.iter().any(|u| u.eq_ignore_ascii_case(&c)) {
                    if let Some(a) = v.anhaenge.iter_mut().find(|a| a.index == i) {
                        a.inline = true;
                    }
                }
            }
        }
    }
    Some(v)
}

/// The sanitised page of `html`: (page, remote pictures blocked, cids used).
/// `cids`: content id (lower case, without `<>`) → `data:` URL.
pub fn sanitize_html(html: &str, images: bool, cids: HashMap<String, String>) -> (String, usize, Vec<String>) {
    let blocked = Arc::new(AtomicUsize::new(0));
    let used = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let (b2, u2) = (blocked.clone(), used.clone());
    let cids = Arc::new(cids);
    let body = ammonia::Builder::default()
        .add_tags(["font", "center", "big", "address"])
        .add_generic_attributes(["style", "align", "valign", "width", "height", "bgcolor", "dir"])
        .add_tag_attributes("font", ["color", "face", "size"])
        .add_tag_attributes("table", ["border", "cellpadding", "cellspacing", "width"])
        .add_tag_attributes("td", ["nowrap"])
        .url_schemes(["http", "https", "mailto", "cid", "data"].into_iter().collect())
        .url_relative(ammonia::UrlRelative::Deny)
        .link_rel(Some("noopener noreferrer"))
        .set_tag_attribute_value("a", "target", "_blank")
        .strip_comments(true)
        .attribute_filter(move |el, attr, value| {
            let lower = value.trim().to_ascii_lowercase();
            match (el, attr) {
                ("img", "src") => {
                    if let Some(c) = lower.strip_prefix("cid:") {
                        let key = c.trim_start_matches('<').trim_end_matches('>').to_string();
                        return match cids.get(&key) {
                            Some(d) => {
                                u2.lock().unwrap_or_else(|e| e.into_inner()).push(key);
                                Some(d.clone().into())
                            }
                            None => None,
                        };
                    }
                    if lower.starts_with("data:image/") && !lower.starts_with("data:image/svg") {
                        return Some(value.into());
                    }
                    if lower.starts_with("http://") || lower.starts_with("https://") {
                        if images {
                            return Some(value.into());
                        }
                        b2.fetch_add(1, Ordering::Relaxed);
                        return None;
                    }
                    None
                }
                // links: web, mail; nothing else (no data:, no cid:)
                (_, "href") => (lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")).then(|| value.into()),
                (_, "style") => {
                    let compact: String = lower.chars().filter(|c| !c.is_whitespace() && *c != '\\').collect();
                    if ["expression(", "javascript:", "behavior:", "-moz-binding", "@import"].iter().any(|bad| compact.contains(bad)) {
                        return None;
                    }
                    // CSS escapes (\75rl( is url() and image-set() can load pictures
                    // in ways a substring check misses: the whole value goes
                    if !images && (compact.contains("url(") || value.contains('\\') || compact.contains("image-set(")) {
                        b2.fetch_add(1, Ordering::Relaxed);
                        return None;
                    }
                    Some(value.into())
                }
                _ => Some(value.into()),
            }
        })
        .clean(html)
        .to_string();
    let img_src = if images { "data: https: http:" } else { "data:" };
    let page = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src {img_src}; style-src 'unsafe-inline'; font-src data:; form-action 'none'\">\
         <meta name=\"referrer\" content=\"no-referrer\"><base target=\"_blank\">\
         <style>body{{font-family:system-ui,sans-serif;font-size:14px;line-height:1.4;margin:8px;overflow-wrap:anywhere;color:#1d1d1d;background:#fff}}img{{max-width:100%;height:auto}}table{{max-width:100%}}pre{{white-space:pre-wrap}}</style>\
         </head><body>{body}</body></html>"
    );
    let n = blocked.load(Ordering::Relaxed);
    let used = used.lock().unwrap_or_else(|e| e.into_inner()).clone();
    (page, n, used)
}

/// A file name that is safe on every system and in a Content-Disposition:
/// no path, no control or reserved characters, no leading dots, at most 150
/// characters (the extension kept), never empty or a reserved DOS name.
pub fn safe_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = base
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\u{202e}' | '\u{202d}' | '\u{200e}' | '\u{200f}') { '_' } else { c })
        .collect();
    s = s.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    if s.chars().count() > 150 {
        let (stem, ext) = match s.rsplit_once('.') {
            Some((a, e)) if e.chars().count() <= 10 && !a.is_empty() => (a.to_string(), format!(".{e}")),
            _ => (s.clone(), String::new()),
        };
        s = stem.chars().take(150 - ext.chars().count()).collect::<String>() + &ext;
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s = format!("_{s}");
    }
    if s.is_empty() {
        s = "anhang".into();
    }
    s
}

/// `Content-Disposition: attachment` with an ASCII fallback and the UTF-8 name (RFC 6266).
pub fn content_disposition(name: &str) -> String {
    let safe = safe_filename(name);
    let ascii: String = safe.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' && c != ';' && c != '%' || c == ' ' { c } else { '_' }).collect();
    // RFC 5987 attr-char stays as is
    const ATTR: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
    let enc = percent_encoding::utf8_percent_encode(&safe, ATTR).to_string();
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{enc}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(html: &str, images: bool) -> (String, usize) {
        let (p, n, _) = sanitize_html(html, images, HashMap::new());
        (p, n)
    }

    #[test]
    fn html_scripts_handlers_frames_go() {
        let evil = r#"<p onclick="alert(1)">Hallo<script>alert(2)</script></p>
            <img src="x" onerror="alert(3)"><iframe src="https://evil.example/"></iframe>
            <object data="x.swf"></object><embed src="x"><form action="https://evil.example/"><input name="pw"></form>
            <a href="javascript:alert(4)">j</a><a href="https://ok.example/">ok</a>
            <link rel="stylesheet" href="https://evil.example/x.css"><style>body{background:url(https://evil.example/t.png)}</style>
            <svg><script>alert(5)</script></svg><meta http-equiv="refresh" content="0;url=https://evil.example/">
            <div style="background:url('https://evil.example/p.gif')">x</div><div style="width:expression(alert(6))">y</div>"#;
        let (p, blocked) = page(evil, false);
        let body = p.split("<body>").nth(1).unwrap();
        for bad in ["script", "onclick", "onerror", "iframe", "object", "embed", "<form", "<input", "javascript:", "stylesheet", "evil.example", "expression", "refresh", "alert"] {
            assert!(!body.to_ascii_lowercase().contains(bad), "{bad} in {body}");
        }
        assert!(body.contains("https://ok.example/") && body.contains("target=\"_blank\"") && body.contains("noopener"), "{body}");
        assert!(body.contains("Hallo"));
        assert_eq!(blocked, 1, "the style url() counts as a blocked picture");
        assert!(p.contains("Content-Security-Policy") && p.contains("default-src 'none'") && p.contains("img-src data:;"), "{p}");
    }

    /// Escapes and image-set() in a style: without "Bilder laden" the whole
    /// style goes and counts as a blocked picture.
    #[test]
    fn escaped_style_urls_are_dropped() {
        for html in [
            r#"<div style="background:\75rl(https://evil.example/t.gif)">x</div>"#,
            r#"<div style="background-image:-webkit-IMAGE-SET('https://evil.example/t.gif' 1x)">x</div>"#,
            r#"<div style="color:red;background:Image-Set(&quot;https://evil.example/t.gif&quot; 1x)">x</div>"#,
            r#"<div style="font-family:'a\'b'">x</div>"#,
        ] {
            let (p, blocked) = page(html, false);
            let body = p.split("<body>").nth(1).unwrap();
            assert!(!body.contains("style=") && !body.contains("evil.example"), "{body}");
            assert_eq!(blocked, 1, "{html}");
        }
        let (p, blocked) = page(r#"<div style="color:red">x</div>"#, false);
        assert!(p.contains("style=\"color:red\"") && blocked == 0, "{p}");
        // with pictures allowed the style stays (the CSP still applies)
        let (p, _) = page(r#"<div style="background:image-set('https://ok.example/a.png' 1x)">x</div>"#, true);
        assert!(p.contains("image-set"), "{p}");
    }

    #[test]
    fn remote_images_only_on_request() {
        let html = r#"<p>Logo <img src="https://tracker.example/pixel.gif" alt="logo"> <img src="http://x.example/a.png"></p>"#;
        let (p, blocked) = page(html, false);
        assert_eq!(blocked, 2);
        assert!(!p.contains("tracker.example") && !p.contains("x.example"), "{p}");
        let (p, blocked) = page(html, true);
        assert_eq!(blocked, 0);
        assert!(p.contains("https://tracker.example/pixel.gif") && p.contains("img-src data: https: http:"), "{p}");
    }

    #[test]
    fn cid_pictures_become_data_urls() {
        let mut cids = HashMap::new();
        cids.insert("logo@x".to_string(), "data:image/png;base64,AAAA".to_string());
        let (p, n, used) = sanitize_html(r#"<img src="cid:logo@x"><img src="cid:missing@x"><img src="data:image/svg+xml;base64,PHN2Zz4=">"#, false, cids);
        assert!(p.contains("data:image/png;base64,AAAA") && !p.contains("cid:") && !p.contains("svg+xml"), "{p}");
        assert_eq!((n, used), (0, vec!["logo@x".to_string()]));
    }

    #[test]
    fn filenames_are_safe() {
        assert_eq!(safe_filename("../../etc/passwd"), "passwd");
        assert_eq!(safe_filename("C:\\Windows\\system32\\evil.exe"), "evil.exe");
        assert_eq!(safe_filename("..\\..\\x.pdf"), "x.pdf");
        assert_eq!(safe_filename(".bashrc"), "bashrc");
        assert_eq!(safe_filename("a\r\nb:c*?.pdf"), "a__b_c__.pdf");
        assert_eq!(safe_filename("rechnung\u{202e}fdp.exe"), "rechnung_fdp.exe");
        assert_eq!(safe_filename("CON.txt"), "_CON.txt");
        assert_eq!(safe_filename(""), "anhang");
        assert_eq!(safe_filename("..."), "anhang");
        let long = format!("{}.pdf", "x".repeat(400));
        let s = safe_filename(&long);
        assert_eq!(s.chars().count(), 150);
        assert!(s.ends_with(".pdf"));
        assert_eq!(safe_filename("Datenblatt Größe.pdf"), "Datenblatt Größe.pdf");
        let cd = content_disposition("Größe \"1\".pdf");
        assert!(cd.starts_with("attachment; filename=\"Gr__e _1_.pdf\"; filename*=UTF-8''Gr%C3%B6%C3%9Fe%20_1_.pdf"), "{cd}");
    }

    const MAIL: &str = "From: =?UTF-8?Q?J=C3=B6rg?= <joerg@example.org>\r\n\
To: Anna <anna@example.com>, bob@example.com\r\n\
Cc: carl@example.com\r\n\
Subject: =?ISO-8859-1?Q?Gr=FC=DFe?=\r\n\
Date: Fri, 18 Dec 2026 10:00:00 +0100\r\n\
Message-ID: <m1@example.org>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"B\"\r\n\
\r\n\
--B\r\n\
Content-Type: multipart/related; boundary=\"R\"\r\n\
\r\n\
--R\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>Hallo <b>Anna</b> <img src=\"cid:pic1@x\"> <img src=\"https://t.example/p.gif\"></p>\r\n\
--R\r\n\
Content-Type: image/png\r\n\
Content-ID: <pic1@x>\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgo=\r\n\
--R--\r\n\
--B\r\n\
Content-Type: application/pdf; name=\"../datenblatt.pdf\"\r\n\
Content-Disposition: attachment; filename=\"../datenblatt.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQK\r\n\
--B--\r\n";

    #[test]
    fn view_of_a_mime_message() {
        let v = view(MAIL.as_bytes(), false).unwrap();
        assert_eq!(v.betreff, "Grüße");
        assert_eq!(v.von[0], Person { name: Some("Jörg".into()), email: "joerg@example.org".into() });
        assert_eq!(v.an.len(), 2);
        assert_eq!(v.message_id.as_deref(), Some("<m1@example.org>"));
        let html = v.html.unwrap();
        assert!(html.contains("data:image/png;base64,iVBORw0KGgo=") && !html.contains("t.example"), "{html}");
        assert_eq!(v.bilder_blockiert, 1);
        assert!(v.text.unwrap().contains("Hallo"));
        let pdf = v.anhaenge.iter().find(|a| a.mime == "application/pdf").unwrap();
        assert_eq!((pdf.name.as_str(), pdf.inline), ("datenblatt.pdf", false));
        assert!(v.anhaenge.iter().any(|a| a.mime == "image/png" && a.inline));
        let (name, mime, bytes) = attachment(MAIL.as_bytes(), pdf.index).unwrap();
        assert_eq!((name.as_str(), mime.as_str()), ("datenblatt.pdf", "application/pdf"));
        assert!(bytes.starts_with(b"%PDF-1.4"));
        let h = HeaderItem { uid: 5, flags: vec!["\\Seen".into(), "\\Flagged".into()], size: 99, header: format!("{}\r\n\r\n", MAIL.split("\r\n\r\n").next().unwrap()).into_bytes() };
        let li = list_item(&h);
        assert!(li.gelesen && li.markiert && li.anhang && !li.beantwortet);
        assert_eq!(li.betreff, "Grüße");
        assert_eq!(li.von.unwrap().email, "joerg@example.org");
    }

    #[test]
    fn plain_text_mail_has_no_html() {
        let v = view(b"From: a@b.de\r\nSubject: x\r\n\r\nNur Text <script>\r\n", false).unwrap();
        assert!(v.html.is_none());
        assert!(v.text.unwrap().contains("Nur Text <script>"));
    }
}
