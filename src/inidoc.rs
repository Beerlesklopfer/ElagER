// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The elager.ini reference (tests only).
//!
//! One source, `docs/ini/elager-ini.toml`, describes every section and key.
//! From it these tests generate the German handbook page and the German and
//! English man pages, and fail when
//! - a generated file differs from what the source gives
//!   (regenerate with [`REGEN`]),
//! - the code reads an ini key the source does not document, or the source
//!   documents a key no code reads any more,
//! - the source is inconsistent (unknown section, broken reference, a key the
//!   reload reports as "restart needed" documented otherwise).
//!
//! Which keys the code reads is found by scanning `src/` for the reading calls
//! (`.get/.flag/.list(section, key)`, the `[Mail]` helpers, `const` names and
//! tuples) plus the schema of the settings page (`settings::ELAGER`,
//! `settings::ELELA`). Keys computed at run time (e.g. the binding lines of
//! `[Mail.<Kurzname>]`) name the reading file in `code`; the test then
//! checks that the file still mentions the key.

use serde::Deserialize;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const SOURCE: &str = "docs/ini/elager-ini.toml";
const OUT_MD: &str = "site/content/handbuch/elager-ini.md";
const OUT_MAN_DE: &str = "man/de/elager.ini.5";
const OUT_MAN_EN: &str = "man/elager.ini.5";
/// How to bring the generated files up to date.
const REGEN: &str = "ELAGER_INIDOC_WRITE=1 cargo test --locked --bin elager inidoc";

// ---------------------------------------------------------------------------
// Source
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    meta: Meta,
    chapter: Vec<Chapter>,
    section: Vec<Section>,
    key: Vec<Key>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    date: String,
    version: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Chapter {
    id: String,
    place: String,
    title_de: String,
    title_en: String,
    text_de: String,
    text_en: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    name: String,
    file: String,
    text_de: String,
    text_en: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    section: String,
    key: String,
    #[serde(rename = "type")]
    kind: String,
    default: String,
    #[serde(default)]
    default_de: String,
    #[serde(default)]
    default_en: String,
    values_de: String,
    values_en: String,
    reader: String,
    reload: String,
    #[serde(default)]
    cli: String,
    #[serde(default)]
    env: String,
    #[serde(default)]
    secret: bool,
    #[serde(default)]
    writes_de: String,
    #[serde(default)]
    writes_en: String,
    #[serde(default)]
    see_also: Vec<String>,
    #[serde(default)]
    example_section: String,
    example: String,
    #[serde(default)]
    code: Vec<String>,
    text_de: String,
    text_en: String,
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn load() -> Source {
    let text = std::fs::read_to_string(root().join(SOURCE)).expect("docs/ini/elager-ini.toml lesbar");
    toml::from_str(&text).unwrap_or_else(|e| panic!("{SOURCE}: {e}"))
}

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    De,
    En,
}

impl Lang {
    fn pick<'a>(self, de: &'a str, en: &'a str) -> &'a str {
        match self {
            Lang::De => de,
            Lang::En => en,
        }
    }
}

const TYPES: &[(&str, &str, &str)] = &[
    ("text", "Text", "text"),
    ("switch", "Schalter", "switch"),
    ("number", "ganze Zahl", "whole number"),
    ("address", "Adresse", "address"),
    ("file", "Datei", "file"),
    ("dir", "Ordner", "folder"),
    ("dirs", "Liste von Ordnern", "list of folders"),
    ("list", "Liste", "list"),
    ("url", "URL", "URL"),
    ("hosts", "Liste von Servernamen", "list of host names"),
    ("user", "Benutzername", "user name"),
    ("model", "Modellkennung", "model id"),
    ("name", "Name", "name"),
    ("mail", "E-Mail-Adresse", "e-mail address"),
    ("port", "Port", "port"),
    ("choice", "Auswahl", "choice"),
    ("path", "Pfad", "path"),
];

const READERS: &[(&str, &str, &str)] = &[
    ("elager", "`elager` (Server und seine Befehle)", "`elager` (the server and its commands)"),
    ("both", "`elager` und `elager-cli`", "`elager` and `elager-cli`"),
    ("none", "niemand – nur gespeichert (Einstellungsseite), noch nicht ausgewertet", "nobody – only stored (settings page), not used yet"),
];

const RELOADS: &[&str] = &["restart", "reload", "live", "call", "unused"];

fn type_label(k: &Key, l: Lang) -> &'static str {
    let t = TYPES.iter().find(|t| t.0 == k.kind).unwrap_or_else(|| panic!("[{}] {}: unbekannter type {}", k.section, k.key, k.kind));
    l.pick(t.1, t.2)
}

fn reader_label(k: &Key, l: Lang) -> &'static str {
    let r = READERS.iter().find(|r| r.0 == k.reader).unwrap_or_else(|| panic!("[{}] {}: unbekannter reader {}", k.section, k.key, k.reader));
    l.pick(r.1, r.2)
}

/// Whether `elager-cli server reload` names a change of the key as "restart needed".
fn reload_reports(src: &Source, k: &Key) -> bool {
    let file = section_of(src, &k.section).map(|s| s.file.as_str()).unwrap_or("");
    let doc = crate::settings::IniDoc::parse(format!("[{}]\n{}=x\n", k.section, k.key).as_bytes());
    let empty = crate::settings::IniDoc::parse(b"");
    let (a, b) = match file {
        "EleLa.ini" => (crate::reload::Snapshot::take(&empty, Some(&empty)), crate::reload::Snapshot::take(&empty, Some(&doc))),
        _ => (crate::reload::Snapshot::take(&empty, None), crate::reload::Snapshot::take(&doc, None)),
    };
    !a.changed(&b).is_empty()
}

