// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! A small reader and writer for KiCad's S-expression files, as far as the
//! library tables (`sym-lib-table`, `fp-lib-table`) need it.
//!
//! - **Reading** gives a tree of atoms (`name`, `7`, `${KICAD9_SYMBOL_DIR}/x`),
//!   quoted strings (escapes decoded like KiCad's lexer: `\"`, `\\`, `\a`,
//!   `\b`, `\f`, `\n`, `\r`, `\t`, `\v`, `\xNN`, octal `\NNN`) and lists,
//!   plus the byte positions of the top-level list's children and of its
//!   closing parenthesis. Anything unbalanced, a second top-level form, an
//!   unterminated string or a `#` comment line (KiCad's tables have none) is an
//!   error: a file that is not understood is never changed.
//! - **Writing** emits KiCad's own layout for a lib-table entry
//!   (`(lib (name "x")(type "KiCad")(uri "…")(options "")(descr "…"))`).
//!
//! Changing a table never re-emits the whole file: new entries are inserted
//! before the closing parenthesis of the top-level list (found by the reader),
//! and an entry is removed by cutting out exactly its own bytes (with its line
//! when it stands alone on one), so every other byte the user or KiCad wrote
//! stays as it was.

use anyhow::{bail, Result};

/// One node of an S-expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sexp {
    /// an unquoted token
    Atom(String),
    /// a quoted string (decoded)
    Str(String),
    List(Vec<Sexp>),
}

impl Sexp {
    /// The text of an atom or string.
    pub fn text(&self) -> Option<&str> {
        match self {
            Sexp::Atom(s) | Sexp::Str(s) => Some(s),
            Sexp::List(_) => None,
        }
    }
    /// The children of a list (empty for atoms).
    pub fn items(&self) -> &[Sexp] {
        match self {
            Sexp::List(v) => v,
            _ => &[],
        }
    }
    /// The head atom of a list: `lib` for `(lib …)`.
    pub fn head(&self) -> Option<&str> {
        self.items().first().and_then(|h| match h {
            Sexp::Atom(s) => Some(s.as_str()),
            _ => None,
        })
    }
    /// The value of the field `(key value)` among the children of this list.
    pub fn field(&self, key: &str) -> Option<&str> {
        self.items().iter().find(|c| c.head() == Some(key)).and_then(|c| c.items().get(1)).and_then(Sexp::text)
    }
}

