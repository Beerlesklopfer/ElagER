// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Knowledge base as a small wiki: the Markdown in `wissen.Beschreibung` is
//! rendered to HTML on the server (EleLa keeps seeing the plain text).
//!
//! Safe by construction: raw HTML of the source is shown as text (escaped, so
//! nothing of it is lost and nothing of it runs), links and images only keep
//! http, https, mailto and in-app addresses (`#/…`), anything else is shown as
//! plain text. Wiki links point into the app:
//! `[[Title]]` → knowledge entry with that title (case-insensitive; a missing
//! one is marked and offers to create it), `[[bauteil:548]]` → part,
//! `[[kiste:5]]` → box, `[[…|Label]]` keeps its label. Single line breaks
//! stay line breaks, as in the plain texts written in EleLa, and so do runs of
//! spaces and the indentation of a line (as no-break spaces).

use super::not_found;
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use pulldown_cmark::{html, CodeBlockKind, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};
use serde::Serialize;
use std::collections::HashMap;

/// A wiki link of a page, resolved against the database.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WikiLink {
    /// The target as written, e.g. "Löten" or "bauteil:548".
    pub target: String,
    /// seite, bauteil or kiste
    pub art: &'static str,
    /// Id of the page, part or box; None = not found.
    pub id: Option<i64>,
    /// In-app address (`#/knowledge/3`, `#/parts/548`, `#/storage/5`); a missing
    /// page gets the address that creates it, a missing part or box none.
    pub href: Option<String>,
    /// Text shown: the label, else the name of the part or box, else the target.
    pub label: String,
    pub exists: bool,
}

/// Markdown rendered to HTML, with the wiki links found in it.
#[derive(Debug, Serialize)]
pub struct Rendered {
    pub html: String,
    pub links: Vec<WikiLink>,
    /// What of the source the HTML does not hold, so an editor working on the HTML
    /// would lose it: `link` (a link to an address that is not shown as a link),
    /// `image` (a picture not shown as a picture), `refdef` (a link definition
    /// `[x]: …` or footnote `[^1]: …`). The visual editor refuses such a text.
    pub lossy: Vec<&'static str>,
}

/// A knowledge entry with its text rendered.
#[derive(Debug, Serialize)]
pub struct WikiPage {
    #[serde(flatten)]
    pub row: Row,
    pub html: String,
    pub links: Vec<WikiLink>,
    /// State of the entry (name, category, text) a change names to refuse
    /// overwriting a newer one, see [`super::knowledge::base_of`].
    pub base: String,
}

enum Target {
    Page(String),
    Part(i64),
    Box(i64),
}

/// The target of a wiki link as the parser gives it. In a table cell the pipe before
/// the label is written `\|`; the parser leaves the backslash on the target.
fn wiki_target(dest: &str, pothole: bool) -> &str {
    if pothole {
        dest.strip_suffix('\\').unwrap_or(dest)
    } else {
        dest
    }
}

fn parse_target(t: &str) -> Target {
    let t = t.trim();
    if let Some((k, v)) = t.split_once(':') {
        if let Ok(n) = v.trim().parse::<i64>() {
            match k.trim().to_lowercase().as_str() {
                "bauteil" | "part" => return Target::Part(n),
                "kiste" | "box" => return Target::Box(n),
                _ => {}
            }
        }
    }
    Target::Page(t.to_string())
}

/// Titles compare trimmed and with Unicode case folding (SQLite's LOWER only folds ASCII).
pub(crate) fn title_key(t: &str) -> String {
    t.trim().to_lowercase()
}

/// What the wiki links of a text point to: knowledge titles, part and box names.
#[derive(Debug, Default)]
pub struct Resolver {
    /// (id, title) of the knowledge entries, by id
    pub pages: Vec<(i64, String)>,
    pub parts: HashMap<i64, String>,
    pub boxes: HashMap<i64, String>,
    /// Set for a page of a project wiki (`wiki/` in the project folder): `[[Seite]]`
    /// names a page of that wiki instead of a knowledge entry, relative links to
    /// `….md` stay links into the wiki and relative pictures load from it.
    pub project: Option<ProjectLinks>,
}

/// The project wiki a page belongs to (see [`crate::projectwiki`]).
#[derive(Debug, Default, Clone)]
pub struct ProjectLinks {
    /// The current project (not an older version row).
    pub id: i64,
    /// Folder of the page shown, relative to `wiki/` ("" or "Platine/Bestückung").
    pub dir: String,
    /// Names of the pages there are (relative to `wiki/`, without `.md`).
    pub pages: Vec<String>,
    /// An older state shown (`projektversion` ID): pictures load from its tag.
    pub version: Option<i64>,
    /// A commit shown (history of a page): pictures load from it.
    pub commit: Option<String>,
}

/// Characters of a path component kept as they are in the address of a picture.
const PATH_KEEP: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

impl ProjectLinks {
    /// In-app address of a page (the project view picks it up as `?wiki=`; the
    /// wiki tab follows such a link itself).
    pub fn page_href(&self, page: &str) -> String {
        format!("#/projects/{}?wiki={}", self.id, utf8_percent_encode(page, NON_ALPHANUMERIC))
    }

    /// The page a target names: exactly, else ignoring case. None: not there.
    pub fn find(&self, name: &str) -> Option<&str> {
        let name = name.trim().trim_start_matches('/');
        let name = name.strip_suffix(".md").unwrap_or(name);
        self.pages.iter().find(|p| p.as_str() == name).or_else(|| {
            let k = name.to_lowercase();
            self.pages.iter().find(|p| p.to_lowercase() == k)
        }).map(String::as_str)
    }