fn reload_label(src: &Source, k: &Key, l: Lang) -> String {
    let s = match k.reload.as_str() {
        "restart" => l.pick("nach einem Neustart von ElagER", "after a restart of ElagER").to_string(),
        "reload" => l.pick("sofort mit `elager-cli server reload`, sonst nach einem Neustart", "immediately with `elager-cli server reload`, else after a restart").to_string(),
        "live" => l.pick("sofort: bei jeder Verwendung neu gelesen", "immediately: read anew on every use").to_string(),
        "call" => l.pick("beim nächsten Aufruf des Befehls", "on the next call of the command").to_string(),
        "unused" => l.pick("– (wird noch nicht ausgewertet)", "– (not used yet)").to_string(),
        o => panic!("[{}] {}: unbekanntes reload {o}", k.section, k.key),
    };
    if reload_reports(src, k) {
        format!("{s}{}", l.pick("; `elager-cli server reload` meldet die Änderung", "; `elager-cli server reload` reports the change"))
    } else {
        s
    }
}

fn section_of<'a>(src: &'a Source, name: &str) -> Option<&'a Section> {
    src.section.iter().find(|s| s.name == name)
}

/// The settings page writes the default when it saves the elager.ini.
fn schema_default(k: &Key) -> Option<&'static str> {
    crate::settings::ELAGER
        .iter()
        .find(|p| p.section.eq_ignore_ascii_case(&k.section) && p.key.eq_ignore_ascii_case(&k.key))
        .map(|p| p.default)
        .filter(|d| !d.is_empty())
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

fn key_anchor(section: &str, key: &str) -> String {
    slug(&format!("{section} {key}"))
}

// ---------------------------------------------------------------------------
// Text markup
// ---------------------------------------------------------------------------

enum Block {
    Para(String),
    Bullets(Vec<String>),
    Numbered(Vec<String>),
    Code(String, Vec<String>),
}

fn numbered_item(l: &str) -> Option<&str> {
    let d = l.bytes().take_while(u8::is_ascii_digit).count();
    (d > 0 && l[d..].starts_with(". ")).then(|| &l[d + 2..])
}

fn blocks(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut code: Option<(String, Vec<String>)> = None;
    let mut open = false; // the last block takes continuation lines
    for line in text.lines() {
        if let Some((lang, lines)) = code.as_mut() {
            if line.trim() == "```" {
                out.push(Block::Code(std::mem::take(lang), std::mem::take(lines)));
                code = None;
            } else {
                lines.push(line.to_string());
            }
            continue;
        }
        let l = line.trim();
        if let Some(lang) = l.strip_prefix("```") {
            code = Some((lang.to_string(), Vec::new()));
            open = false;
            continue;
        }
        if l.is_empty() {
            open = false;
            continue;
        }
        if let Some(item) = l.strip_prefix("- ") {
            match out.last_mut() {
                Some(Block::Bullets(v)) if open => v.push(item.to_string()),
                _ => out.push(Block::Bullets(vec![item.to_string()])),
            }
            open = true;
            continue;
        }
        if let Some(item) = numbered_item(l) {
            match out.last_mut() {
                Some(Block::Numbered(v)) if open => v.push(item.to_string()),
                _ => out.push(Block::Numbered(vec![item.to_string()])),
            }
            open = true;
            continue;
        }
        match out.last_mut() {
            Some(Block::Para(p)) if open => {
                p.push(' ');
                p.push_str(l);
            }
            Some(Block::Bullets(v) | Block::Numbered(v)) if open => {
                let last = v.last_mut().expect("item");
                last.push(' ');
                last.push_str(l);
            }
            _ => out.push(Block::Para(l.to_string())),
        }
        open = true;
    }
    assert!(code.is_none(), "Codeblock nicht geschlossen: {text}");
    out
}

enum Inline {
    Text(String),
    Code(String),
    Bold(String),
    /// section, key
    Ref(String, String),
    /// text, target
    Link(String, String),
}

fn inlines(s: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut rest = s;
    let flush = |text: &mut String, out: &mut Vec<Inline>| {
        if !text.is_empty() {
            out.push(Inline::Text(std::mem::take(text)));
        }
    };
    while let Some(c) = rest.chars().next() {
        if c == '`' {
            if let Some(end) = rest[1..].find('`') {
                flush(&mut text, &mut out);
                out.push(Inline::Code(rest[1..1 + end].to_string()));
                rest = &rest[end + 2..];
                continue;
            }
        }
        if let Some(r) = rest.strip_prefix("**") {
            if let Some(end) = r.find("**") {
                flush(&mut text, &mut out);
                out.push(Inline::Bold(r[..end].to_string()));
                rest = &r[end + 2..];
                continue;
            }
        }
        if let Some(r) = rest.strip_prefix("[[") {
            if let Some(end) = r.find("]]") {
                let (sec, key) = r[..end].split_once(':').unwrap_or_else(|| panic!("Verweis ohne Doppelpunkt: [[{}]]", &r[..end]));
                flush(&mut text, &mut out);
                out.push(Inline::Ref(sec.to_string(), key.to_string()));
                rest = &r[end + 2..];
                continue;
            }
        }
        if c == '[' {
            if let Some(mid) = rest.find("](") {
                if let Some(end) = rest[mid..].find(')') {
                    flush(&mut text, &mut out);
                    out.push(Inline::Link(rest[1..mid].to_string(), rest[mid + 2..mid + end].to_string()));
                    rest = &rest[mid + end + 1..];
                    continue;
                }
            }
        }
        text.push(c);
        rest = &rest[c.len_utf8()..];
    }
    flush(&mut text, &mut out);
    out
}

fn md_inline(s: &str) -> String {
    let mut out = String::new();
    for i in inlines(s) {
        match i {
            Inline::Text(t) => out.push_str(&t),
            Inline::Code(c) => write!(out, "`{c}`").unwrap(),
            Inline::Bold(b) => write!(out, "**{b}**").unwrap(),
            Inline::Ref(s, k) => write!(out, "[`[{s}] {k}`](#{})", key_anchor(&s, &k)).unwrap(),
            Inline::Link(t, target) if target.starts_with('#') => write!(out, "[{t}]({target})").unwrap(),
            Inline::Link(t, target) => write!(out, "[{t}]({{{{< relref \"{target}\" >}}}})").unwrap(),
        }
    }
    out
}