/// The top-level form of a file and where its parts are.
#[derive(Debug, Clone)]
pub struct Doc {
    pub root: Sexp,
    /// byte offset of each child of the top-level list (after its head)
    pub child_starts: Vec<usize>,
    /// byte offset just after each of these children
    pub child_ends: Vec<usize>,
    /// byte offset of the top-level list's closing `)`
    pub close: usize,
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

/// Whitespace for KiCad's lexer: also the vertical tab.
fn is_ws(b: u8) -> bool {
    b.is_ascii_whitespace() || b == 0x0b
}

impl Reader<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.b.len() && is_ws(self.b[self.pos]) {
            self.pos += 1;
        }
    }

    fn line(&self) -> usize {
        self.b[..self.pos.min(self.b.len())].iter().filter(|c| **c == b'\n').count() + 1
    }

    /// One node at the current position; `starts` collects the offsets of the
    /// children when this is the top-level list.
    fn node(&mut self, depth: usize, mut spans: Option<&mut (Vec<usize>, Vec<usize>)>, close: &mut usize) -> Result<Sexp> {
        if depth > 256 {
            bail!("zu tief verschachtelt (Zeile {})", self.line());
        }
        self.skip_ws();
        match self.b.get(self.pos) {
            None => bail!("unerwartetes Dateiende"),
            Some(b'(') => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_ws();
                    match self.b.get(self.pos) {
                        None => bail!("Klammer nicht geschlossen (Datei endet vorher)"),
                        Some(b')') => {
                            if spans.is_some() {
                                *close = self.pos;
                            }
                            self.pos += 1;
                            return Ok(Sexp::List(items));
                        }
                        Some(_) => {
                            let child = !items.is_empty();
                            if let Some(s) = spans.as_deref_mut().filter(|_| child) {
                                s.0.push(self.pos);
                            }
                            let mut ignored = 0;
                            items.push(self.node(depth + 1, None, &mut ignored)?);
                            if let Some(s) = spans.as_deref_mut().filter(|_| child) {
                                s.1.push(self.pos);
                            }
                        }
                    }
                }
            }
            Some(b')') => bail!("überzählige schließende Klammer (Zeile {})", self.line()),
            Some(b'"') => {
                self.pos += 1;
                let mut out = Vec::new();
                loop {
                    match self.b.get(self.pos) {
                        None => bail!("Zeichenkette nicht abgeschlossen"),
                        Some(b'"') => {
                            self.pos += 1;
                            break;
                        }
                        Some(b'\\') => {
                            let c = *self.b.get(self.pos + 1).ok_or_else(|| anyhow::anyhow!("Zeichenkette nicht abgeschlossen"))?;
                            self.pos += 2;
                            let digits = |r: &mut Self, radix: u32, max: usize| -> Option<u8> {
                                let start = r.pos;
                                while r.pos < r.b.len() && r.pos - start < max && (r.b[r.pos] as char).is_digit(radix) {
                                    r.pos += 1;
                                }
                                (r.pos > start).then(|| u32::from_str_radix(std::str::from_utf8(&r.b[start..r.pos]).unwrap_or("0"), radix).unwrap_or(0) as u8)
                            };
                            match c {
                                b'a' => out.push(0x07),
                                b'b' => out.push(0x08),
                                b'f' => out.push(0x0c),
                                b'n' => out.push(b'\n'),
                                b'r' => out.push(b'\r'),
                                b't' => out.push(b'\t'),
                                b'v' => out.push(0x0b),
                                b'x' => match digits(self, 16, 2) {
                                    Some(v) => out.push(v),
                                    None => out.push(b'x'),
                                },
                                b'0'..=b'7' => {
                                    self.pos -= 1;
                                    out.push(digits(self, 8, 3).unwrap_or(0));
                                }
                                other => out.push(other),
                            }
                        }
                        Some(c) => {
                            out.push(*c);
                            self.pos += 1;
                        }
                    }
                }
                Ok(Sexp::Str(String::from_utf8(out).map_err(|_| anyhow::anyhow!("kein UTF-8"))?))
            }
            Some(b'#') if self.pos == 0 || self.b[..self.pos].iter().rev().take_while(|c| **c != b'\n').all(|c| is_ws(*c)) => {
                bail!("Kommentarzeile (#) in Zeile {} – wird nicht unterstützt", self.line())
            }
            Some(_) => {
                let start = self.pos;
                while self.pos < self.b.len() && !is_ws(self.b[self.pos]) && !matches!(self.b[self.pos], b'(' | b')' | b'"') {
                    self.pos += 1;
                }
                Ok(Sexp::Atom(String::from_utf8(self.b[start..self.pos].to_vec()).map_err(|_| anyhow::anyhow!("kein UTF-8"))?))
            }
        }
    }
}

/// Reads a file with exactly one top-level list.
pub fn parse(text: &str) -> Result<Doc> {
    let mut r = Reader { b: text.trim_start_matches('\u{feff}').as_bytes(), pos: 0 };
    let bom = text.len() - text.trim_start_matches('\u{feff}').len();
    r.skip_ws();
    if r.b.get(r.pos) != Some(&b'(') {
        bail!("Datei beginnt nicht mit einer Liste");
    }
    let mut spans = (Vec::new(), Vec::new());
    let mut close = 0;
    let root = r.node(0, Some(&mut spans), &mut close)?;
    r.skip_ws();
    if r.pos != r.b.len() {
        bail!("Text nach dem Ende der Liste (Zeile {})", r.line());
    }
    Ok(Doc { root, child_starts: spans.0.into_iter().map(|s| s + bom).collect(), child_ends: spans.1.into_iter().map(|s| s + bom).collect(), close: close + bom })
}

/// Whether `s` can be written without quotes.
fn plain(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'(' | b')' | b'"' | b'\\'))
}

/// A quoted string with KiCad's escapes.
pub fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// One node in KiCad's compact layout: children separated by a space, but
/// a list directly after a list without one (`(name "x")(type "KiCad")`).
pub fn emit(n: &Sexp) -> String {
    match n {
        Sexp::Atom(s) if plain(s) => s.clone(),
        Sexp::Atom(s) | Sexp::Str(s) => quote(s),
        Sexp::List(items) => {
            let mut o = String::from("(");
            for (i, c) in items.iter().enumerate() {
                if i > 0 && !(matches!(c, Sexp::List(_)) && matches!(items[i - 1], Sexp::List(_))) {
                    o.push(' ');
                }
                o.push_str(&emit(c));
            }
            o.push(')');
            o
        }
    }
}