    /// Address a picture of the wiki loads from (authenticated: below `/api`).
    pub fn file_url(&self, path: &str) -> String {
        let enc: Vec<String> = path.split('/').map(|c| utf8_percent_encode(c, PATH_KEEP).to_string()).collect();
        let mut u = format!("/api/projects/{}/wiki/files/{}", self.id, enc.join("/"));
        if let Some(v) = self.version {
            u.push_str(&format!("?version={v}"));
        } else if let Some(c) = &self.commit {
            u.push_str(&format!("?commit={c}"));
        }
        u
    }
}

/// A relative address of a project wiki page (`Seite.md`, `../a/b.md#x`) resolved
/// against the folder `dir` of the page: the path below `wiki/` (decoded), or None
/// for anything else (a scheme, an absolute path, a backslash, leaving `wiki/`).
pub fn relative_path(dir: &str, url: &str) -> Option<String> {
    let url = url.trim();
    let url = url.split(['#', '?']).next().unwrap_or("");
    if url.is_empty() || url.starts_with('/') || url.contains('\\') {
        return None;
    }
    // a scheme ("javascript:", "c:") before the first slash
    if url.split('/').next().is_some_and(|first| first.contains(':')) {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(url).decode_utf8().ok()?;
    if decoded.contains('\\') || decoded.chars().any(char::is_control) {
        return None;
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|c| !c.is_empty()).collect();
    for c in decoded.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            c => parts.push(c),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

impl Resolver {
    /// Loads only what the wiki links of `md` need.
    pub async fn load(db: &Db, md: &str) -> Result<Resolver> {
        let mut r = Resolver::default();
        let (mut pages, mut parts, mut boxes) = (false, vec![], vec![]);
        for ev in Parser::new_ext(md, options()) {
            if let Event::Start(Tag::Link { link_type: LinkType::WikiLink { has_pothole }, dest_url, .. }) = ev {
                match parse_target(wiki_target(&dest_url, has_pothole)) {
                    Target::Page(_) => pages = true,
                    Target::Part(n) => parts.push(n),
                    Target::Box(n) => boxes.push(n),
                }
            }
        }
        if pages {
            r.pages = all_titles(db).await?;
        }
        r.parts = names(db, "bauteil", parts).await?;
        r.boxes = names(db, "kiste", boxes).await?;
        Ok(r)
    }

    /// For a page of a project wiki: part and box names, the pages of the wiki.
    pub async fn load_project(db: &Db, md: &str, project: ProjectLinks) -> Result<Resolver> {
        let mut r = Resolver::load_names(db, md).await?;
        r.project = Some(project);
        Ok(r)
    }

    /// Part and box names the wiki links of `md` need (no knowledge titles).
    async fn load_names(db: &Db, md: &str) -> Result<Resolver> {
        let mut r = Resolver::default();
        let (mut parts, mut boxes) = (vec![], vec![]);
        for ev in Parser::new_ext(md, options()) {
            if let Event::Start(Tag::Link { link_type: LinkType::WikiLink { has_pothole }, dest_url, .. }) = ev {
                match parse_target(wiki_target(&dest_url, has_pothole)) {
                    Target::Part(n) => parts.push(n),
                    Target::Box(n) => boxes.push(n),
                    Target::Page(_) => {}
                }
            }
        }
        r.parts = names(db, "bauteil", parts).await?;
        r.boxes = names(db, "kiste", boxes).await?;
        Ok(r)
    }

    fn page(&self, title: &str) -> Option<i64> {
        let k = title_key(title);
        self.pages.iter().find(|(_, t)| title_key(t) == k).map(|(id, _)| *id)
    }

    pub fn resolve(&self, target: &str, label: Option<&str>) -> WikiLink {
        let label = label.map(str::trim).filter(|l| !l.is_empty());
        let target = target.trim().to_string();
        match parse_target(&target) {
            Target::Page(t) if self.project.is_some() => {
                let p = self.project.as_ref().unwrap();
                let found = p.find(&t).map(str::to_string);
                let name = found.clone().unwrap_or_else(|| {
                    let n = t.trim().trim_start_matches('/');
                    n.strip_suffix(".md").unwrap_or(n).to_string()
                });
                // a target that can be no page name (e.g. "../x") links nowhere
                let href = (found.is_some() || crate::projectwiki::clean_page(&name).is_ok()).then(|| p.page_href(&name));
                WikiLink { label: label.unwrap_or(&t).to_string(), art: "seite", id: None, href, exists: found.is_some(), target }
            }
            Target::Page(t) => match self.page(&t) {
                Some(id) => WikiLink { label: label.unwrap_or(&t).to_string(), art: "seite", id: Some(id), href: Some(format!("#/knowledge/{id}")), exists: true, target },
                None => WikiLink {
                    label: label.unwrap_or(&t).to_string(),
                    art: "seite",
                    id: None,
                    href: Some(format!("#/knowledge?new={}", utf8_percent_encode(&t, NON_ALPHANUMERIC))),
                    exists: false,
                    target,
                },
            },
            Target::Part(n) => self.named("bauteil", n, self.parts.get(&n), "parts", label, target),
            Target::Box(n) => self.named("kiste", n, self.boxes.get(&n), "storage", label, target),
        }
    }

    fn named(&self, art: &'static str, n: i64, name: Option<&String>, view: &str, label: Option<&str>, target: String) -> WikiLink {
        let exists = name.is_some();
        let label = label.map(str::to_string).or_else(|| name.filter(|s| !s.trim().is_empty()).cloned()).unwrap_or_else(|| target.clone());
        WikiLink { art, id: exists.then_some(n), href: exists.then(|| format!("#/{view}/{n}")), label, exists, target }
    }
}

async fn all_titles(db: &Db) -> Result<Vec<(i64, String)>> {
    let rows = db.query("SELECT ID, Bezeichnung FROM wissen ORDER BY ID", &[]).await?;
    Ok(rows.iter().filter_map(|r| Some((r.int("id")?, r.text("bezeichnung").unwrap_or_default()))).collect())
}

/// Names (`Bezeichnung`) of the rows with these ids; only called with "bauteil" and "kiste".
async fn names(db: &Db, table: &str, mut ids: Vec<i64>) -> Result<HashMap<i64, String>> {
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let marks = vec!["?"; ids.len()].join(", ");
    let params: Vec<Value> = ids.iter().map(|i| Value::Int(*i)).collect();
    let rows = db.query(&format!("SELECT ID, Bezeichnung FROM {table} WHERE ID IN ({marks})"), &params).await?;
    Ok(rows.iter().filter_map(|r| Some((r.int("id")?, r.text("bezeichnung").unwrap_or_default()))).collect())
}

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_WIKILINKS
}

/// Only these link targets stay links; anything else (javascript:, data:, file: …) becomes text.
fn safe_url(link_type: LinkType, url: &str) -> bool {
    if link_type == LinkType::Email {
        // `<name@example.org>`: checked by the parser, written out as mailto:
        return true;
    }
    let u = url.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:", "#/"].iter().any(|p| u.starts_with(p))
}

/// Pictures load in every reader's browser (and the preview on every key): only
/// ElagER's own (`/api/photos/…`, `#/…`), never another server (tracking, or a GET
/// against a device in the intranet). "//host" and "/\\host" lead to other servers.
fn own_image(url: &str) -> bool {
    let u = url.trim();
    u.starts_with("#/") || (u.starts_with('/') && !u.starts_with("//") && !u.contains('\\'))
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// `data-target` is the target as written and `data-label` the label, only when one was
/// given (`[[Ziel|Beschriftung]]`): the visual editor turns the element back into the
/// same wiki link.
fn link_html(l: &WikiLink, explicit_label: bool) -> String {
    let label = esc(&l.label);
    let mut data = format!("data-wiki=\"{}\" data-target=\"{}\"", l.art, esc(&l.target));
    if explicit_label {
        data.push_str(&format!(" data-label=\"{label}\""));
    }
    match (&l.href, l.exists) {
        (Some(h), true) => format!("<a class=\"wiki\" {data} href=\"{}\">{label}</a>", esc(h)),
        (Some(h), false) => format!("<a class=\"wiki missing\" {data} data-new=\"{}\" href=\"{}\">{label}</a>", esc(&l.target), esc(h)),
        (None, _) => format!("<span class=\"wiki missing\" {data}>{label}</span>"),
    }
}

/// An open link or image of the source and what becomes of it.
enum Open {
    Keep,
    Drop,
    /// a picture from another server: a link to it, the alt text as link text
    ImageLink,
    /// a relative link to a page of the project wiki, written as raw HTML
    WikiPage,
    /// `depth`: links opened inside the label (an autolink), closed before the wiki link
    Wiki { target: String, pothole: bool, label: String, depth: usize },
}

/// Start of the source line that holds byte `at`.
fn line_start(md: &str, at: usize) -> usize {
    md[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Column where the text of the list item starting at byte `start` begins
/// ("- x" → 2, "10. x" → 4, relative to the start of its line).
fn item_column(md: &str, start: usize) -> usize {
    let rest = &md[start..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let marker = if digits > 0 { digits + 1 } else { 1 };
    let after = rest.get(marker..).unwrap_or("");
    let spaces = after.bytes().take_while(|b| *b == b' ').count();
    // no text on the marker's line, or 5+ spaces (indented code): the text starts one after the marker
    let spaces = if spaces == 0 || spaces > 4 || after[spaces..].starts_with(['\n', '\r']) || after.len() == spaces { 1 } else { spaces };
    (start - line_start(md, start)) + marker + spaces
}

/// Whitespace as it is shown: spaces become no-break spaces (HTML would collapse
/// them), tabs stay (and make a visual editor refuse the text).
fn shown_ws(ws: &str) -> String {
    ws.chars().map(|c| if c == ' ' { '\u{a0}' } else { c }).collect()
}

/// Runs of spaces in text keep their width (EleLa's plain texts align columns with
/// them): the first stays a space, the others become no-break spaces.
fn keep_spaces(t: &str) -> Option<String> {
    if !t.contains("  ") {
        return None;
    }
    let mut o = String::with_capacity(t.len() + 8);
    let mut prev = false;
    for c in t.chars() {
        o.push(if c == ' ' && prev { '\u{a0}' } else { c });
        prev = c == ' ';
    }
    Some(o)
}

/// The blocks around an event, as far as whitespace is concerned.
#[derive(PartialEq)]
enum Block {
    Para,
    /// a list item, with the column of its text
    Item(usize),
    Quote,
    /// a code block; true: indented (not fenced)
    Code(bool),
    Other,
}

/// Renders Markdown to safe HTML with the wiki links resolved by `r`.
pub fn render(md: &str, r: &Resolver) -> Rendered {
    let mut out: Vec<Event> = vec![];
    let mut links = vec![];
    let mut lossy: Vec<&'static str> = vec![];
    let mut open: Vec<Open> = vec![];
    let mut blocks: Vec<Block> = vec![];
    // line whose indentation has been looked at
    let mut indented: Option<usize> = None;
    // line of a quote whose indentation has been looked at
    let mut quoted: Option<usize> = None;
    // lines of a raw HTML block written so far
    let mut html_lines = 0usize;
    let parser = Parser::new_ext(md, options());
    // definitions produce no events: the HTML has nothing of them
    if parser.reference_definitions().iter().next().is_some() {
        lossy.push("refdef");
    }
    for (ev, range) in parser.into_offset_iter() {
        let in_label = matches!(open.last(), Some(Open::Wiki { .. }));
        // the indentation of a line of text (stripped by the parser) stays visible
        let inline = matches!(blocks.last(), Some(Block::Para | Block::Item(_))) && !blocks.contains(&Block::Quote);
        let starts_text = matches!(ev, Event::Text(_) | Event::Code(_) | Event::InlineHtml(_) | Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }));
        if inline && !in_label && starts_text {
            let ls = line_start(md, range.start);
            if indented != Some(ls) {
                indented = Some(ls);
                let pre = &md[ls..range.start];
                if !pre.is_empty() && pre.bytes().all(|b| b == b' ' || b == b'\t') {
                    let col = blocks.iter().rev().find_map(|b| if let Block::Item(c) = b { Some(*c) } else { None }).unwrap_or(0);
                    let ws = if pre.contains('\t') { pre.to_string() } else { " ".repeat(pre.len().saturating_sub(col)) };
                    if !ws.is_empty() {
                        out.push(Event::Text(CowStr::from(shown_ws(&ws))));
                    }
                }
            }
        }
        match &ev {
            Event::Start(Tag::Paragraph) => blocks.push(Block::Para),
            Event::Start(Tag::Item) => blocks.push(Block::Item(item_column(md, range.start))),
            Event::Start(Tag::BlockQuote(_)) => blocks.push(Block::Quote),
            Event::Start(Tag::CodeBlock(kind)) => blocks.push(Block::Code(matches!(kind, CodeBlockKind::Indented))),
            Event::Start(Tag::Heading { .. } | Tag::List(_) | Tag::Table(_) | Tag::HtmlBlock | Tag::FootnoteDefinition(_) | Tag::DefinitionList) => blocks.push(Block::Other),
            Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::BlockQuote(_) | TagEnd::Heading(_) | TagEnd::List(_) | TagEnd::Table | TagEnd::HtmlBlock | TagEnd::FootnoteDefinition | TagEnd::DefinitionList) => {
                blocks.pop();
            }
            _ => {}
        }
        let in_code = matches!(blocks.last(), Some(Block::Code(_)));
        match &ev {
            // a backslash escape (`\\PDC`, `a\.b`, `\` at the end of a line): the page shows the
            // text without it, an editor working on the page would drop it for good
            // (the parser leaves the escaping backslash out of the text's range)
            Event::Text(_) if !in_code && range.start > 0 && md.as_bytes()[range.start - 1] == b'\\' => lossy.push("escape"),
            Event::HardBreak if md[range.clone()].starts_with('\\') => lossy.push("escape"),
            _ => {}
        }
        // indentation inside a quote is not shown (the page has nothing of it)
        if starts_text && !in_label && blocks.contains(&Block::Quote) {
            let ls = line_start(md, range.start);
            if quoted != Some(ls) {
                quoted = Some(ls);
                let pre = &md[ls..range.start];
                if pre.bytes().all(|b| b == b' ' || b == b'\t' || b == b'>') {
                    let extra = match pre.rfind('>') {
                        Some(i) => pre.len() - i - 1 > 1 || pre[i..].contains('\t'),
                        None => !pre.is_empty(),
                    };
                    if extra {
                        lossy.push("indent");
                    }
                }
            }
        }
        // text inside a wiki link is its label
        if let Some(Open::Wiki { label, depth, .. }) = open.last_mut() {
            match &ev {
                Event::Text(t) | Event::Code(t) | Event::InlineHtml(t) => {
                    label.push_str(t);
                    continue;
                }
                Event::Start(Tag::Link { .. }) | Event::Start(Tag::Image { .. }) => {
                    *depth += 1;
                    continue;
                }
                Event::End(TagEnd::Link) | Event::End(TagEnd::Image) if *depth > 0 => {
                    *depth -= 1;
                    continue;
                }
                Event::End(TagEnd::Link) => {}
                _ => continue,
            }
        }
        match ev {
            // raw HTML of the source is shown as text: nothing of it runs, nothing is lost
            Event::InlineHtml(t) => out.push(Event::Text(CowStr::from(keep_spaces(&t).unwrap_or_else(|| t.to_string())))),
            // a raw HTML block: a paragraph of its lines
            Event::Start(Tag::HtmlBlock) => {
                html_lines = 0;
                out.push(Event::Start(Tag::Paragraph));
            }
            Event::End(TagEnd::HtmlBlock) => out.push(Event::End(TagEnd::Paragraph)),
            Event::Html(t) => {
                for line in t.split_inclusive('\n') {
                    let line = line.trim_end_matches(['\n', '\r']);
                    if html_lines > 0 {
                        out.push(Event::HardBreak);
                    }
                    html_lines += 1;
                    let body = line.trim_start_matches([' ', '\t']);
                    let lead = shown_ws(&line[..line.len() - body.len()]);
                    out.push(Event::Text(CowStr::from(lead + &keep_spaces(body).unwrap_or_else(|| body.to_string()))));
                }
            }
            // an indented code block stays recognisable as one (the visual editor writes it indented again)
            Event::Start(Tag::CodeBlock(CodeBlockKind::Indented)) => out.push(Event::Html(CowStr::from("<pre class=\"indented\"><code>"))),
            Event::End(TagEnd::CodeBlock) => match blocks.pop() {
                Some(Block::Code(true)) => out.push(Event::Html(CowStr::from("</code></pre>\n"))),
                _ => out.push(ev),
            },
            Event::Text(t) if !in_code => out.push(Event::Text(keep_spaces(&t).map_or(t, CowStr::from))),
            // EleLa's texts are plain text: a line break stays a line break
            Event::SoftBreak => out.push(Event::HardBreak),
            Event::Start(Tag::Link { link_type: LinkType::WikiLink { has_pothole }, dest_url, .. }) => {
                open.push(Open::Wiki { target: wiki_target(&dest_url, has_pothole).to_string(), pothole: has_pothole, label: String::new(), depth: 0 });
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) if project_image(r, &dest_url).is_some() => {
                let url = project_image(r, &dest_url).unwrap_or_default();
                open.push(Open::Keep);
                out.push(Event::Start(Tag::Image { link_type, dest_url: CowStr::from(url), title, id }));
            }
            Event::Start(Tag::Link { link_type: LinkType::Inline | LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut, ref dest_url, ref title, .. })
                if project_page(r, dest_url).is_some() =>
            {
                let (page, exists) = project_page(r, dest_url).unwrap_or_default();
                let p = r.project.as_ref().expect("project_page checked it");
                let mut a = format!("<a class=\"wikipage{}\" href=\"{}\" data-wikipage=\"{}\"", if exists { "" } else { " missing" }, esc(dest_url), esc(&page));
                if !title.is_empty() {
                    a.push_str(&format!(" title=\"{}\"", esc(title)));
                }
                a.push_str(&format!(" data-href=\"{}\">", esc(&p.page_href(&page))));
                open.push(Open::WikiPage);
                out.push(Event::InlineHtml(CowStr::from(a)));
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                if own_image(&dest_url) {
                    open.push(Open::Keep);
                    out.push(Event::Start(Tag::Image { link_type, dest_url, title, id }));
                } else if safe_url(link_type, &dest_url) {
                    open.push(Open::ImageLink);
                    lossy.push("image");
                    out.push(Event::Start(Tag::Link { link_type: LinkType::Inline, dest_url, title, id }));
                } else {
                    // the alt text stays as plain text
                    open.push(Open::Drop);
                    lossy.push("image");
                }
            }
            Event::Start(Tag::Link { link_type, ref dest_url, .. }) => {
                if safe_url(link_type, dest_url) {
                    open.push(Open::Keep);
                    out.push(ev);
                } else {
                    // the link text stays as plain text
                    open.push(Open::Drop);
                    lossy.push("link");
                }
            }
            Event::End(TagEnd::Link) | Event::End(TagEnd::Image) => match open.pop() {
                Some(Open::Keep) | None => out.push(ev),
                Some(Open::Drop) => {}
                Some(Open::ImageLink) => out.push(Event::End(TagEnd::Link)),
                Some(Open::WikiPage) => out.push(Event::InlineHtml(CowStr::from("</a>"))),
                // `[[ ]]`: no page to link to, the text stays as written
                Some(Open::Wiki { target, pothole, label, .. }) if target.trim().is_empty() => {
                    out.push(Event::Text(CowStr::from(if pothole { label } else { format!("[[{target}]]") })));
                }
                Some(Open::Wiki { target, pothole, label, .. }) => {
                    let explicit = pothole && !label.trim().is_empty();
                    let l = r.resolve(&target, pothole.then_some(label.as_str()));
                    out.push(Event::InlineHtml(CowStr::from(link_html(&l, explicit))));
                    links.push(l);
                }
            },
            ev => out.push(ev),
        }
    }
    let mut html = String::with_capacity(md.len() * 3 / 2);
    html::push_html(&mut html, out.into_iter());
    lossy.sort_unstable();
    lossy.dedup();
    Rendered { html, links, lossy }
}

/// A relative link of a project wiki page to another page (`x.md`): the page and
/// whether it exists.
fn project_page(r: &Resolver, url: &str) -> Option<(String, bool)> {
    let p = r.project.as_ref()?;
    let path = relative_path(&p.dir, url)?;
    let page = path.strip_suffix(".md").or_else(|| path.strip_suffix(".MD"))?;
    let page = crate::projectwiki::clean_page(page).ok()?;
    let found = p.find(&page).map(str::to_string);
    Some((found.clone().unwrap_or(page), found.is_some()))
}

/// A relative picture of a project wiki page: the address it loads from.
fn project_image(r: &Resolver, url: &str) -> Option<String> {
    let p = r.project.as_ref()?;
    let path = relative_path(&p.dir, url)?;
    crate::projectwiki::clean_file(&path).ok()?;
    crate::projectwiki::image_mime(&path)?;
    Some(p.file_url(&path))
}

/// Renders Markdown, resolving its wiki links against the database.
pub async fn render_markdown(db: &Db, md: &str) -> Result<Rendered> {
    let r = Resolver::load(db, md).await?;
    Ok(render(md, &r))
}

/// A knowledge entry by id or title (case-insensitive), with its text rendered.
pub async fn page(db: &Db, id: Option<i64>, title: Option<&str>) -> Result<WikiPage> {
    let id = match (id, title.map(str::trim).filter(|t| !t.is_empty())) {
        (Some(id), _) => id,
        (None, Some(t)) => {
            let k = title_key(t);
            all_titles(db)
                .await?
                .into_iter()
                .find(|(_, x)| title_key(x) == k)
                .map(|(id, _)| id)
                .ok_or_else(|| not_found(format!("Wissenseintrag '{t}' nicht gefunden")))?
        }
        (None, None) => return Err(super::invalid("Id oder Titel des Wissenseintrags fehlt")),
    };
    let row = db
        .query_one("SELECT ID, Bezeichnung, Thema, Beschreibung, Status, Handbuch, AendDatum FROM wissen WHERE ID = ?", &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Wissenseintrag #{id} nicht gefunden")))?;
    let md = row.text("beschreibung").unwrap_or_default();
    let Rendered { html, links, .. } = render_markdown(db, &md).await?;
    let base = super::knowledge::base_of(&row);
    Ok(WikiPage { row, html, links, base })
}

/// Heading of a note ([`note_section`]): one line, no Markdown heading markup of
/// its own, at most 200 characters; None when nothing is left.
pub fn note_title(t: &str) -> Option<String> {
    let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ").trim_start_matches('#').trim().chars().take(200).collect();
    (!t.is_empty()).then_some(t)
}

/// The section a note appends to a wiki page (project wiki, knowledge base):
/// `## <YYYY-MM-DD HH:MM> – <title>`, a line naming who noted it, then the text.
pub fn note_section(text: &str, title: Option<&str>, who: &str, ai: bool, now: chrono::DateTime<chrono::Local>) -> String {
    let when = now.format("%Y-%m-%d %H:%M");
    let head = match title {
        Some(t) => format!("## {when} – {t}"),
        None => format!("## {when}"),
    };
    let src = if ai { format!("*Notiert von KI ({who})*") } else { format!("*Notiert von {who}*") };
    format!("{head}\n\n{src}\n\n{}\n", note_body(text))
}

/// The text of a note, so it stays inside its section: a line that would start a
/// heading (`#`) or look like the source line (`*Notiert von`) is escaped with a
/// backslash (shown as written), except inside fenced code blocks.
fn note_body(text: &str) -> String {
    let mut fence: Option<&str> = None;
    let mut out: Vec<String> = Vec::new();
    for line in text.trim_end().lines() {
        let t = line.trim_start_matches(' ');
        let indent = line.len() - t.len();
        if indent <= 3 {
            let mark = ["```", "~~~"].into_iter().find(|m| t.starts_with(m));
            if let Some(m) = mark {
                fence = match fence {
                    None => Some(m),
                    Some(f) if f == m => None,
                    f => f,
                };
            } else if fence.is_none() && (t.starts_with('#') || t.starts_with("*Notiert von")) {
                out.push(format!("{}\\{t}", &line[..indent]));
                continue;
            }
        }
        out.push(line.to_string());
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolver() -> Resolver {
        Resolver {
            pages: vec![(3, "Löten".into()), (7, "ESD-Schutz".into())],
            parts: HashMap::from([(548, "NE555".to_string())]),
            boxes: HashMap::from([(5, "Kiste 5".to_string())]),
            project: None,
        }
    }
    fn html(md: &str) -> String {
        render(md, &resolver()).html
    }

    /// A note cannot open a section of its own or fake who noted it.
    #[test]
    fn note_body_escapes_headings_and_source_lines() {
        let now = chrono::Local::now();
        let n = note_section("Erste Zeile\n# Neue Überschrift\n  ## auch\n*Notiert von Anna*\n```\n# Kommentar im Code\n```\n    # eingerückter Code", Some("T"), "KI-Test", true, now);
        assert!(n.contains("\nErste Zeile\n\\# Neue Überschrift\n  \\## auch\n\\*Notiert von Anna*\n```\n# Kommentar im Code\n```\n    # eingerückter Code\n"), "{n}");
        assert_eq!(n.matches("*Notiert von").count(), 2, "{n}");
        let h = html(&n);
        assert_eq!(h.matches("<h2>").count(), 1, "{h}");
        assert!(!h.contains("<h1>"), "{h}");
    }

    #[test]
    fn markdown_basics() {
        let h = html("# Titel\n\n**fett** ~~weg~~\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] erledigt\n");
        assert!(h.contains("<h1>Titel</h1>"), "{h}");
        assert!(h.contains("<strong>fett</strong>") && h.contains("<del>weg</del>"), "{h}");
        assert!(h.contains("<table>") && h.contains("<td>2</td>"), "{h}");
        assert!(h.contains("type=\"checkbox\""), "{h}");
        // plain text from EleLa keeps its lines
        assert_eq!(html("Zeile 1\r\nZeile 2").trim(), "<p>Zeile 1<br />\nZeile 2</p>");
    }

    #[test]
    fn raw_html_shown_as_text() {
        let h = html("vor <script>alert(1)</script> nach\n\n<div onclick=\"x()\">block</div>\n\n<img src=x onerror=alert(1)>");
        assert!(!h.contains("<script") && !h.contains("<div") && !h.contains("<img"), "{h}");
        assert!(h.contains("vor &lt;script&gt;alert(1)&lt;/script&gt; nach"), "{h}");
        assert!(h.contains("<p>&lt;div onclick=\"x()\"&gt;block&lt;/div&gt;</p>"), "{h}");
        // text that looks like HTML in code stays visible, escaped
        assert!(html("`<b>`").contains("<code>&lt;b&gt;</code>"));
        // nothing of the source is lost (the visual editor edits this HTML)
        let h = html("<Achtung>\nNicht über 5V\nsonst kaputt\n\nDanach");
        assert!(h.contains("<p>&lt;Achtung&gt;<br />\nNicht über 5V<br />\nsonst kaputt</p>"), "{h}");
        assert!(h.contains("<p>Danach</p>"), "{h}");
        let h = html("Pin <VCC> an 5V, <b>fett</b> <!-- Notiz -->");
        assert!(h.contains("Pin &lt;VCC&gt; an 5V, &lt;b&gt;fett&lt;/b&gt; &lt;!-- Notiz --&gt;"), "{h}");
        let h = html("<details>\n<summary>Mehr</summary>\n\nInhalt\n\n</details>");
        assert!(h.contains("&lt;details&gt;<br />\n&lt;summary&gt;Mehr&lt;/summary&gt;") && h.contains("&lt;/details&gt;"), "{h}");
        // the same page as the Markdown the visual editor writes for it (`<` escaped)
        assert_eq!(html("<Achtung>\nNicht über 5V\nsonst kaputt\n\nDanach"), html("\\<Achtung>\nNicht über 5V\nsonst kaputt\n\nDanach"));
        assert_eq!(html("Pin <VCC> an 5V, <b>fett</b>"), html("Pin \\<VCC> an 5V, \\<b>fett\\</b>"));
        assert!(render("<b>x</b>", &resolver()).lossy.is_empty());
    }

    #[test]
    fn plain_text_whitespace_kept() {
        const NB: char = '\u{a0}';
        // runs of spaces keep their width
        assert!(html("R1    10k").contains(&format!("R1 {NB}{NB}{NB}10k")), "{}", html("R1    10k"));
        assert!(html("R1 10k").contains("R1 10k"));
        // indentation of a line, also the first
        let h = html("Zeile\n    eingerückt\n  zwei");
        assert!(h.contains(&format!("Zeile<br />\n{NB}{NB}{NB}{NB}eingerückt<br />\n{NB}{NB}zwei")), "{h}");
        assert!(html("  Hinweis").contains(&format!("<p>{NB}{NB}Hinweis</p>")), "{}", html("  Hinweis"));
        assert!(html("  *betont* x").contains(&format!("<p>{NB}{NB}<em>betont</em> x</p>")));
        // in a list only what goes beyond the item's text column
        let h = html("- a\n  b\n    c\n\n10. d\n      e");
        assert!(h.contains("a<br />\nb<br />\n"), "{h}");
        assert!(h.contains(&format!("<br />\n{NB}{NB}c")), "{h}");
        assert!(h.contains(&format!("d<br />\n{NB}{NB}e")), "{h}");
        // the same page as the Markdown the visual editor writes (no-break spaces as spaces)
        assert_eq!(html("- a\n    c"), html("- a\n  \u{a0}\u{a0}c").replace(NB, " ").replace("  c", &format!("{NB}{NB}c")));
        // code keeps its text as it is; tabs stay tabs
        assert!(html("```\na    b\n\n\n  c\n```").contains("a    b\n\n\n  c"));
        assert!(html("`a  b`").contains("<code>a  b</code>"));
        assert!(html("a\tb\n\tc").contains("a\tb<br />\n\tc"), "{}", html("a\tb\n\tc"));
        // headings and table cells
        assert!(html("# A  B").contains(&format!("<h1>A {NB}B</h1>")));
    }

    #[test]
    fn backslash_escapes_reported() {
        let lossy = |md: &str| render(md, &resolver()).lossy;
        // UNC paths and Windows paths as EleLa's plain texts have them
        assert_eq!(lossy("Datenblatt: \\\\PDC\\Users\\x.pdf"), vec!["escape"]);
        assert_eq!(lossy("\\\\srv\\share\\ordner"), vec!["escape"]);
        assert_eq!(lossy("Ordner C:\\EleLa\\\nweiter"), vec!["escape"]);
        assert_eq!(lossy("Regex a\\.b und 50\\% und \\(x\\)"), vec!["escape"]);
        // a backslash that stays a backslash is fine, so is one in code
        assert!(lossy("C:\\EleLa\\Daten und am Ende C:\\EleLa\\").is_empty());
        assert!(lossy("`\\\\PDC\\x` und\n\n```\n\\\\srv\\a\n```\n\n    \\\\srv\\b").is_empty());
    }

    #[test]
    fn quote_indentation_reported() {
        let lossy = |md: &str| render(md, &resolver()).lossy;
        assert!(lossy("> Zitat\n> zwei\n>\n> drei").is_empty());
        assert_eq!(lossy("> Zitat\n>    eingerückt"), vec!["indent"]);
        assert_eq!(lossy("> Zitat\n    faul eingerückt"), vec!["indent"]);
    }

    #[test]
    fn indented_code_marked() {
        let h = html("Text\n\n    code  a\n      b\n\nweiter\n\n```\nfenced\n```");
        assert!(h.contains("<pre class=\"indented\"><code>code  a\n  b\n</code></pre>"), "{h}");
        assert!(h.contains("<pre><code>fenced\n</code></pre>"), "{h}");
        assert!(html("    &<x>").contains("<pre class=\"indented\"><code>&amp;&lt;x&gt;"));
    }

    #[test]
    fn lossy_sources_reported() {
        let lossy = |md: &str| render(md, &resolver()).lossy;
        assert!(lossy("Text **fett** [ok](https://example.org) ![f](/api/photos/1) [[Löten]] <b>x</b>").is_empty());
        assert_eq!(lossy("[Datenblatt](file://srv/x.pdf)"), vec!["link"]);
        assert_eq!(lossy("[y](foo.html) [z](\\\\srv\\share)"), vec!["link"]);
        assert_eq!(lossy("![a](foo.png)"), vec!["image"]);
        assert_eq!(lossy("![a](https://example.org/a.png)"), vec!["image"]);
        assert!(lossy("Text[^1]\n\n[^1]: Fußnote").contains(&"refdef"));
        assert_eq!(lossy("[^1]: Fußnote"), vec!["refdef"]);
        assert_eq!(lossy("[x][1]\n\n[1]: https://example.org\n\n[a](file:x)"), vec!["link", "refdef"]);
    }

    #[test]
    fn unsafe_links_become_text() {
        let h = html("[klick](javascript:alert(1)) [Daten](data:text/html;base64,xx) [ok](https://example.org/a) [mail](mailto:a@example.org) [app](#/parts/1) <https://example.org/auto>");
        assert!(!h.contains("javascript") && !h.contains("data:"), "{h}");
        assert!(h.contains("klick") && h.contains("Daten"), "{h}");
        assert!(h.contains("<a href=\"https://example.org/a\">ok</a>"), "{h}");
        assert!(h.contains("href=\"mailto:a@example.org\""), "{h}");
        assert!(h.contains("href=\"#/parts/1\""), "{h}");
        assert!(h.contains("href=\"https://example.org/auto\""), "{h}");
        let h = html("[x]( JaVaScRiPt:alert(1)) ![bild](javascript:x) ![foto](https://example.org/f.png) [rel](foo.html)");
        assert!(!h.to_lowercase().contains("javascript") && !h.contains("foo.html"), "{h}");
        assert!(h.contains("bild") && h.contains("<a href=\"https://example.org/f.png\">foto</a>"), "{h}");
    }

    #[test]
    fn only_own_images_load() {
        // no request from the reader's browser to other servers (tracking, GET against intranet devices)
        let h = html("![neu starten](http://192.168.1.1/cgi?action=reboot) ![[https://example.org/x.png]] ![p](//example.org/a.png) ![q](/\\example.org/b.png)");
        assert!(!h.contains("<img"), "{h}");
        assert!(h.contains("<a href=\"http://192.168.1.1/cgi?action=reboot\">neu starten</a>"), "{h}");
        assert!(h.contains("<a href=\"https://example.org/x.png\">"), "{h}");
        assert!(!h.contains("//example.org/a.png") && !h.contains("example.org/b.png"), "{h}");
        // ElagER's own pictures stay pictures
        let h = html("![Foto](/api/photos/12)");
        assert!(h.contains("<img src=\"/api/photos/12\" alt=\"Foto\""), "{h}");
    }

    #[test]
    fn autolink_in_wiki_label_closes_once() {
        let r = render("[[foo|<https://x.org>]] danach", &resolver());
        assert_eq!(r.html.matches("</a>").count(), 1, "{}", r.html);
        assert!(r.html.contains(">https://x.org</a> danach"), "{}", r.html);
        assert_eq!(r.links.len(), 1);
    }

    #[test]
    fn empty_wiki_link_is_text() {
        let r = render("leer [[ ]] und [[ |Text]]", &resolver());
        assert!(!r.html.contains("<a") && !r.html.contains("new="), "{}", r.html);
        assert!(r.html.contains("[[ ]]") && r.html.contains("Text"), "{}", r.html);
        assert!(r.links.is_empty());
    }

    #[test]
    fn wiki_links_resolved() {
        let r = render("Siehe [[löten]], [[bauteil:548]], [[kiste:5|die Kiste]] und [[Kiste:5]].", &resolver());
        assert!(r.html.contains("<a class=\"wiki\" data-wiki=\"seite\" data-target=\"löten\" href=\"#/knowledge/3\">löten</a>"), "{}", r.html);
        assert!(r.html.contains("href=\"#/parts/548\">NE555</a>"), "{}", r.html);
        assert!(r.html.contains("href=\"#/storage/5\">die Kiste</a>"), "{}", r.html);
        assert!(r.html.contains("href=\"#/storage/5\">Kiste 5</a>"), "{}", r.html);
        assert_eq!(r.links.len(), 4);
        assert_eq!(r.links[0], WikiLink { target: "löten".into(), art: "seite", id: Some(3), href: Some("#/knowledge/3".into()), label: "löten".into(), exists: true });
        // a label is kept for pages too
        assert!(html("[[ESD-SCHUTZ|ESD]]").contains("href=\"#/knowledge/7\">ESD</a>"));
    }

    #[test]
    fn missing_targets_marked() {
        let r = render("[[Neue Seite]] [[bauteil:9]] [[<b>x</b>]]", &resolver());
        assert!(r.html.contains("class=\"wiki missing\" data-wiki=\"seite\" data-target=\"Neue Seite\" data-new=\"Neue Seite\" href=\"#/knowledge?new=Neue%20Seite\">Neue Seite</a>"), "{}", r.html);
        assert!(r.html.contains("<span class=\"wiki missing\" data-wiki=\"bauteil\" data-target=\"bauteil:9\">bauteil:9</span>"), "{}", r.html);
        assert!(!r.html.contains("<b>"), "{}", r.html);
        assert!(r.links.iter().all(|l| !l.exists));
    }

    #[test]
    fn wiki_links_carry_target_and_label() {
        // the visual editor rebuilds the wiki link from these attributes
        let h = html("[[ Löten ]] [[bauteil:548|Timer]] [[kiste:9|a & \"b\"]] [[Neu|]]");
        assert!(h.contains("data-wiki=\"seite\" data-target=\"Löten\" href=\"#/knowledge/3\">Löten</a>"), "{h}");
        assert!(h.contains("data-wiki=\"bauteil\" data-target=\"bauteil:548\" data-label=\"Timer\" href=\"#/parts/548\">Timer</a>"), "{h}");
        assert!(h.contains("<span class=\"wiki missing\" data-wiki=\"kiste\" data-target=\"kiste:9\" data-label=\"a &amp; &quot;b&quot;\">a &amp; &quot;b&quot;</span>"), "{h}");
        // an empty label is no label: the default text, no data-label
        assert!(h.contains("data-target=\"Neu\" data-new=\"Neu\""), "{h}");
        assert_eq!(h.matches("data-label").count(), 2, "{h}");
        // in a table the editor writes the pipe of a labelled wiki link escaped
        let h = html("| a |\n|---|\n| [[Löten\\|Lötkolben]] |");
        assert!(h.contains("<td><a class=\"wiki\" data-wiki=\"seite\" data-target=\"Löten\" data-label=\"Lötkolben\""), "{h}");
    }

    #[tokio::test]
    async fn page_by_id_or_title() {
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let mut tx = db.begin("t").await.unwrap();
        let p = crate::db::crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "LM317"}).await.unwrap();
        let w = crate::db::crud::insert(&mut tx, "wissen", &data! {"bezeichnung" => "Spannungsregler", "beschreibung" => format!("Mit [[bauteil:{p}]], siehe [[Kühlung]].")}).await.unwrap();
        crate::db::crud::insert(&mut tx, "wissen", &data! {"bezeichnung" => "Kühlung", "beschreibung" => "*kalt*"}).await.unwrap();
        tx.commit().await.unwrap();
        let pg = page(&db, Some(w), None).await.unwrap();
        assert!(pg.html.contains(&format!("href=\"#/parts/{p}\">LM317</a>")), "{}", pg.html);
        assert!(pg.links[1].exists, "{:?}", pg.links);
        let pg = page(&db, None, Some(" kühlung ")).await.unwrap();
        assert_eq!(pg.html.trim(), "<p><em>kalt</em></p>");
        assert_eq!(page(&db, None, Some("Gibtsnicht")).await.unwrap_err().to_string(), "Wissenseintrag 'Gibtsnicht' nicht gefunden");
        assert!(page(&db, Some(99_999), None).await.is_err());
        assert!(page(&db, None, None).await.is_err());
    }
}