/// Escapes text for roff (backslash; `-` in code as a real minus).
fn roff_escape(s: &str, code: bool) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\e"),
            '-' if code => out.push_str("\\-"),
            _ => out.push(c),
        }
    }
    out
}

fn roff_inline(s: &str) -> String {
    let mut out = String::new();
    for i in inlines(s) {
        match i {
            Inline::Text(t) => out.push_str(&roff_escape(&t, false)),
            Inline::Code(c) | Inline::Bold(c) => write!(out, "\\fB{}\\fR", roff_escape(&c, true)).unwrap(),
            Inline::Ref(s, k) => write!(out, "\\fB[{}] {}\\fR", roff_escape(&s, true), roff_escape(&k, true)).unwrap(),
            Inline::Link(t, _) => out.push_str(&roff_escape(&t, false)),
        }
    }
    out
}

/// One roff text line (a leading `.` or `'` would be a request).
fn roff_line(s: &str) -> String {
    if s.starts_with('.') || s.starts_with('\'') {
        format!("\\&{s}")
    } else {
        s.to_string()
    }
}

fn md_blocks(text: &str) -> String {
    let mut out = String::new();
    for b in blocks(text) {
        match b {
            Block::Para(p) => writeln!(out, "{}\n", md_inline(&p)).unwrap(),
            Block::Bullets(v) => {
                for i in v {
                    writeln!(out, "- {}", md_inline(&i)).unwrap();
                }
                out.push('\n');
            }
            Block::Numbered(v) => {
                for (n, i) in v.iter().enumerate() {
                    writeln!(out, "{}. {}", n + 1, md_inline(i)).unwrap();
                }
                out.push('\n');
            }
            Block::Code(lang, lines) => {
                writeln!(out, "```{lang}").unwrap();
                for l in lines {
                    writeln!(out, "{l}").unwrap();
                }
                out.push_str("```\n\n");
            }
        }
    }
    out
}

/// `para`: the request before each paragraph (`.PP`, or `.IP` inside a `.TP` entry).
fn roff_blocks(text: &str, para: &str) -> String {
    let mut out = String::new();
    for b in blocks(text) {
        match b {
            Block::Para(p) => {
                writeln!(out, "{para}").unwrap();
                writeln!(out, "{}", roff_line(&roff_inline(&p))).unwrap();
            }
            Block::Bullets(v) => {
                for i in v {
                    writeln!(out, ".IP \\(bu 2\n{}", roff_line(&roff_inline(&i))).unwrap();
                }
            }
            Block::Numbered(v) => {
                for (k, i) in v.iter().enumerate() {
                    writeln!(out, ".IP {}. 4\n{}", k + 1, roff_line(&roff_inline(i))).unwrap();
                }
            }
            Block::Code(_, lines) => {
                writeln!(out, "{para}\n.in +4n\n.EX").unwrap();
                for l in lines {
                    writeln!(out, "{}", roff_line(&roff_escape(&l, false))).unwrap();
                }
                writeln!(out, ".EE\n.in").unwrap();
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Per key: the facts as lines
// ---------------------------------------------------------------------------

fn default_text(k: &Key, l: Lang) -> String {
    let d = l.pick(&k.default_de, &k.default_en);
    if !d.is_empty() {
        return d.to_string();
    }
    if k.default.is_empty() {
        l.pick("leer", "empty").to_string()
    } else {
        format!("`{}`", k.default)
    }
}

fn see_also_item(s: &str, l: Lang) -> String {
    if let Some(p) = s.strip_prefix("page:") {
        let file = p.split('#').next().unwrap_or(p);
        let title = handbook_title(file);
        match l {
            Lang::De => format!("Handbuch: [{title}]({p})"),
            Lang::En => format!("handbook (German): [{title}]({p})"),
        }
    } else if let Some(m) = s.strip_prefix("man:") {
        format!("`{m}`")
    } else if let Some((sec, key)) = s.split_once(':') {
        format!("[[{sec}:{key}]]")
    } else {
        s.to_string()
    }
}

fn handbook_title(file: &str) -> String {
    let p = root().join("site/content/handbuch").join(file);
    let text = std::fs::read_to_string(&p).unwrap_or_else(|_| panic!("Handbuchseite {file} fehlt"));
    text.lines()
        .find_map(|l| l.strip_prefix("title:"))
        .map(|t| t.trim().trim_matches('"').to_string())
        .unwrap_or_else(|| panic!("{file}: kein title"))
}

/// (label, value in the markup) for the fact list of a key.
fn facts(src: &Source, k: &Key, l: Lang) -> Vec<(&'static str, String)> {
    let mut v = vec![
        (l.pick("Typ", "Type"), type_label(k, l).to_string()),
        (l.pick("Standard", "Default"), default_text(k, l)),
        (l.pick("Werte", "Values"), l.pick(&k.values_de, &k.values_en).to_string()),
        (l.pick("Liest", "Read by"), reader_label(k, l).to_string()),
        (l.pick("Wirksam", "Takes effect"), reload_label(src, k, l)),
    ];
    let mut opts = Vec::new();
    if !k.cli.is_empty() {
        opts.push(format!("{} `{}`", l.pick("Option", "option"), k.cli));
    }
    if !k.env.is_empty() {
        opts.push(format!("{} `{}`", l.pick("Umgebung", "environment"), k.env));
    }
    if !opts.is_empty() {
        v.push((l.pick("Kommandozeile", "Command line"), format!("{} ({})", opts.join(", "), l.pick("gehen der Datei vor", "take precedence over the file"))));
    }
    if k.secret {
        v.push((l.pick("Geheimnis", "Secret"), l.pick("ja – nie weitergeben, die Oberfläche zeigt nur, ob es gesetzt ist", "yes – never pass it on; the GUI only shows whether it is set").to_string()));
    }
    let mut writes = Vec::new();
    let w = l.pick(&k.writes_de, &k.writes_en);
    if !w.is_empty() {
        writes.push(w.to_string());
    }
    if let Some(d) = schema_default(k) {
        writes.push(match l {
            Lang::De => format!("Die Einstellungsseite schreibt beim Speichern `{}={d}`, wenn der Schlüssel fehlt.", k.key),
            Lang::En => format!("The settings page writes `{}={d}` when saving if the key is missing.", k.key),
        });
    }
    if !writes.is_empty() {
        v.push((l.pick("Schreibt ElagER", "Written by ElagER"), writes.join(" ")));
    }
    if !k.see_also.is_empty() {
        v.push((l.pick("Siehe auch", "See also"), k.see_also.iter().map(|s| see_also_item(s, l)).collect::<Vec<_>>().join(", ")));
    }
    v
}

fn example_lines(k: &Key) -> Vec<String> {
    let header = if k.example_section.is_empty() { &k.section } else { &k.example_section };
    let mut v = vec![format!("[{header}]")];
    v.extend(k.example.lines().map(str::to_string));
    v
}

fn ordered_sections<'a>(src: &'a Source, file: &str) -> Vec<&'a Section> {
    src.section.iter().filter(|s| s.file == file).collect()
}

fn keys_of<'a>(src: &'a Source, section: &str) -> Vec<&'a Key> {
    src.key.iter().filter(|k| k.section == section).collect()
}