/// A whole document: the head line, then every child on its own line,
/// indented by two spaces (the layout of KiCad's tables).
/// (Used by the round-trip tests; changes to a table only insert lines.)
#[allow(dead_code)]
pub fn emit_doc(root: &Sexp) -> String {
    let items = root.items();
    let mut o = String::from("(");
    if let Some(h) = items.first() {
        o.push_str(&emit(h));
    }
    for c in items.iter().skip(1) {
        o.push_str("\n  ");
        o.push_str(&emit(c));
    }
    o.push_str("\n)\n");
    o
}

/// One entry of a library table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibEntry {
    pub name: String,
    pub uri: String,
    pub kind: String,
    pub descr: String,
}

impl LibEntry {
    pub fn to_sexp(&self) -> Sexp {
        let f = |k: &str, v: &str| Sexp::List(vec![Sexp::Atom(k.into()), Sexp::Str(v.into())]);
        Sexp::List(vec![Sexp::Atom("lib".into()), f("name", &self.name), f("type", &self.kind), f("uri", &self.uri), f("options", ""), f("descr", &self.descr)])
    }
}

/// The `(lib …)` entries of a table: (nickname, URI).
/// (Used by the tests; setup reads the entries with their positions.)
#[allow(dead_code)]
pub fn lib_entries(doc: &Doc) -> Vec<(String, String)> {
    doc.root.items().iter().filter(|c| c.head() == Some("lib")).filter_map(|c| Some((c.field("name")?.to_string(), c.field("uri").unwrap_or("").to_string()))).collect()
}

/// `text` (a table read into `doc`) with `add` inserted before the closing
/// parenthesis of the top-level list, each on its own line, indented like the
/// last existing entry (two spaces when there is none). Everything else stays
/// byte for byte.
pub fn insert_entries(text: &str, doc: &Doc, add: &[LibEntry]) -> String {
    if add.is_empty() {
        return text.to_string();
    }
    let indent = doc
        .child_starts
        .last()
        .map(|&s| {
            let line_start = text[..s].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let ws = &text[line_start..s];
            if !ws.is_empty() && ws.chars().all(|c| c == ' ' || c == '\t') {
                ws.to_string()
            } else {
                "  ".to_string()
            }
        })
        .unwrap_or_else(|| "  ".to_string());
    // the file's own line ending (CRLF tables from Windows stay CRLF)
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let before = text[..doc.close].trim_end_matches([' ', '\t', '\r', '\n']);
    let mut o = String::with_capacity(text.len() + add.len() * 160);
    o.push_str(before);
    for e in add {
        o.push_str(nl);
        o.push_str(&indent);
        o.push_str(&emit(&e.to_sexp()));
    }
    o.push_str(nl);
    o.push_str(&text[doc.close..]);
    o
}

/// `text` (a table read into `doc`) without the top-level children at the
/// item indices `remove` (1 = the first child after the head, as in
/// `doc.root.items()`). An entry alone on its line goes with its indentation
/// and its line ending (`\n` or `\r\n`); one sharing a line goes with the
/// blanks after it (or, at the end of a line, before it). Every other byte
/// stays as it was.
pub fn remove_entries(text: &str, doc: &Doc, remove: &[usize]) -> String {
    let b = text.as_bytes();
    let hblank = |c: u8| c == b' ' || c == b'\t';
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    for &i in remove {
        let (Some(&s), Some(&e)) = (i.checked_sub(1).and_then(|k| doc.child_starts.get(k)), i.checked_sub(1).and_then(|k| doc.child_ends.get(k))) else { continue };
        let line_start = text[..s].rfind('\n').map(|p| p + 1).unwrap_or(0);
        let alone_before = line_start > 0 && b[line_start..s].iter().all(|c| hblank(*c));
        let mut j = e;
        while j < b.len() && hblank(b[j]) {
            j += 1;
        }
        let eol = if text[j..].starts_with("\r\n") {
            Some(2)
        } else if text[j..].starts_with('\n') {
            Some(1)
        } else {
            None
        };
        cuts.push(match eol {
            Some(n) if alone_before => (line_start, j + n),
            Some(_) => {
                let mut k = s;
                while k > line_start && hblank(b[k - 1]) {
                    k -= 1;
                }
                (k, e)
            }
            None => (s, j),
        });
    }
    cuts.sort();
    let mut o = String::with_capacity(text.len());
    let mut at = 0;
    for (s, e) in cuts {
        if s > at {
            o.push_str(&text[at..s]);
        }
        at = at.max(e);
    }
    o.push_str(&text[at..]);
    o
}

