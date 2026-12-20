// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Finds the ini keys the code reads (tests only), fail-closed.
//!
//! The scanner works on the code without comments and without test items
//! (`#[cfg(test)] mod/fn/impl … { … }`; the code after them is scanned). A
//! read is
//! - a method call `.get/.flag/.list(section, key)` on any receiver, or
//! - a call of a known reader helper ([`Helper`], any receiver).
//!
//! Section and key are string literals, `format!("Modell{n}…")`, `const`
//! names (same file, imported with `use`, or a module path; written over
//! several lines too) or tuple consts (`NAME.0`/`NAME.1`), or a variable
//! listed in [`Var`]. Anything else is a **dynamic read**: it is an error
//! unless its site is listed in an allowlist ([`Dyn`]) that names the keys it
//! reads. A `SCREAMING_CASE` name that resolves to no const is always an
//! error, as is a `[DB]` read outside the files that may read the EleLa.ini.

use std::collections::{BTreeMap, BTreeSet};

/// An allowed dynamic read site: in `file`, function `func` (`*` = any), the
/// call `call` (without receiver and blanks, e.g. `get(SECTION,k)`).
pub struct Dyn {
    pub file: &'static str,
    pub func: &'static str,
    pub call: &'static str,
    pub reason: &'static str,
    /// keys the site reads, `Section:Key` (may be empty for generic accessors)
    pub keys: &'static [&'static str],
    /// the site is the body of a reader helper; calls of it are scanned
    pub helper: Option<Helper>,
}

/// A function or closure that reads one key given as an argument.
pub struct Helper {
    pub name: &'static str,
    /// functions whose calls count (`*` = any in the file)
    pub func: &'static str,
    pub arity: usize,
    pub section: Sec,
    pub key_arg: usize,
}

pub enum Sec {
    Fixed(&'static str),
    Arg(usize),
}

/// A variable that holds a known section: (file, function or `*`, variable, section).
pub type Var = (&'static str, &'static str, &'static str, &'static str);

pub struct Config<'a> {
    pub dynamic: &'a [Dyn],
    pub vars: &'a [Var],
    /// files that may read `[DB]` (the EleLa.ini)
    pub db_files: &'a [&'a str],
}

/// (ini, section, key); ini is `EleLa.ini` for `[DB]`, else `elager.ini`.
pub type Key3 = (String, String, String);

#[derive(Default, Debug)]
pub struct Report {
    /// keys read with literal section and key
    pub found: BTreeSet<Key3>,
    /// keys named by the allowlist entries that matched
    pub dynamic: BTreeSet<Key3>,
    pub errors: Vec<String>,
}

pub fn ini_of(section: &str) -> &'static str {
    if section.eq_ignore_ascii_case("DB") {
        "EleLa.ini"
    } else {
        "elager.ini"
    }
}

// ---------------------------------------------------------------------------
// Code preparation
// ---------------------------------------------------------------------------