// ---------------------------------------------------------------------------
// Handbook page (German)
// ---------------------------------------------------------------------------

fn render_md(src: &Source) -> String {
    let l = Lang::De;
    let mut o = String::new();
    o.push_str("---\n");
    o.push_str("title: \"elager.ini – Referenz\"\n");
    o.push_str("linkTitle: \"elager.ini – Referenz\"\n");
    o.push_str("weight: 85\n");
    o.push_str("kurz: \"Jeder Abschnitt und jeder Schlüssel der elager.ini: Bedeutung, Standard, erlaubte Werte, welches Programm ihn liest, wann eine Änderung wirkt, Beispiel.\"\n");
    o.push_str("description: \"Referenz der Einstellungsdatei elager.ini (ElageR.ini) von ElagER: Speicherort, Format, Vorrang von Kommandozeile und Umgebung, Neustart oder Reload, Geheimnisse und Dateirechte, alle Abschnitte und Schlüssel mit Standardwert und Beispiel, dazu [DB] der EleLa.ini.\"\n");
    o.push_str("---\n\n");
    writeln!(o, "<!-- Erzeugt aus {SOURCE} – nicht von Hand ändern. Neu erzeugen: {REGEN} -->\n").unwrap();
    o.push_str("Diese Seite beschreibt jeden Abschnitt und jeden Schlüssel der `elager.ini`. Dieselben Angaben stehen in der Handbuchseite `man elager.ini` (deutsch und englisch); beide entstehen aus einer Quelle im Quelltext (`docs/ini/elager-ini.toml`), und ein Test prüft, dass jeder Schlüssel, den das Programm liest, hier steht.\n\n");
    // overview
    o.push_str("## Übersicht {#uebersicht}\n\n");
    o.push_str("| Abschnitt | Schlüssel | Typ | Standard | Liest | Wirksam |\n|---|---|---|---|---|---|\n");
    for file in ["elager.ini", "EleLa.ini"] {
        for s in ordered_sections(src, file) {
            for k in keys_of(src, &s.name) {
                let sec = if file == "EleLa.ini" { format!("`[{}]` (EleLa.ini)", s.name) } else { format!("`[{}]`", s.name) };
                let def = if k.default.is_empty() { "–".to_string() } else { format!("`{}`", k.default) };
                let reader = match k.reader.as_str() {
                    "elager" => "elager",
                    "both" => "elager, elager-cli",
                    _ => "–",
                };
                let when = match k.reload.as_str() {
                    "restart" => "Neustart",
                    "reload" => "Reload",
                    "live" => "sofort",
                    "call" => "Aufruf",
                    _ => "–",
                };
                let kind = if k.secret { format!("{}, geheim", type_label(k, l)) } else { type_label(k, l).to_string() };
                writeln!(o, "| {sec} | [`{}`](#{}) | {kind} | {def} | {reader} | {when} |", k.key, key_anchor(&k.section, &k.key)).unwrap();
            }
        }
    }
    o.push('\n');
    for c in src.chapter.iter().filter(|c| c.place == "before") {
        writeln!(o, "## {} {{#{}}}\n", c.title_de, c.id).unwrap();
        o.push_str(&md_blocks(&c.text_de));
    }
    for file in ["elager.ini", "EleLa.ini"] {
        if file == "EleLa.ini" {
            o.push_str("## Von ElagER ausgewertete Schlüssel der EleLa.ini {#eleladatei}\n\n");
        }
        for s in ordered_sections(src, file) {
            let level = if file == "EleLa.ini" { "###" } else { "##" };
            writeln!(o, "{level} `[{}]` {{#{}}}\n", s.name, slug(&format!("abschnitt {}", s.name))).unwrap();
            o.push_str(&md_blocks(&s.text_de));
            let klevel = if file == "EleLa.ini" { "####" } else { "###" };
            for k in keys_of(src, &s.name) {
                writeln!(o, "{klevel} `{}` {{#{}}}\n", k.key, key_anchor(&k.section, &k.key)).unwrap();
                for (label, value) in facts(src, k, l) {
                    writeln!(o, "- **{label}:** {}", md_inline(&value)).unwrap();
                }
                o.push('\n');
                o.push_str(&md_blocks(&k.text_de));
                o.push_str("```ini\n");
                for line in example_lines(k) {
                    writeln!(o, "{line}").unwrap();
                }
                o.push_str("```\n\n");
            }
        }
    }
    for c in src.chapter.iter().filter(|c| c.place == "after") {
        writeln!(o, "## {} {{#{}}}\n", c.title_de, c.id).unwrap();
        o.push_str(&md_blocks(&c.text_de));
    }
    o.push_str("## Siehe auch {#siehe-auch}\n\n");
    o.push_str("- [Installation](");
    o.push_str("{{< relref \"installation.md#konfiguration\" >}}) – Konfiguration des Servers\n");
    o.push_str("- [Löschen, Sichern, Updates]({{< relref \"betrieb.md\" >}}) – was zur Datensicherung gehört\n");
    o.push_str("- [elager-cli]({{< relref \"elager-cli.md\" >}}) – die `elager-cli.ini` der Arbeitsplätze\n");
    o.push_str("- `man elager`, `man elager.ini`, `man elager-cli`\n");
    while o.ends_with("\n\n") {
        o.pop();
    }
    o
}