/// `text` (a table read into `doc`) with the value of the field `(key …)` of
/// the top-level child at item index `index` replaced by `value` (quoted);
/// every other byte – the entry's other fields, its place, the rest of the
/// file – stays as it was. None when there is no such child or field.
pub fn replace_field(text: &str, doc: &Doc, index: usize, key: &str, value: &str) -> Option<String> {
    let k = index.checked_sub(1)?;
    let (s, e) = (*doc.child_starts.get(k)?, *doc.child_ends.get(k)?);
    let child = parse(&text[s..e]).ok()?;
    let f = child.root.items().iter().position(|c| c.head() == Some(key))?.checked_sub(1)?;
    let (fs, fe) = (s + child.child_starts[f], s + child.child_ends[f]);
    let field = parse(&text[fs..fe]).ok()?;
    let (vs, ve) = (fs + *field.child_starts.first()?, fs + *field.child_ends.first()?);
    Some(format!("{}{}{}", &text[..vs], quote(value), &text[ve..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sym-lib-table as KiCad 8/9 writes it.
    const KICAD9: &str = r#"(sym_lib_table
  (version 7)
  (lib (name "4xxx")(type "KiCad")(uri "${KICAD9_SYMBOL_DIR}/4xxx.kicad_sym")(options "")(descr "4xxx series symbols"))
  (lib (name "Audio")(type "KiCad")(uri "${KICAD9_SYMBOL_DIR}/Audio.kicad_sym")(options "")(descr "Audio related symbols"))
  (lib (name "Mein \"Zeug\"")(type "KiCad")(uri "/home/a/My Libs/x.kicad_sym")(options "")(descr "C:\\Pfad\nzwei"))
)
"#;

    /// The older unquoted style of KiCad 5/6, with a fp table's `(version …)` missing.
    const KICAD5: &str = "(fp_lib_table\n\t(lib (name Audio_Module)(type KiCad)(uri ${KISYSMOD}/Audio_Module.pretty)(options \"\")(descr \"Audio Module footprints\"))\n\t(lib (name Battery)(type KiCad)(uri ${KISYSMOD}/Battery.pretty)(options \"\")(descr \"\"))\n)\n";

    #[test]
    fn reads_real_tables() {
        let d = parse(KICAD9).unwrap();
        assert_eq!(d.root.head(), Some("sym_lib_table"));
        let e = lib_entries(&d);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0], ("4xxx".to_string(), "${KICAD9_SYMBOL_DIR}/4xxx.kicad_sym".to_string()));
        assert_eq!(e[2].0, "Mein \"Zeug\"");
        assert_eq!(d.root.items()[4].field("descr"), Some("C:\\Pfad\nzwei"));
        assert_eq!(&KICAD9[d.close..], ")\n");
        assert_eq!(d.child_starts.len(), 4);
        assert!(KICAD9[d.child_starts[0]..].starts_with("(version 7)"));
        let d = parse(KICAD5).unwrap();
        assert_eq!(lib_entries(&d)[1], ("Battery".to_string(), "${KISYSMOD}/Battery.pretty".to_string()));
    }

    #[test]
    fn round_trip() {
        for t in [KICAD9, KICAD5, "(sym_lib_table)", "(sym_lib_table\n  (version 7)\n)\n"] {
            let d = parse(t).unwrap();
            // emitted and read again: the same tree
            let again = parse(&emit_doc(&d.root)).unwrap();
            assert_eq!(again.root, d.root, "{t}");
            let one = parse(&emit(&d.root)).unwrap();
            assert_eq!(one.root, d.root, "{t}");
        }
        // KiCad's own layout of an entry comes out exactly
        let line = "(lib (name \"4xxx\")(type \"KiCad\")(uri \"${KICAD9_SYMBOL_DIR}/4xxx.kicad_sym\")(options \"\")(descr \"4xxx series symbols\"))";
        let d = parse(&format!("(t\n  {line}\n)")).unwrap();
        assert_eq!(emit(&d.root.items()[1]), line);
        // escapes both ways
        let s = Sexp::Str("a\"b\\c\nd\te".into());
        assert_eq!(parse(&format!("(x {})", emit(&s))).unwrap().root.items()[1], s);
    }

    #[test]
    fn inserting_keeps_everything_else() {
        let d = parse(KICAD9).unwrap();
        let e = LibEntry { name: "ElageR_Eigen".into(), uri: "${ELAGER_LIB}/sym/Eigen.kicad_sym".into(), kind: "KiCad".into(), descr: "ElageR-Bibliothek".into() };
        let out = insert_entries(KICAD9, &d, std::slice::from_ref(&e));
        // the old text is a prefix (up to the closing parenthesis), the end stays
        assert!(out.starts_with(KICAD9[..d.close].trim_end()));
        assert!(out.ends_with("\n)\n"));
        assert!(out.contains("\n  (lib (name \"ElageR_Eigen\")(type \"KiCad\")(uri \"${ELAGER_LIB}/sym/Eigen.kicad_sym\")(options \"\")(descr \"ElageR-Bibliothek\"))\n)"));
        let d2 = parse(&out).unwrap();
        let mut want = d.root.items().to_vec();
        want.push(e.to_sexp());
        assert_eq!(d2.root, Sexp::List(want));
        // tab-indented tables get a tab, empty ones two spaces
        let out = insert_entries(KICAD5, &parse(KICAD5).unwrap(), std::slice::from_ref(&e));
        assert!(out.contains("\n\t(lib (name \"ElageR_Eigen\")"), "{out}");
        let out = insert_entries("(sym_lib_table)", &parse("(sym_lib_table)").unwrap(), std::slice::from_ref(&e));
        assert_eq!(parse(&out).unwrap().root.items().len(), 2);
        assert!(out.starts_with("(sym_lib_table\n  (lib "), "{out}");
        // nothing to add: unchanged
        assert_eq!(insert_entries(KICAD9, &d, &[]), KICAD9);
        // CRLF tables get CRLF lines
        let crlf = KICAD9.replace('\n', "\r\n");
        let out = insert_entries(&crlf, &parse(&crlf).unwrap(), std::slice::from_ref(&e));
        assert!(out.contains("\r\n  (lib (name \"ElageR_Eigen\")") && out.ends_with("\r\n)\r\n"), "{out:?}");
        assert!(!out.replace("\r\n", "").contains('\n'), "{out:?}");
    }

    #[test]
    fn removing_cuts_only_the_entry() {
        let d = parse(KICAD9).unwrap();
        assert_eq!(d.child_ends.len(), d.child_starts.len());
        assert!(KICAD9[d.child_starts[1]..d.child_ends[1]].starts_with("(lib (name \"4xxx\")") && KICAD9[..d.child_ends[1]].ends_with("symbols\"))"));
        // the middle entry: exactly its line goes
        let out = remove_entries(KICAD9, &d, &[3]);
        let audio = KICAD9.lines().find(|l| l.contains("Audio")).unwrap();
        assert_eq!(out, KICAD9.replace(&format!("{audio}\n"), ""));
        let mut want = d.root.items().to_vec();
        want.remove(3);
        assert_eq!(parse(&out).unwrap().root, Sexp::List(want));
        // first and last together; nothing else changes
        let out = remove_entries(KICAD9, &d, &[2, 4]);
        assert_eq!(out, "(sym_lib_table\n  (version 7)\n  (lib (name \"Audio\")(type \"KiCad\")(uri \"${KICAD9_SYMBOL_DIR}/Audio.kicad_sym\")(options \"\")(descr \"Audio related symbols\"))\n)\n");
        // all entries; the table stays a table
        let out = remove_entries(KICAD9, &d, &[2, 3, 4]);
        assert_eq!(out, "(sym_lib_table\n  (version 7)\n)\n");
        // CRLF: the CRLF of the line goes too, the other lines keep theirs
        let crlf = KICAD9.replace('\n', "\r\n");
        let out = remove_entries(&crlf, &parse(&crlf).unwrap(), &[3]);
        assert_eq!(out, crlf.replace(&format!("{audio}\r\n"), ""));
        // tabs (KiCad 5)
        let out = remove_entries(KICAD5, &parse(KICAD5).unwrap(), &[1]);
        assert_eq!(out, "(fp_lib_table\n\t(lib (name Battery)(type KiCad)(uri ${KISYSMOD}/Battery.pretty)(options \"\")(descr \"\"))\n)\n");
        // entries sharing a line
        let t = "(t (version 7) (lib (name a)) (lib (name b))\n  (lib (name c)))";
        let d = parse(t).unwrap();
        assert_eq!(remove_entries(t, &d, &[2]), "(t (version 7) (lib (name b))\n  (lib (name c)))");
        assert_eq!(remove_entries(t, &d, &[3]), "(t (version 7) (lib (name a))\n  (lib (name c)))");
        // (the blank before the second goes with the first)
        assert_eq!(remove_entries(t, &d, &[2, 3]), "(t (version 7) \n  (lib (name c)))");
        assert_eq!(remove_entries(t, &d, &[4]), "(t (version 7) (lib (name a)) (lib (name b))\n  )");
        for r in [&[2][..], &[3], &[4], &[2, 3], &[2, 4], &[2, 3, 4]] {
            let mut want = d.root.items().to_vec();
            for i in r.iter().rev() {
                want.remove(*i);
            }
            assert_eq!(parse(&remove_entries(t, &d, r)).unwrap().root, Sexp::List(want), "{r:?}");
        }
        // a BOM in front
        let t = "\u{feff}(t\n  (lib (name a))\n  (lib (name b))\n)\n";
        assert_eq!(remove_entries(t, &parse(t).unwrap(), &[1]), "\u{feff}(t\n  (lib (name b))\n)\n");
        // nothing (or the head) to remove: unchanged
        assert_eq!(remove_entries(KICAD9, &parse(KICAD9).unwrap(), &[]), KICAD9);
        assert_eq!(remove_entries(KICAD9, &parse(KICAD9).unwrap(), &[0, 99]), KICAD9);
    }

    #[test]
    fn replacing_one_field() {
        let d = parse(KICAD9).unwrap();
        let out = replace_field(KICAD9, &d, 3, "uri", "${ELAGER_LIB}/neu/Audio.kicad_sym").unwrap();
        assert_eq!(out, KICAD9.replace("${KICAD9_SYMBOL_DIR}/Audio.kicad_sym", "${ELAGER_LIB}/neu/Audio.kicad_sym"));
        // unquoted values (KiCad 5), extra fields like (disabled) stay
        let t = "(fp_lib_table\r\n\t(lib (name A)(type KiCad)(uri ${ELAGER_LIB}/a.pretty)(options \"x=1\")(descr \"d\")(disabled))\r\n)\r\n";
        let out = replace_field(t, &parse(t).unwrap(), 1, "uri", "${ELAGER_LIB}/b c.pretty").unwrap();
        assert_eq!(out, t.replace("${ELAGER_LIB}/a.pretty", "\"${ELAGER_LIB}/b c.pretty\""));
        assert_eq!(parse(&out).unwrap().root.items()[1].field("uri"), Some("${ELAGER_LIB}/b c.pretty"));
        assert!(replace_field(KICAD9, &d, 1, "uri", "x").is_none());
        assert!(replace_field(KICAD9, &d, 9, "uri", "x").is_none());
        assert!(replace_field(KICAD9, &d, 0, "uri", "x").is_none());
    }

    #[test]
    fn refuses_what_it_does_not_understand() {
        for bad in ["", "sym_lib_table", "(sym_lib_table", "(a))", "(a) (b)", "(a \"offen)", "(a \"x\\", ")("] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        // a comment line is refused; a # inside an atom or string is fine
        assert!(parse("(t\n  # Kommentar\n  (lib (name x)))").is_err());
        assert!(parse("(t (lib (name a#b)(descr \"# nein\")))").is_ok());
        // escapes as KiCad's lexer reads them; a vertical tab is whitespace
        let d = parse("(t\u{0b}(x \"\\x41\\101\\a\\q\\x\"))").unwrap();
        assert_eq!(d.root.items()[1].items()[1], Sexp::Str("AA\u{7}qx".into()));
        // a BOM is tolerated, the offsets still point into the original text
        let t = "\u{feff}(t (lib (name x)))";
        let d = parse(t).unwrap();
        assert_eq!(&t[d.close..], ")");
    }
}