/// Removes `//` and `/* */` comments (strings, raw strings and char literals kept).
pub fn strip_comments(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < c.len() {
        // raw string r"…" / r#"…"#
        if c[i] == 'r' && (i == 0 || !(c[i - 1].is_alphanumeric() || c[i - 1] == '_')) {
            let mut j = i + 1;
            while j < c.len() && c[j] == '#' {
                j += 1;
            }
            if j < c.len() && c[j] == '"' {
                let hashes = j - i - 1;
                let mut k = j + 1;
                while k < c.len() {
                    if c[k] == '"' && (0..hashes).all(|h| c.get(k + 1 + h) == Some(&'#')) {
                        k += 1 + hashes;
                        break;
                    }
                    k += 1;
                }
                out.extend(&c[i..k.min(c.len())]);
                i = k;
                continue;
            }
        }
        match c[i] {
            '"' => {
                let mut k = i + 1;
                while k < c.len() && c[k] != '"' {
                    if c[k] == '\\' {
                        k += 1;
                    }
                    k += 1;
                }
                let end = (k + 1).min(c.len());
                out.extend(&c[i..end]);
                i = end;
            }
            '\'' => {
                // char literal 'x' or '\n'; otherwise a lifetime
                let end = if c.get(i + 1) == Some(&'\\') {
                    (i + 2..c.len()).find(|&k| c[k] == '\'').map(|k| k + 1)
                } else if c.get(i + 2) == Some(&'\'') {
                    Some(i + 3)
                } else {
                    None
                };
                let end = end.unwrap_or(i + 1);
                out.extend(&c[i..end]);
                i = end;
            }
            '/' if c.get(i + 1) == Some(&'/') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if c.get(i + 1) == Some(&'*') => {
                let mut depth = 0;
                while i < c.len() {
                    if c[i] == '/' && c.get(i + 1) == Some(&'*') {
                        depth += 1;
                        i += 2;
                    } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        if c[i] == '\n' {
                            out.push('\n');
                        }
                        i += 1;
                    }
                }
                out.push(' ');
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

/// Index of the `}` matching the `{` at `open` (strings skipped), or the end.
fn matching_brace(s: &str, open: usize) -> usize {
    let b = s.as_bytes();
    let (mut depth, mut i, mut in_str) = (0i32, open, false);
    while i < b.len() {
        match b[i] {
            b'\\' if in_str => i += 1,
            b'"' => in_str = !in_str,
            b'{' if !in_str => depth += 1,
            b'}' if !in_str => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// Removes items marked `#[cfg(test)]` that have a body (`mod`, `fn`, `impl`);
/// the code after them stays.
pub fn strip_test_items(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("#[cfg(test)]") {
        out.push_str(&rest[..i]);
        let after = &rest[i + "#[cfg(test)]".len()..];
        let item = after.trim_start();
        let is_body = ["mod ", "fn ", "impl", "pub fn ", "pub(crate) fn ", "async fn "].iter().any(|p| item.starts_with(p));
        let brace = after.find('{');
        let semi = after.find(';');
        match (is_body, brace) {
            (true, Some(b)) if semi.is_none_or(|s| b < s) => {
                let end = matching_brace(after, b);
                rest = &after[(end + 1).min(after.len())..];
            }
            _ => rest = after,
        }
    }
    out.push_str(rest);
    out
}

pub fn prepare(text: &str) -> String {
    strip_test_items(&strip_comments(text))
}

// ---------------------------------------------------------------------------
// Consts and imports
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum ConstVal {
    Str(String),
    Pair(String, String),
    /// a const of another type (not a section or key)
    Other,
}

pub fn string_literals(s: &str) -> Vec<String> {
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

/// Every `const NAME: T = value;` of the code (also over several lines).
pub fn consts_of(code: &str) -> Vec<(String, ConstVal)> {
    let mut out = Vec::new();
    let mut rest = code;
    while let Some(i) = rest.find("const ") {
        let before_ok = i == 0 || !rest[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_');
        let r = &rest[i + 6..];
        rest = r;
        if !before_ok {
            continue;
        }
        let Some(colon) = r.find(':') else { continue };
        let name = r[..colon].trim();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let Some(eq) = r[colon..].find('=').map(|e| e + colon) else { continue };
        let Some(semi) = r[eq..].find(';').map(|e| e + eq) else { continue };
        let ty = r[colon + 1..eq].split_whitespace().collect::<String>();
        let val = r[eq + 1..semi].trim();
        let lits = string_literals(val);
        let v = if ty == "&str" && val.starts_with('"') && lits.len() == 1 {
            ConstVal::Str(lits[0].clone())
        } else if ty == "(&str,&str)" && lits.len() == 2 {
            ConstVal::Pair(lits[0].clone(), lits[1].clone())
        } else {
            ConstVal::Other
        };
        out.push((name.to_string(), v));
    }
    out
}

/// `use` imports of the code: imported name → module path (`a::b`).
pub fn uses_of(code: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut rest = code;
    while let Some(i) = rest.find("use ") {
        let ok = i == 0 || !rest[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_');
        let r = &rest[i + 4..];
        let Some(semi) = r.find(';') else { break };
        rest = &r[semi..];
        if !ok {
            continue;
        }
        let stmt = r[..semi].split_whitespace().collect::<Vec<_>>().join(" ").replace(" ::", "::").replace(":: ", "::").replace("{ ", "{").replace(" }", "}");
        let (prefix, names) = match stmt.split_once("::{") {
            Some((p, n)) => (p.to_string(), n.trim_end_matches('}').split(',').map(str::to_string).collect::<Vec<_>>()),
            None => match stmt.rsplit_once("::") {
                Some((p, n)) => (p.to_string(), vec![n.to_string()]),
                None => continue,
            },
        };
        for n in names {
            let n = n.trim().to_string();
            let (orig, alias) = n.split_once(" as ").map(|(a, b)| (a.trim().to_string(), b.trim().to_string())).unwrap_or((n.clone(), n.clone()));
            // nested paths in braces (`a::{b::C}`)
            let (sub, name) = orig.rsplit_once("::").map(|(a, b)| (format!("::{a}"), b.to_string())).unwrap_or((String::new(), orig.clone()));
            if !alias.is_empty() {
                out.insert(alias, format!("{prefix}{sub}::{name}"));
            }
        }
    }
    out
}

struct Consts {
    by_file: BTreeMap<String, Vec<(String, ConstVal)>>,
    uses: BTreeMap<String, BTreeMap<String, String>>,
}

/// `crate::a::b` → `src/a/b.rs` or `src/a/b/mod.rs` (the one that exists).
fn module_file(consts: &Consts, path: &str) -> Option<String> {
    let p = path.trim_start_matches("crate::").trim_start_matches("super::").replace("::", "/");
    [format!("src/{p}.rs"), format!("src/{p}/mod.rs"), format!("src/bin/elager-cli/{p}.rs")].into_iter().find(|f| consts.by_file.contains_key(f))
}

impl Consts {
    fn lookup(&self, file: &str, path: &str) -> Option<&ConstVal> {
        let (module, name) = match path.rsplit_once("::") {
            Some((m, n)) => (Some(m), n),
            None => (None, path),
        };
        let in_file = |f: &str| self.by_file.get(f).and_then(|v| v.iter().find(|(n, _)| n == name).map(|(_, v)| v));
        match module {
            Some(m) => {
                let m = m.trim_start_matches("crate::");
                // a path written in the file may start with an imported module
                let head = m.split("::").next().unwrap_or(m);
                let full = match self.uses.get(file).and_then(|u| u.get(head)) {
                    Some(imp) => format!("{imp}{}", &m[head.len()..]),
                    None => m.to_string(),
                };
                module_file(self, &full).and_then(|f| in_file(&f))
            }
            None => in_file(file).or_else(|| {
                let imp = self.uses.get(file)?.get(name)?;
                let (m, n) = imp.rsplit_once("::")?;
                let f = module_file(self, m)?;
                self.by_file.get(&f)?.iter().find(|(x, _)| x == n).map(|(_, v)| v)
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------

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

/// The function a position lies in (the last `fn NAME` before it).
fn enclosing_fn(code: &str, pos: usize) -> String {
    let mut best = String::new();
    let mut rest = &code[..pos];
    while let Some(i) = rest.rfind("fn ") {
        let ok = i == 0 || !rest[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_');
        let name: String = rest[i + 3..].trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if ok && !name.is_empty() {
            best = name;
            break;
        }
        rest = &rest[..i];
    }
    best
}

#[derive(Debug, PartialEq)]
enum Arg {
    Lit(String),
    /// a SCREAMING_CASE name that is no const of a section or key
    BadConst(String),
    Dynamic,
}

fn is_screaming(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_uppercase()) && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn resolve(consts: &Consts, cfg: &Config, file: &str, func: &str, arg: &str, section_pos: bool) -> Arg {
    let a = arg.trim().trim_start_matches('&').trim();
    if a.starts_with('"') {
        return Arg::Lit(string_literals(a).into_iter().next().unwrap_or_default());
    }
    if let Some(inner) = a.strip_prefix("format!(") {
        let lit = string_literals(inner).into_iter().next().unwrap_or_default().replace("{n}", "<N>");
        return if lit.contains('{') { Arg::Dynamic } else { Arg::Lit(lit) };
    }
    let path_ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':');
    let last = |s: &str| s.rsplit("::").next().unwrap_or(s).to_string();
    if let Some((path, idx)) = a.rsplit_once('.') {
        if (idx == "0" || idx == "1") && path_ok(path) {
            return match consts.lookup(file, path) {
                Some(ConstVal::Pair(s, k)) => Arg::Lit(if idx == "0" { s.clone() } else { k.clone() }),
                _ if is_screaming(&last(path)) => Arg::BadConst(a.to_string()),
                _ => Arg::Dynamic,
            };
        }
    }
    if path_ok(a) {
        match consts.lookup(file, a) {
            Some(ConstVal::Str(v)) => return Arg::Lit(v.clone()),
            _ if is_screaming(&last(a)) => return Arg::BadConst(a.to_string()),
            _ => {}
        }
        if section_pos {
            if let Some(v) = cfg.vars.iter().find(|(f, fun, v, _)| *f == file && (*fun == "*" || *fun == func) && *v == a) {
                return Arg::Lit(v.3.to_string());
            }
        }
    }
    Arg::Dynamic
}

fn key3(section: &str, key: &str) -> Key3 {
    (ini_of(section).to_string(), section.to_string(), key.to_string())
}

/// Scans `files` (path relative to the crate with `/`, code as read).
pub fn scan(files: &[(String, String)], cfg: &Config) -> Report {
    let prepared: Vec<(String, String)> = files.iter().map(|(f, t)| (f.clone(), prepare(t))).collect();
    let consts = Consts {
        by_file: prepared.iter().map(|(f, c)| (f.clone(), consts_of(c))).collect(),
        uses: prepared.iter().map(|(f, c)| (f.clone(), uses_of(c))).collect(),
    };
    let mut rep = Report::default();
    let mut used = vec![false; cfg.dynamic.len()];
    for (file, code) in &prepared {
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
            if code[..name_start].trim_end().ends_with("fn") {
                continue;
            }
            let Some(args) = call_args(code, pos) else { continue };
            let func = enclosing_fn(code, pos);
            let (sec_arg, key_arg) = if dotted && matches!(name, "get" | "flag" | "list") && args.len() == 2 {
                (Some(args[0].clone()), args[1].clone())
            } else if !dotted {
                let Some(h) = cfg
                    .dynamic
                    .iter()
                    .filter_map(|d| d.helper.as_ref().filter(|_| d.file == file))
                    .find(|h| h.name == name && h.arity == args.len() && (h.func == "*" || h.func == func))
                else {
                    continue;
                };
                match h.section {
                    Sec::Fixed(s) => (Some(format!("\"{s}\"")), args[h.key_arg].clone()),
                    Sec::Arg(n) => (Some(args[n].clone()), args[h.key_arg].clone()),
                }
            } else {
                continue;
            };
            let sec_arg = sec_arg.unwrap_or_default();
            let sec = resolve(&consts, cfg, file, &func, &sec_arg, true);
            let key = resolve(&consts, cfg, file, &func, &key_arg, false);
            let call: String = format!("{name}({})", args.join(",")).split_whitespace().collect();
            match (&sec, &key) {
                (Arg::BadConst(c), _) | (_, Arg::BadConst(c)) => rep.errors.push(format!("{file} ({func}): Konstante {c} nicht auflösbar in {call}")),
                (Arg::Lit(s), Arg::Lit(k)) => {
                    if ini_of(s) == "EleLa.ini" && !cfg.db_files.contains(&file.as_str()) {
                        rep.errors.push(format!("{file} ({func}): liest [{s}] {k} der EleLa.ini – Datei nicht in db_files"));
                    }
                    rep.found.insert(key3(s, k));
                }
                _ => match cfg.dynamic.iter().position(|d| d.file == file && (d.func == "*" || d.func == func) && d.call == call) {
                    Some(n) => used[n] = true,
                    None => rep.errors.push(format!("{file} ({func}): dynamischer Lesezugriff {call} – Abschnitt/Schlüssel nicht lesbar; in die Liste DYNAMIC (src/inidoc.rs) mit Grund und Schlüsseln aufnehmen")),
                },
            }
        }
    }
    for (n, d) in cfg.dynamic.iter().enumerate() {
        if !used[n] {
            rep.errors.push(format!("DYNAMIC: {} ({}) {} kommt im Code nicht mehr vor", d.file, d.func, d.call));
            continue;
        }
        for k in d.keys {
            match k.split_once(':') {
                Some((s, key)) => {
                    if ini_of(s) == "EleLa.ini" && !cfg.db_files.contains(&d.file) {
                        rep.errors.push(format!("DYNAMIC {}: [{s}] in einer Datei außerhalb von db_files", d.file));
                    }
                    rep.dynamic.insert(key3(s, key));
                }
                None => rep.errors.push(format!("DYNAMIC {}: Schlüssel {k} ohne Abschnitt", d.file)),
            }
        }
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(files: &[(&str, &str)], dynamic: &[Dyn], vars: &[Var]) -> Report {
        let files: Vec<(String, String)> = files.iter().map(|(f, c)| (f.to_string(), c.to_string())).collect();
        scan(&files, &Config { dynamic, vars, db_files: &["src/config.rs"] })
    }

    fn has(r: &Report, s: &str, k: &str) -> bool {
        r.found.contains(&key3(s, k))
    }

    #[test]
    fn literal_const_tuple_format() {
        let r = run(
            &[(
                "src/a.rs",
                "const SEC: &str = \"KI\";\nconst P: (&str, &str) = (\"Mail\", \"KiBenutzer\");\nfn f(ini: &I, sec: &str, n: u32) { ini.get(\"Server\", \"Bind\"); x.flag(SEC, \"Belege\"); ini.get(P.0, P.1); ini.get(sec, &format!(\"Modell{n}.Kann\")); }",
            )],
            &[],
            &[("src/a.rs", "f", "sec", "KI <Name>")],
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(has(&r, "Server", "Bind") && has(&r, "KI", "Belege") && has(&r, "Mail", "KiBenutzer") && has(&r, "KI <Name>", "Modell<N>.Kann"));
    }

    #[test]
    fn const_imported_with_use_and_over_lines() {
        let r = run(
            &[
                ("src/b.rs", "pub const SECTION: &str = \"KiCad\";\npub const KEY:\n    &str =\n    \"Server\";"),
                ("src/a.rs", "use crate::b::{SECTION, KEY as K};\nfn f() { ini.list(SECTION, K); ini.get(b::SECTION, crate::b::KEY); }"),
            ],
            &[],
            &[],
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(has(&r, "KiCad", "Server"));
    }

    #[test]
    fn unresolved_const_fails() {
        let r = run(&[("src/a.rs", "fn f() { ini.get(\"KI\", UNKNOWN_KEY); }")], &[], &[]);
        assert!(r.errors.iter().any(|e| e.contains("UNKNOWN_KEY")), "{:?}", r.errors);
    }

    #[test]
    fn dynamic_read_fails_unless_allowed() {
        let code = "fn f(ini: &I, k: &str) { ini.get(\"Mail\", k); }";
        let r = run(&[("src/a.rs", code)], &[], &[]);
        assert!(r.errors.iter().any(|e| e.contains("dynamischer Lesezugriff get(\"Mail\",k)")), "{:?}", r.errors);
        let allow = [Dyn { file: "src/a.rs", func: "f", call: "get(\"Mail\",k)", reason: "t", keys: &["Mail:Server"], helper: None }];
        let r = run(&[("src/a.rs", code)], &allow, &[]);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(r.dynamic.contains(&key3("Mail", "Server")));
    }

    #[test]
    fn stale_allowlist_entry_fails() {
        let allow = [Dyn { file: "src/a.rs", func: "f", call: "get(s,k)", reason: "t", keys: &[], helper: None }];
        let r = run(&[("src/a.rs", "fn f() {}")], &allow, &[]);
        assert!(r.errors.iter().any(|e| e.contains("nicht mehr vor")), "{:?}", r.errors);
    }

    #[test]
    fn helper_calls_with_any_receiver() {
        let code = "fn foo(d: &D, s: &str, k: &str) -> X { d.get(s, k) }\nfn g(doc: &D) { foo(&doc, \"Server\", \"Token\"); foo(&other, \"KI\", key); }";
        let allow = [Dyn {
            file: "src/a.rs",
            func: "foo",
            call: "get(s,k)",
            reason: "helper",
            keys: &[],
            helper: Some(Helper { name: "foo", func: "*", arity: 3, section: Sec::Arg(1), key_arg: 2 }),
        }];
        let r = run(&[("src/a.rs", code)], &allow, &[]);
        assert!(has(&r, "Server", "Token"), "{:?}", r.found);
        assert!(r.errors.iter().any(|e| e.contains("foo(&other,\"KI\",key)")), "{:?}", r.errors);
        // without the entry the helper body itself is an error
        let r = run(&[("src/a.rs", code)], &[], &[]);
        assert!(r.errors.iter().any(|e| e.contains("get(s,k)")), "{:?}", r.errors);
    }

    #[test]
    fn db_read_outside_db_files_fails() {
        let r = run(&[("src/x.rs", "fn f() { d.get(\"DB\", \"Password\"); }"), ("src/config.rs", "fn g() { self.get(\"DB\", \"User\"); }")], &[], &[]);
        assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
        assert!(r.errors[0].contains("src/x.rs"));
        assert!(r.found.contains(&("EleLa.ini".to_string(), "DB".to_string(), "User".to_string())));
    }

    #[test]
    fn comments_and_test_items_skipped_code_after_them_scanned() {
        let code = "// ini.get(\"A\", \"InComment\")\n/* ini.get(\"A\", \"InBlock\") */\n#[cfg(test)]\nmod tests { fn t() { ini.get(\"A\", \"InTest\"); } }\nfn f() { let s = \"// no comment\"; ini.get(\"A\", \"After\"); let c = '\"'; ini.get(\"A\", \"AfterChar\"); }";
        let r = run(&[("src/a.rs", code)], &[], &[]);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(has(&r, "A", "After") && has(&r, "A", "AfterChar"));
        assert!(!has(&r, "A", "InComment") && !has(&r, "A", "InBlock") && !has(&r, "A", "InTest"));
    }
}