// ---------------------------------------------------------------------------
// Man pages
// ---------------------------------------------------------------------------

fn render_man(src: &Source, l: Lang) -> String {
    let mut o = String::new();
    o.push_str(".\\\" -*- coding: UTF-8 -*-\n");
    o.push_str(".\\\" SPDX-FileCopyrightText: 2026 ElagER contributors\n");
    o.push_str(".\\\" SPDX-License-Identifier: AGPL-3.0-only\n.\\\"\n");
    writeln!(o, ".\\\" {} {SOURCE}.", l.pick("Erzeugt aus", "Generated from")).unwrap();
    writeln!(o, ".\\\" {} {REGEN}", l.pick("Nicht von Hand ändern; neu erzeugen:", "Do not edit; regenerate:")).unwrap();
    writeln!(o, ".TH ELAGER.INI 5 {} \"{}\" \"{}\"", src.meta.date, src.meta.version, l.pick("Dateiformate", "File Formats")).unwrap();
    o.push_str(".nh\n.ad l\n");
    o.push_str(".SH NAME\n");
    writeln!(o, "elager.ini \\- {}", l.pick("Einstellungsdatei von ElagER (Werkstatt- und Verkaufsverwaltung für Elektrotechnik)", "settings file of ElagER (workshop and sales management for electrical engineering)")).unwrap();
    writeln!(o, ".SH {}", l.pick("ÜBERSICHT", "SYNOPSIS")).unwrap();
    o.push_str(".I /etc/elager/elager.ini\n");
    writeln!(o, "({})", l.pick("Server-Paket, mit --config", "server package, with --config").replace('-', "\\-")).unwrap();
    o.push_str(".br\n.I ~/.config/elager/ElageR.ini\n");
    writeln!(o, "({})", l.pick("Linux und andere Unix-Systeme", "Linux and other Unix systems")).unwrap();
    o.push_str(".br\n.I ~/Library/Application Support/ElageR/ElageR.ini\n(macOS)\n");
    o.push_str(".br\n.I %APPDATA%\\(rsElageR\\(rsElageR.ini\n(Windows)\n");
    writeln!(o, ".SH {}", l.pick("BESCHREIBUNG", "DESCRIPTION")).unwrap();
    o.push_str(&roff_blocks(
        l.pick(
            "Diese Seite beschreibt jeden Abschnitt und jeden Schlüssel der `elager.ini`. Sie entsteht wie die Handbuchseite „elager.ini – Referenz“ aus einer Quelle im Quelltext (`docs/ini/elager-ini.toml`).",
            "This page describes every section and key of the `elager.ini`. Like the (German) handbook page \"elager.ini – Referenz\" it is generated from one source in the sources (`docs/ini/elager-ini.toml`).",
        ),
        ".PP",
    ));
    for c in src.chapter.iter().filter(|c| c.place == "before") {
        writeln!(o, ".SH {}", l.pick(&c.title_de, &c.title_en).to_uppercase()).unwrap();
        o.push_str(&roff_blocks(l.pick(&c.text_de, &c.text_en), ".PP"));
    }
    writeln!(o, ".SH {}", l.pick("ABSCHNITTE UND SCHLÜSSEL", "SECTIONS AND KEYS")).unwrap();
    for file in ["elager.ini", "EleLa.ini"] {
        if file == "EleLa.ini" {
            writeln!(o, ".SH {}", l.pick("VON ELAGER AUSGEWERTETE SCHLÜSSEL DER EleLa.ini", "KEYS OF THE EleLa.ini EVALUATED BY ELAGER")).unwrap();
        }
        for s in ordered_sections(src, file) {
            writeln!(o, ".SS [{}]", roff_escape(&s.name, true)).unwrap();
            o.push_str(&roff_blocks(l.pick(&s.text_de, &s.text_en), ".PP"));
            for k in keys_of(src, &s.name) {
                writeln!(o, ".TP\n.B {}", roff_escape(&k.key, true)).unwrap();
                for (n, (label, value)) in facts(src, k, l).into_iter().enumerate() {
                    if n > 0 {
                        o.push_str(".br\n");
                    }
                    writeln!(o, "{}", roff_line(&format!("{label}: {}", roff_inline(&value)))).unwrap();
                }
                o.push_str(&roff_blocks(l.pick(&k.text_de, &k.text_en), ".IP"));
                writeln!(o, ".IP\n{}:\n.EX", l.pick("Beispiel", "Example")).unwrap();
                for line in example_lines(k) {
                    writeln!(o, "{}", roff_line(&roff_escape(&line, false))).unwrap();
                }
                o.push_str(".EE\n");
            }
        }
    }
    for c in src.chapter.iter().filter(|c| c.place == "after") {
        writeln!(o, ".SH {}", l.pick(&c.title_de, &c.title_en).to_uppercase()).unwrap();
        o.push_str(&roff_blocks(l.pick(&c.text_de, &c.text_en), ".PP"));
    }
    writeln!(o, ".SH {}", l.pick("SIEHE AUCH", "SEE ALSO")).unwrap();
    o.push_str(".BR elager (1),\n.BR elager\\-cli (1)\n");
    o
}

// ---------------------------------------------------------------------------
// Which keys the code reads
// ---------------------------------------------------------------------------

/// A key as (file, section, key); file "elager.ini" or "EleLa.ini".
type Found = BTreeSet<(String, String, String)>;

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).expect("src lesbar").flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The non-test code of a file, without line comments.
fn code_of(text: &str) -> String {
    let mut out = String::new();
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let t = l.trim();
        if t == "#[cfg(test)]" && lines.peek().is_some_and(|n| n.trim_start().starts_with("mod ") && n.trim_end().ends_with('{')) {
            break;
        }
        if t.starts_with("//") {
            continue;
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// Files with their non-test code, relative path with `/`.
fn sources() -> Vec<(String, String)> {
    let mut files = Vec::new();
    rust_files(&root().join("src"), &mut files);
    files.sort();
    files
        .into_iter()
        .filter(|p| !p.to_string_lossy().ends_with("_tests.rs"))
        .map(|p| {
            let rel = p.strip_prefix(root()).unwrap().to_string_lossy().replace('\\', "/");
            (rel, code_of(&std::fs::read_to_string(&p).unwrap()))
        })
        .collect()
}

#[derive(Debug, Clone)]
enum ConstVal {
    Str(String),
    Pair(String, String),
}

/// `const NAME: &str = "v";` and `const NAME: (&str, &str) = ("a", "b");` of a file.
fn consts_of(code: &str) -> Vec<(String, ConstVal)> {
    let mut out = Vec::new();
    for l in code.lines() {
        let t = l.trim();
        let Some(i) = t.find("const ") else { continue };
        let rest = &t[i + 6..];
        let Some((name, rest)) = rest.split_once(':') else { continue };
        let Some((ty, val)) = rest.split_once('=') else { continue };
        let (name, ty, val) = (name.trim(), ty.trim(), val.trim().trim_end_matches(';').trim());
        let lits = string_literals(val);
        if ty == "&str" && lits.len() == 1 && val.starts_with('"') {
            out.push((name.to_string(), ConstVal::Str(lits[0].clone())));
        } else if ty.replace(' ', "") == "(&str,&str)" && lits.len() == 2 {
            out.push((name.to_string(), ConstVal::Pair(lits[0].clone(), lits[1].clone())));
        }
    }
    out
}

fn string_literals(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find('"') {
        let r = &rest[i + 1..];
        let Some(j) = r.find('"') else { break };
        out.push(r[..j].to_string());
        rest = &r[j + 1..];
    }
    out
}

/// The arguments of the call whose `(` is at `open` (top level commas).
fn call_args(code: &str, open: usize) -> Option<Vec<String>> {
    let b = code.as_bytes();
    let (mut depth, mut i, mut start, mut in_str) = (0i32, open, open + 1, false);
    let mut args = Vec::new();
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                in_str = false;
            }
        } else {
            match c {
                b'"' => in_str = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        args.push(code[start..i].trim().to_string());
                        return Some(args.into_iter().filter(|a| !a.is_empty()).collect());
                    }
                }
                b',' if depth == 1 => {
                    args.push(code[start..i].trim().to_string());
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

#[derive(Debug, PartialEq)]
enum Arg {
    Lit(String),
    /// a variable or expression the scanner cannot read
    Dynamic(String),
}

/// Sections given by variables, per file.
const SECTION_VARS: &[(&str, &str, &str)] = &[("src/aichat.rs", "sec", "KI <Name>"), ("src/mail.rs", "section", "Mail.<Kurzname>")];

/// Helpers reading one section: (file, function, section).
const SECTION_HELPERS: &[(&str, &str, &str)] = &[("src/mail.rs", "value", "Mail")];

/// Files that read another ini (`elager-cli.ini`), not the elager.ini.
const OTHER_INI: &[&str] = &["src/bin/elager-cli/paths.rs"];

struct Consts(Vec<(String, String, ConstVal)>);

impl Consts {
    fn find(&self, file: &str, path: &str) -> Option<&ConstVal> {
        let segs: Vec<&str> = path.split("::").collect();
        let name = segs.last()?;
        let want_file = match segs.len() {
            1 => file.to_string(),
            _ => {
                let m = segs[segs.len() - 2];
                let a = format!("src/{m}.rs");
                if self.0.iter().any(|(f, _, _)| *f == a) {
                    a
                } else {
                    format!("src/{m}/mod.rs")
                }
            }
        };
        self.0.iter().find(|(f, n, _)| *f == want_file && n == name).map(|(_, _, v)| v)
    }
}

fn resolve(consts: &Consts, file: &str, arg: &str, section_pos: bool) -> Arg {
    let a = arg.trim().trim_start_matches('&').trim();
    if a.starts_with('"') {
        return Arg::Lit(string_literals(a).into_iter().next().unwrap_or_default());
    }
    if let Some(inner) = a.strip_prefix("format!(") {
        let lit = string_literals(inner).into_iter().next().unwrap_or_default();
        let lit = lit.replace("{n}", "<N>");
        return if lit.contains('{') { Arg::Dynamic(a.to_string()) } else { Arg::Lit(lit) };
    }
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':');
    if let Some((path, idx)) = a.rsplit_once('.') {
        if (idx == "0" || idx == "1") && ident(path) {
            if let Some(ConstVal::Pair(s, k)) = consts.find(file, path) {
                return Arg::Lit(if idx == "0" { s.clone() } else { k.clone() });
            }
        }
    }
    if ident(a) {
        if let Some(ConstVal::Str(v)) = consts.find(file, a) {
            return Arg::Lit(v.clone());
        }
        if section_pos {
            if let Some((_, _, s)) = SECTION_VARS.iter().find(|(f, v, _)| *f == file && *v == a) {
                return Arg::Lit(s.to_string());
            }
        }
    }
    Arg::Dynamic(a.to_string())
}

/// The keys the code reads, and the calls the scanner could not attribute.
fn scan() -> (Found, Vec<String>) {
    let srcs = sources();
    let consts = Consts(srcs.iter().flat_map(|(f, c)| consts_of(c).into_iter().map(move |(n, v)| (f.clone(), n, v))).collect());
    let mut found = Found::new();
    let mut unknown = Vec::new();
    for (file, code) in &srcs {
        if OTHER_INI.contains(&file.as_str()) {
            continue;
        }
        let ini = if file == "src/config.rs" { "EleLa.ini" } else { "elager.ini" };
        let mut add = |s: &str, k: &str| {
            found.insert((ini.to_string(), s.to_string(), k.to_string()));
        };
        // a file's SECTION with its KEY_* consts
        let cs = consts_of(code);
        if let Some(ConstVal::Str(sec)) = cs.iter().find(|(n, _)| n == "SECTION").map(|(_, v)| v) {
            for (n, v) in &cs {
                if let (true, ConstVal::Str(k)) = (n.starts_with("KEY_"), v) {
                    add(sec, k);
                }
            }
        }
        // calls
        let bytes = code.as_bytes();
        let mut i = 0;
        while let Some(pos) = code[i..].find('(').map(|p| p + i) {
            i = pos + 1;
            let name_start = code[..pos].char_indices().rev().find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_')).map(|(p, c)| p + c.len_utf8()).unwrap_or(0);
            let name = &code[name_start..pos];
            if name.is_empty() {
                continue;
            }
            let dotted = name_start > 0 && bytes[name_start - 1] == b'.';
            let is_fn_def = code[..name_start].trim_end().ends_with("fn");
            let Some(args) = call_args(code, pos) else { continue };
            let (sec_arg, key_arg) = match (name, dotted, args.len()) {
                ("get" | "flag" | "list", true, 2) => (args[0].clone(), args[1].clone()),
                (_, false, 3) if !is_fn_def && args[0].trim_start_matches('&') == "ini" => (args[1].clone(), args[2].clone()),
                (_, false, 2) if !is_fn_def && args[0].trim_start_matches('&') == "ini" => match SECTION_HELPERS.iter().find(|(f, n, _)| f == file && *n == name) {
                    Some((_, _, s)) => (format!("\"{s}\""), args[1].clone()),
                    None => continue,
                },
                _ => continue,
            };
            let key = resolve(&consts, file, &key_arg, false);
            let sec = resolve(&consts, file, &sec_arg, true);
            match (sec, key) {
                (Arg::Lit(s), Arg::Lit(k)) => add(&s, &k),
                (_, Arg::Dynamic(_)) => {}
                (Arg::Dynamic(s), Arg::Lit(k)) => unknown.push(format!("{file}: {name}({s}, \"{k}\")")),
            }
        }
    }
    (found, unknown)
}

/// `written` is the key `template` (`<N>` stands for a number).
fn key_matches(template: &str, written: &str) -> bool {
    match template.split_once("<N>") {
        None => same(template, written),
        Some((pre, post)) => {
            let w = written.to_ascii_lowercase();
            let (pre, post) = (pre.to_ascii_lowercase(), post.to_ascii_lowercase());
            w.len() > pre.len() + post.len()
                && w.starts_with(&pre)
                && w.ends_with(&post)
                && w[pre.len()..w.len() - post.len()].bytes().all(|b| b.is_ascii_digit())
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

fn generated(src: &Source) -> Vec<(&'static str, String)> {
    vec![(OUT_MD, render_md(src) + "\n"), (OUT_MAN_DE, render_man(src, Lang::De)), (OUT_MAN_EN, render_man(src, Lang::En))]
}

#[test]
fn generated_files_up_to_date() {
    let src = load();
    let write = std::env::var_os("ELAGER_INIDOC_WRITE").is_some();
    let mut stale = Vec::new();
    for (path, text) in generated(&src) {
        let p = root().join(path);
        if std::fs::read_to_string(&p).ok().as_deref() != Some(text.as_str()) {
            if write {
                std::fs::write(&p, &text).unwrap();
            } else {
                stale.push(path);
            }
        }
    }
    assert!(stale.is_empty(), "veraltet: {} – aus {SOURCE} neu erzeugen mit: {REGEN}", stale.join(", "));
}

#[test]
fn source_is_consistent() {
    let src = load();
    let mut errs = Vec::new();
    for s in &src.section {
        if !["elager.ini", "EleLa.ini"].contains(&s.file.as_str()) {
            errs.push(format!("[{}]: file {}", s.name, s.file));
        }
    }
    for c in &src.chapter {
        if !["before", "after"].contains(&c.place.as_str()) {
            errs.push(format!("Kapitel {}: place {}", c.id, c.place));
        }
    }
    let mut seen = BTreeSet::new();
    for k in &src.key {
        let id = format!("[{}] {}", k.section, k.key);
        if !seen.insert(id.to_lowercase()) {
            errs.push(format!("{id} doppelt"));
        }
        if section_of(&src, &k.section).is_none() {
            errs.push(format!("{id}: Abschnitt fehlt unter [[section]]"));
        }
        if !TYPES.iter().any(|t| t.0 == k.kind) {
            errs.push(format!("{id}: type {}", k.kind));
        }
        if !READERS.iter().any(|r| r.0 == k.reader) {
            errs.push(format!("{id}: reader {}", k.reader));
        }
        if !RELOADS.contains(&k.reload.as_str()) {
            errs.push(format!("{id}: reload {}", k.reload));
        }
        if reload_reports(&src, k) && k.reload != "restart" {
            errs.push(format!("{id}: der Reload meldet eine Änderung als „Neustart nötig“, dokumentiert ist reload = {}", k.reload));
        }
        if k.example.trim().is_empty() || k.text_de.trim().is_empty() || k.text_en.trim().is_empty() || k.values_de.is_empty() || k.values_en.is_empty() {
            errs.push(format!("{id}: Beispiel, Text oder Werte fehlen"));
        }
        if k.default_de.is_empty() != k.default_en.is_empty() || k.writes_de.is_empty() != k.writes_en.is_empty() {
            errs.push(format!("{id}: de und en nicht beide gesetzt"));
        }
        if k.secret && !k.example.contains('<') {
            errs.push(format!("{id}: Geheimnis mit echtem Wert im Beispiel? Platzhalter <…> verwenden"));
        }
        if !k.example.lines().all(|l| l.split_once('=').is_some_and(|(a, _)| key_matches(&k.key, a.trim()))) {
            errs.push(format!("{id}: Beispiel muss nur {}=… enthalten", k.key));
        }
    }
    // every [[Section:Key]] and page: link resolves
    let mut texts: Vec<String> = Vec::new();
    for c in &src.chapter {
        texts.extend([c.text_de.clone(), c.text_en.clone()]);
    }
    for s in &src.section {
        texts.extend([s.text_de.clone(), s.text_en.clone()]);
    }
    for k in &src.key {
        texts.extend([k.text_de.clone(), k.text_en.clone(), k.values_de.clone(), k.values_en.clone(), k.default_de.clone(), k.default_en.clone(), k.writes_de.clone(), k.writes_en.clone()]);
        texts.extend(k.see_also.iter().map(|s| see_also_item(s, Lang::De)));
    }
    for t in &texts {
        for i in inlines(t) {
            match i {
                Inline::Ref(s, k) if !src.key.iter().any(|x| x.section == s && x.key == k) => errs.push(format!("Verweis [[{s}:{k}]] ins Leere")),
                Inline::Link(_, target) if !target.starts_with('#') => {
                    let file = target.split('#').next().unwrap_or("");
                    if !root().join("site/content/handbuch").join(file).is_file() {
                        errs.push(format!("Link auf fehlende Handbuchseite {target}"));
                    }
                }
                Inline::Link(_, target) => {
                    let id = &target[1..];
                    if !src.chapter.iter().any(|c| c.id == id) {
                        errs.push(format!("Link auf fehlendes Kapitel {target}"));
                    }
                }
                Inline::Text(x) if x.contains('<') => errs.push(format!("„<“ außerhalb von `…` (Hugo verschluckt es): {x}")),
                _ => {}
            }
        }
    }
    // anchors of the handbook page are unique
    let md = render_md(&src);
    let mut ids = BTreeSet::new();
    for id in md.split("{#").skip(1).filter_map(|r| r.split_once('}')).map(|(a, _)| a) {
        if !ids.insert(id) {
            errs.push(format!("Anker #{id} doppelt"));
        }
    }
    assert!(errs.is_empty(), "{SOURCE}:\n{}", errs.join("\n"));
}

#[test]
fn every_read_key_is_documented_and_every_documented_key_is_read() {
    let src = load();
    let (mut found, unknown) = scan();
    assert!(unknown.is_empty(), "Abschnitt nicht zuzuordnen (SECTION_VARS/SECTION_HELPERS in src/inidoc.rs ergänzen):\n{}", unknown.join("\n"));
    // the scanner must see the well-known reads (guards against a broken scanner)
    for (s, k) in [("Server", "Bind"), ("KI <Name>", "Modell<N>.Rollen"), ("Mail.<Kurzname>", "IMAPServer"), ("Mail", "Antwortabruf"), ("KI", "BelegeKontext"), ("KiCad", "HttpIntern"), ("Server", "CliSitzung")] {
        assert!(found.iter().any(|(_, a, b)| same(a, s) && same(b, k)), "Scanner findet [{s}] {k} nicht mehr");
    }
    assert!(found.iter().any(|(f, a, b)| f == "EleLa.ini" && same(a, "DB") && same(b, "Password")), "Scanner findet [DB] Password nicht mehr");
    // the settings page reads and writes its schema
    for p in crate::settings::ELAGER {
        found.insert(("elager.ini".into(), p.section.into(), p.key.into()));
    }
    for p in crate::settings::ELELA.iter().filter(|p| p.elager) {
        found.insert(("EleLa.ini".into(), p.section.into(), p.key.into()));
    }
    let file_of = |k: &Key| section_of(&src, &k.section).map(|s| s.file.clone()).unwrap_or_default();
    let mut missing: Vec<String> = found
        .iter()
        .filter(|(f, s, k)| !src.key.iter().any(|d| file_of(d) == *f && same(&d.section, s) && same(&d.key, k)))
        .map(|(f, s, k)| format!("{f}: [{s}] {k}"))
        .collect();
    missing.sort();
    assert!(missing.is_empty(), "Im Code gelesen, aber nicht in {SOURCE} beschrieben:\n{}", missing.join("\n"));
    let srcs = sources();
    let mut unread = Vec::new();
    for d in &src.key {
        if found.iter().any(|(f, s, k)| *f == file_of(d) && same(&d.section, s) && same(&d.key, k)) {
            continue;
        }
        let lit = format!("\"{}\"", d.key);
        let mentioned = !d.code.is_empty() && d.code.iter().all(|c| srcs.iter().any(|(f, code)| f == c && code.contains(&lit)));
        if !mentioned {
            unread.push(format!("[{}] {}", d.section, d.key));
        }
    }
    assert!(unread.is_empty(), "In {SOURCE} beschrieben, aber von keinem Code mehr gelesen (oder `code` fehlt):\n{}", unread.join("\n"));
}

#[test]
fn markup_renders() {
    assert_eq!(md_inline("a [[Server:Token]] `x`"), "a [`[Server] Token`](#server-token) `x`");
    assert_eq!(md_inline("[I](installation.md#k)"), "[I]({{< relref \"installation.md#k\" >}})");
    assert_eq!(roff_inline("`--bind` a\\b"), "\\fB\\-\\-bind\\fR a\\eb");
    assert_eq!(roff_line(".x"), "\\&.x");
    assert_eq!(key_anchor("KI <Name>", "Modell<N>.Rollen"), "ki-name-modell-n-rollen");
    let b = blocks("p1\nweiter\n\n- a\n- b\n\n1. x\n2. y\n```ini\n[A]\n```");
    assert!(matches!(&b[..], [Block::Para(p), Block::Bullets(v), Block::Numbered(n), Block::Code(l, c)] if p == "p1 weiter" && v.len() == 2 && n.len() == 2 && l == "ini" && c.len() == 1));
}
