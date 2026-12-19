// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reading an order confirmation (Auftragsbestätigung, AB) of a supplier from
//! the text of its mail or PDF: generic and heuristic, no AI.
//!
//! * Head: supplier order number (`Auftragsnummer`, `Bestellnummer`,
//!   `Bestellung 90204` in the subject …), our reference (`Ihre Bestellung`:
//!   our purchase order number), date, our customer number, shipping, total,
//!   payment method (only after a label such as `Zahlungsart`), currency and
//!   whether the prices are net (`zzgl. MwSt`, `netto` without any gross
//!   statement); prices count as gross otherwise.
//! * Positions: the table after a header row with at least three of article
//!   number, article, quantity, unit price and total. A table whose cells are
//!   separated by tabs (HTML made text by [`html_to_text`]) is read by
//!   columns. Otherwise every position ends with two amounts in a row (unit
//!   price and line total, with currency); what stands before them is article
//!   number, description and quantity. In text made from HTML by a mail
//!   program the cells are glued together (`ArtnrArtikelAnzahl…45553310St.`):
//!   the quantity glued to the description and to the unit price is found by
//!   trying every split of the digits so that quantity × unit price = line
//!   total; exactly one split must fit. An article number glued to digits of
//!   the description (`455533` + `10St.`) is cut at a known order number of
//!   the supplier, else at the length of the article numbers that stand clear
//!   in the same document.
//! * Never a guess: a position whose split is not unique is kept as `unklar`
//!   with its raw text.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;
use std::str::FromStr;

/// One position as read.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Line {
    pub artikel_nr: Option<String>,
    pub bezeichnung: Option<String>,
    pub menge: Option<Decimal>,
    pub einzelpreis: Option<Decimal>,
    pub gesamtpreis: Option<Decimal>,
    /// the reading was ambiguous: see `roh`
    pub unklar: bool,
    /// the raw text of the position (whitespace collapsed)
    pub roh: String,
}

/// What was read from one confirmation.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Parsed {
    /// the supplier's order number
    pub auftrag: Option<String>,
    /// our reference named by the supplier (our purchase order number)
    pub bezug: Option<String>,
    pub datum: Option<NaiveDate>,
    /// our customer number at the supplier
    pub kunden_nr: Option<String>,
    pub positionen: Vec<Line>,
    pub versand: Option<Decimal>,
    pub summe: Option<Decimal>,
    pub zahlungsart: Option<String>,
    /// prices are net (the document says so); false: gross
    pub netto: bool,
    pub waehrung: Option<String>,
    /// notes for the user (German)
    pub hinweise: Vec<String>,
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// Words that name an order confirmation for sure.
const STRONG: &[&str] = &[
    "auftragsbestätigung",
    "auftragsbestaetigung",
    "auftragsbestatigung",
    "bestellbestätigung",
    "bestellbestaetigung",
    "bestellbestatigung",
    "bestätigung ihrer bestellung",
    "bestaetigung ihrer bestellung",
    "bestätigung deiner bestellung",
    "order confirmation",
    "confirmation of your order",
    "order acknowledgement",
    "order acknowledgment",
];

/// Words that make another kind of mail (invoice, shipping notice) – unless a strong word is there too.
const OTHER_KIND: &[&str] = &[
    "rechnung",
    "invoice",
    "gutschrift",
    "versandbestätigung",
    "versandbestaetigung",
    "lieferschein",
    "wurde versandt",
    "wurde verschickt",
    "ist unterwegs",
    "has shipped",
    "shipping confirmation",
    "zahlungserinnerung",
    "mahnung",
    "newsletter",
];

/// How a mail looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Detect {
    /// a strong word in the subject or the name of a PDF
    pub strong: bool,
    /// a strong word in the text only (does not outweigh an invoice subject)
    pub strong_text: bool,
    /// a weaker hint: `Bestellung <Nr>`, `Ihre Bestellung`, `your order`
    pub weak: bool,
    /// the subject names another kind of mail (invoice, shipping notice …)
    pub other: bool,
}

impl Detect {
    /// Counts as an order confirmation.
    pub fn is_ab(&self) -> bool {
        self.strong || ((self.strong_text || self.weak) && !self.other)
    }
}

/// Whether a mail with `subject` may be an order confirmation, before its
/// body is fetched: not when the subject names another kind of mail
/// (invoice, shipping notice, newsletter) without a strong word.
pub fn subject_may_be_ab(subject: &str) -> bool {
    let s = subject.to_lowercase();
    STRONG.iter().any(|k| s.contains(k)) || !OTHER_KIND.iter().any(|k| s.contains(k))
}

/// Whether `text` holds `Bestellung <Nr>` / `Order #<Nr>` (a number with at least three digits).
fn order_number_named(lc: &str) -> bool {
    for label in ["bestellung", "order", "auftrag"] {
        let mut from = 0;
        while let Some(p) = lc[from..].find(label) {
            let start = from + p;
            let end = start + label.len();
            from = end;
            if lc[..start].chars().next_back().is_some_and(char::is_alphanumeric) {
                continue;
            }
            let rest = lc[end..].trim_start_matches([' ', ':', '#', '.', '-', '\u{a0}']).trim_start_matches("nr").trim_start_matches("no").trim_start_matches([' ', ':', '#', '.', '\u{a0}']);
            let digits = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').filter(char::is_ascii_digit).count();
            if digits >= 3 && rest.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                return true;
            }
        }
    }
    false
}

/// How the mail with `subject`, `text` and attachment names `files` looks.
pub fn detect(subject: &str, text: &str, files: &[String]) -> Detect {
    let s = subject.to_lowercase();
    let t = text.to_lowercase();
    let pdf_named = files.iter().any(|f| {
        let f = f.to_lowercase();
        f.ends_with(".pdf") && ["auftragsbest", "bestellbest", "order_confirmation", "orderconfirmation", "order-confirmation", "auftragsbestaetigung"].iter().any(|k| f.contains(k))
    });
    let strong = pdf_named || STRONG.iter().any(|k| s.contains(k));
    let strong_text = STRONG.iter().any(|k| t.contains(k));
    let weak = order_number_named(&s) || ["ihre bestellung", "deine bestellung", "your order", "vielen dank für ihre bestellung", "danke für ihre bestellung"].iter().any(|k| s.contains(k) || t.contains(k));
    let other = OTHER_KIND.iter().any(|k| s.contains(k));
    Detect { strong, strong_text, weak, other }
}

// ---------------------------------------------------------------------------
// HTML to text with cells
// ---------------------------------------------------------------------------

/// Text of an HTML mail with table cells separated by tabs and rows, paragraphs
/// and line breaks by newlines (no script or style content).
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut rest = html;
    let mut skip_until: Option<&'static str> = None;
    // cells of the current row so far
    let mut cells = 0usize;
    while let Some(lt) = rest.find('<') {
        if skip_until.is_none() {
            out.push_str(&decode_entities(&rest[..lt]));
        }
        let after = &rest[lt + 1..];
        let Some(gt) = after.find('>') else {
            rest = "";
            break;
        };
        let tag = after[..gt].trim().to_ascii_lowercase();
        rest = &after[gt + 1..];
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        let closing = tag.starts_with('/');
        if let Some(end) = skip_until {
            if closing && name == end {
                skip_until = None;
            }
            continue;
        }
        match (name.as_str(), closing) {
            ("script", false) => skip_until = Some("script"),
            ("style", false) => skip_until = Some("style"),
            ("head", false) => skip_until = Some("head"),
            ("td" | "th", false) => {
                // a cell starts: separated from the one before in this row; the
                // first one drops what stood between the row start and it
                if cells > 0 {
                    out.push('\t');
                } else {
                    let ls = out.rfind('\n').map(|x| x + 1).unwrap_or(0);
                    if out[ls..].trim().is_empty() {
                        out.truncate(ls);
                    } else {
                        out.push('\t');
                    }
                }
                cells += 1;
            }
            ("tr", _) => {
                cells = 0;
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            ("br", _) | ("p", _) | ("div", _) | ("li", _) | ("table", _) | ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", _) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
    if skip_until.is_none() {
        out.push_str(&decode_entities(rest));
    }
    // tidy: spaces within a line collapsed, cells trimmed, empty cells kept, no blank line runs
    let mut lines: Vec<String> = Vec::new();
    for l in out.lines() {
        let cells: Vec<String> = l.split('\t').map(|c| c.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
        let line = cells.join("\t");
        let line = line.trim_matches(' ').to_string();
        // a row of only tabs is empty
        if line.trim().is_empty() {
            if lines.last().is_some_and(|x| !x.is_empty()) {
                lines.push(String::new());
            }
            continue;
        }
        lines.push(line);
    }
    lines.join("\n").trim().to_string()
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.replace(['\r', '\n'], " ");
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find('&') {
        out.push_str(&rest[..a]);
        let tail = &rest[a..];
        let end = tail.find(';').filter(|e| *e <= 10);
        let decoded = end.and_then(|e| {
            let ent = &tail[1..e];
            let c = match ent {
                "nbsp" => Some(' '),
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "euro" => Some('€'),
                "auml" => Some('ä'),
                "ouml" => Some('ö'),
                "uuml" => Some('ü'),
                "Auml" => Some('Ä'),
                "Ouml" => Some('Ö'),
                "Uuml" => Some('Ü'),
                "szlig" => Some('ß'),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            c.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(if c == '\u{a0}' { ' ' } else { c });
                rest = &tail[e + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out.replace(['\r', '\n'], " ")
}

// ---------------------------------------------------------------------------
// Characters and amounts
// ---------------------------------------------------------------------------

/// The text as characters and in lower case, index-aligned.
struct Chars {
    cs: Vec<char>,
    lc: Vec<char>,
}

impl Chars {
    fn new(s: &str) -> Chars {
        let cs: Vec<char> = s.chars().map(|c| if c == '\u{a0}' { ' ' } else { c }).collect();
        let lc = cs.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
        Chars { cs, lc }
    }

    fn text(&self, a: usize, b: usize) -> String {
        self.cs[a.min(self.cs.len())..b.min(self.cs.len())].iter().collect()
    }

    /// Start positions of `pat` (lower case) at a word start.
    fn find_word(&self, pat: &str) -> Vec<usize> {
        let p: Vec<char> = pat.chars().collect();
        let mut out = Vec::new();
        if p.is_empty() || p.len() > self.lc.len() {
            return out;
        }
        for i in 0..=self.lc.len() - p.len() {
            if self.lc[i..i + p.len()] == p[..] && (i == 0 || !self.lc[i - 1].is_alphabetic()) {
                out.push(i);
            }
        }
        out
    }

    /// Like [`Chars::find_word`], and the label must not go on with a letter.
    fn find_label(&self, pat: &str) -> Vec<usize> {
        let n = pat.chars().count();
        self.find_word(pat).into_iter().filter(|i| self.lc.get(i + n).is_none_or(|c| !c.is_alphabetic())).collect()
    }
}

/// An amount found in the text.
#[derive(Debug, Clone)]
struct Money {
    /// first character (of the digits, or of a leading currency sign)
    start: usize,
    /// first digit
    digits_at: usize,
    /// after the last character (currency included)
    end: usize,
    value: Decimal,
    /// the digits before the decimal separator (no grouping)
    int_digits: String,
    /// the decimals
    frac: String,
    /// thousands grouping was used (`1.234,56`)
    grouped: bool,
    currency: bool,
}

fn is_currency_at(cs: &[char], i: usize) -> Option<usize> {
    match cs.get(i) {
        Some('€') | Some('$') => Some(1),
        Some('E') if cs.get(i + 1) == Some(&'U') && cs.get(i + 2) == Some(&'R') && !cs.get(i + 3).is_some_and(|c| c.is_alphabetic()) => Some(3),
        _ => None,
    }
}

/// The amounts of `cs` (German `1.234,56` / `2,4000`, English `2.40`).
fn scan_money(cs: &[char]) -> Vec<Money> {
    let mut out: Vec<Money> = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        if !cs[i].is_ascii_digit() || (i > 0 && cs[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        let start = i;
        let mut j = i;
        while j < cs.len() && cs[j].is_ascii_digit() {
            j += 1;
        }
        let mut int_digits: String = cs[start..j].iter().collect();
        let mut grouped = false;
        // thousands groups `.ddd` followed in the end by `,dd`
        let mut k = j;
        let mut groups = String::new();
        while k + 3 < cs.len() && cs[k] == '.' && cs[k + 1..k + 4].iter().all(char::is_ascii_digit) && !cs.get(k + 4).is_some_and(char::is_ascii_digit) {
            groups.extend(&cs[k + 1..k + 4]);
            k += 4;
        }
        if !groups.is_empty() && cs.get(k) == Some(&',') && int_digits.len() <= 3 {
            int_digits.push_str(&groups);
            grouped = true;
            j = k;
        }
        let (sep, max) = match cs.get(j) {
            Some(',') => (',', 4),
            Some('.') if !grouped => ('.', 2),
            _ => {
                i = j;
                continue;
            }
        };
        let mut f = j + 1;
        while f < cs.len() && cs[f].is_ascii_digit() {
            f += 1;
        }
        let nfrac = f - j - 1;
        if nfrac < 2 || nfrac > max || (sep == '.' && nfrac != 2) {
            i = f.max(j + 1);
            continue;
        }
        let frac: String = cs[j + 1..f].iter().collect();
        let Ok(mut value) = Decimal::from_str(&format!("{int_digits}.{frac}")) else {
            i = f;
            continue;
        };
        // a minus sign standing before the digits (`-1,00 €`, not `SMD-0603`)
        let mut start = start;
        if start > 0 && matches!(cs[start - 1], '-' | '−') && (start < 2 || matches!(cs[start - 2], ' ' | '\t' | '\n' | '€')) {
            value = -value;
            start -= 1;
        }
        // currency behind (`2,40 €`, `2,40EUR`) or in front (`€ 2,40`)
        let mut end = f;
        let mut currency = false;
        let mut s = f;
        while s < cs.len() && cs[s] == ' ' {
            s += 1;
        }
        // a mail program may wrap the line between amount and sign (`28,80\n€`)
        if is_currency_at(cs, s).is_none() && cs.get(s) == Some(&'\n') {
            s += 1;
            while s < cs.len() && matches!(cs[s], ' ' | '\t') {
                s += 1;
            }
        }
        if let Some(n) = is_currency_at(cs, s) {
            end = s + n;
            currency = true;
        }
        let mut first = start;
        let taken = out.last().map_or(0, |m| m.end);
        if !currency {
            let mut b = start;
            while b > 0 && cs[b - 1] == ' ' {
                b -= 1;
            }
            // not the sign the amount before already took (`2,40 €28,80`)
            if b > taken && matches!(cs[b - 1], '€' | '$') {
                first = b - 1;
                currency = true;
            }
        }
        out.push(Money { start: first, digits_at: start, end, value, int_digits, frac, grouped, currency });
        i = end.max(f);
    }
    out
}

/// A number of a cell or token: `12`, `12,5`, `1.234,56`, `2.40`, `12 St.`.
fn parse_num(s: &str) -> Option<Decimal> {
    let t: String = s.trim().chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-' | ' ')).filter(|c| *c != ' ').collect();
    if t.is_empty() || !t.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let norm = if t.contains(',') {
        t.replace('.', "").replace(',', ".")
    } else if t.matches('.').count() == 1 && t.rsplit('.').next().is_some_and(|d| d.len() == 3) && !t.starts_with("0.") {
        // `1.000`: grouping
        t.replace('.', "")
    } else {
        t
    };
    Decimal::from_str(norm.trim_end_matches('.')).ok()
}

/// A money cell (`2,40 €`, `€ 2,40`, `2.40`).
fn parse_money_cell(s: &str) -> Option<Decimal> {
    let c = Chars::new(s);
    let m = scan_money(&c.cs);
    match m.as_slice() {
        [one] => Some(one.value),
        _ => parse_num(s.trim_start_matches(['€', '$', ' ']).trim_end_matches(['€', ' '])),
    }
}

fn same_amount(a: Decimal, b: Decimal) -> bool {
    (a - b).abs() <= Decimal::new(1, 2)
}

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c: char| matches!(c, '|' | '-' | ':' | ',' | ';') || c.is_whitespace()).to_string()
}

// ---------------------------------------------------------------------------
// Head fields
// ---------------------------------------------------------------------------

const BEZUG_LABELS: &[&str] = &["ihre bestellnummer", "ihre bestell-nr", "ihre bestellnr", "ihre bestellung", "ihr zeichen", "ihre referenz", "ihre auftragsnummer", "your order number", "your order", "your reference", "unsere bestellung"];
const AUFTRAG_LABELS: &[&str] = &[
    "auftragsnummer",
    "auftrags-nr",
    "auftragsnr",
    "auftrag nr",
    "auftrag",
    "bestellnummer",
    "bestell-nr",
    "bestellnr",
    "bestellung",
    "ordernummer",
    "order number",
    "order no",
    "order",
];
const KUNDE_LABELS: &[&str] = &["kundennummer", "kunden-nr", "kundennr", "kunden nr", "kd.-nr", "kd-nr", "kdnr", "customer number", "customer no", "customer id"];
const DATE_LABELS: &[&str] = &["bestelldatum", "auftragsdatum", "datum der bestellung", "bestellt am", "order date", "datum", "date"];
const SHIPPING_LABELS: &[&str] = &["versandkosten", "versandpauschale", "versand", "porto", "lieferkosten", "frachtkosten", "fracht", "shipping"];
const TOTAL_LABELS: &[&str] = &["gesamtsumme", "gesamtbetrag", "endbetrag", "endsumme", "rechnungsbetrag", "bestellsumme", "zu zahlen", "grand total", "gesamt", "summe", "total"];
const PAYMENT_LABELS: &[&str] = &["zahlungsart", "zahlungsweise", "zahlungsmethode", "bezahlart", "bezahlmethode", "payment method", "zahlung per", "bezahlt per", "bezahlt mit"];
const PAYMENTS: &[(&str, &str)] = &[
    ("paypal", "PayPal"),
    ("vorkasse", "Vorkasse"),
    ("überweisung", "Überweisung"),
    ("ueberweisung", "Überweisung"),
    ("sepa", "SEPA-Lastschrift"),
    ("lastschrift", "Lastschrift"),
    ("kreditkarte", "Kreditkarte"),
    ("credit card", "Kreditkarte"),
    ("visa", "Kreditkarte"),
    ("mastercard", "Kreditkarte"),
    ("auf rechnung", "Rechnung"),
    ("rechnung", "Rechnung"),
    ("nachnahme", "Nachnahme"),
    ("klarna", "Klarna"),
    ("sofort", "Sofortüberweisung"),
    ("amazon pay", "Amazon Pay"),
    ("apple pay", "Apple Pay"),
    ("google pay", "Google Pay"),
];

/// Skips separators and an optional `Nr.`/`Nummer`/`No.` after a label on the same line.
fn skip_sep(c: &Chars, mut j: usize) -> usize {
    let seps = |ch: char| matches!(ch, ' ' | '\t' | ':' | '#' | '.' | '-' | '–' | '(' | ')');
    loop {
        while j < c.lc.len() && seps(c.lc[j]) {
            j += 1;
        }
        let mut moved = false;
        for w in ["nummer", "nr", "no", "number", "num"] {
            let wc: Vec<char> = w.chars().collect();
            if c.lc.len() >= j + wc.len() && c.lc[j..j + wc.len()] == wc[..] && c.lc.get(j + wc.len()).is_none_or(|x| !x.is_alphabetic()) {
                j += wc.len();
                moved = true;
                break;
            }
        }
        if !moved {
            return j;
        }
    }
}

/// The token after a label (letters, digits, `-`, `/`, `_`, `.`), with at least one digit.
fn token_at(c: &Chars, j: usize) -> Option<String> {
    let mut e = j;
    while e < c.cs.len() && (c.cs[e].is_alphanumeric() || matches!(c.cs[e], '-' | '/' | '_' | '.')) {
        e += 1;
    }
    let t = c.text(j, e).trim_end_matches(['.', '-', '/']).to_string();
    (t.chars().any(|x| x.is_ascii_digit()) && t.chars().count() >= 3).then_some(t)
}

/// Is `t` one of our purchase order numbers (`BE2026-0001`)?
fn own_po_number(t: &str) -> bool {
    let u = t.to_ascii_uppercase();
    u.len() >= 8 && u.starts_with("BE") && u[2..6].chars().all(|c| c.is_ascii_digit()) && u.as_bytes()[6] == b'-'
}

fn bezug_of(c: &Chars) -> (Option<String>, Vec<(usize, usize)>) {
    let mut ranges = Vec::new();
    let mut found = None;
    for l in BEZUG_LABELS {
        let n = l.chars().count();
        for p in c.find_label(l) {
            ranges.push((p, p + n));
            if found.is_none() {
                found = token_at(c, skip_sep(c, p + n));
            }
        }
    }
    (found, ranges)
}

fn auftrag_of(c: &Chars, bezug_ranges: &[(usize, usize)]) -> (Option<String>, Option<String>) {
    let mut own = None;
    for l in AUFTRAG_LABELS {
        let n = l.chars().count();
        for p in c.find_label(l) {
            if bezug_ranges.iter().any(|(a, b)| p >= *a && p < *b) {
                continue;
            }
            if let Some(t) = token_at(c, skip_sep(c, p + n)) {
                if own_po_number(&t) {
                    own.get_or_insert(t);
                    continue;
                }
                return (Some(t), own);
            }
        }
    }
    (None, own)
}

fn first_token(c: &Chars, labels: &[&str]) -> Option<String> {
    for l in labels {
        let n = l.chars().count();
        for p in c.find_label(l) {
            if let Some(t) = token_at(c, skip_sep(c, p + n)) {
                return Some(t);
            }
        }
    }
    None
}

const MONTHS: &[&str] = &["januar", "februar", "märz", "april", "mai", "juni", "juli", "august", "september", "oktober", "november", "dezember"];

/// A date at `j`: `18.12.2026`, `18.12.26`, `2026-12-18`, `18. Dezember 2026`.
fn date_at(c: &Chars, j: usize) -> Option<NaiveDate> {
    let rest: String = c.lc[j..(j + 24).min(c.lc.len())].iter().collect();
    let num = |s: &str| -> Vec<String> { s.split(|ch: char| !ch.is_ascii_digit()).filter(|x| !x.is_empty()).map(str::to_string).collect() };
    let head: String = rest.chars().take_while(|ch| ch.is_ascii_digit() || matches!(ch, '.' | '-' | '/')).collect();
    let parts = num(&head);
    if head.contains('-') && parts.len() >= 3 && parts[0].len() == 4 {
        return NaiveDate::from_ymd_opt(parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?);
    }
    if head.contains('.') && parts.len() >= 3 {
        let y: i32 = parts[2].parse().ok()?;
        let y = if parts[2].len() == 2 { 2000 + y } else { y };
        return NaiveDate::from_ymd_opt(y, parts[1].parse().ok()?, parts[0].parse().ok()?);
    }
    // `18. Dezember 2026`
    if parts.len() == 1 {
        let after = rest[head.len()..].trim_start();
        for (i, m) in MONTHS.iter().enumerate() {
            if let Some(t) = after.strip_prefix(m) {
                let y: String = t.trim_start().chars().take_while(char::is_ascii_digit).collect();
                if y.len() == 4 {
                    return NaiveDate::from_ymd_opt(y.parse().ok()?, i as u32 + 1, parts[0].parse().ok()?);
                }
            }
        }
    }
    None
}

fn date_of(c: &Chars) -> Option<NaiveDate> {
    for l in DATE_LABELS {
        let n = l.chars().count();
        for p in c.find_label(l) {
            let mut j = p + n;
            while j < c.lc.len() && matches!(c.lc[j], ' ' | ':' | '\t' | '.') && !(c.lc[j] == '.' && c.lc.get(j + 1).is_some_and(char::is_ascii_digit)) {
                j += 1;
            }
            if let Some(d) = date_at(c, j) {
                return Some(d);
            }
        }
    }
    None
}

/// The first amount after label `p..p+n` on the same line (within 60 characters).
fn amount_after(c: &Chars, money: &[Money], p: usize, n: usize) -> Option<Decimal> {
    let from = p + n;
    let line_end = c.cs[from..].iter().position(|ch| *ch == '\n').map(|x| from + x).unwrap_or(c.cs.len());
    money.iter().find(|m| m.digits_at >= from && m.digits_at < line_end && m.digits_at <= from + 60).map(|m| m.value)
}

fn shipping_of(c: &Chars, money: &[Money]) -> Option<Decimal> {
    for l in SHIPPING_LABELS {
        let n = l.chars().count();
        for p in c.find_label(l) {
            if let Some(v) = amount_after(c, money, p, n) {
                return Some(v);
            }
        }
    }
    None
}

fn total_of(c: &Chars, money: &[Money]) -> Option<Decimal> {
    for l in TOTAL_LABELS {
        let n = l.chars().count();
        // the last one (totals stand at the end)
        if let Some(v) = c.find_label(l).into_iter().rev().find_map(|p| amount_after(c, money, p, n)) {
            return Some(v);
        }
    }
    None
}

fn payment_of(c: &Chars) -> Option<String> {
    for l in PAYMENT_LABELS {
        let n = l.chars().count();
        // glued (`ZahlungsartPayPal`) is allowed here: the method is looked up
        for p in c.find_word(l) {
            let j = skip_sep(c, p + n);
            let end = c.cs[j..].iter().position(|ch| *ch == '\n').map(|x| j + x).unwrap_or(c.cs.len()).min(j + 60);
            let rest: String = c.lc[j..end].iter().collect();
            if let Some((_, name)) = PAYMENTS.iter().find(|(k, _)| rest.contains(k)) {
                return Some(name.to_string());
            }
            let separated = c.lc.get(p + n).is_some_and(|ch| !ch.is_alphabetic());
            let raw = clean(&c.text(j, end));
            if separated && !raw.is_empty() {
                return Some(raw.chars().take(50).collect());
            }
        }
    }
    None
}

fn net_of(lc: &str) -> (bool, Option<String>) {
    let gross = ["inkl. mwst", "inkl. ust", "inkl mwst", "inkl. 19", "inkl. 7", "incl. vat", "including vat", "enthaltene mwst", "enthält mwst", "brutto", "inklusive mwst", "inklusive mehrwert", "inkl. mehrwert", "inkl mehrwert", "inklusive ust", "inkl. gesetzl"].iter().any(|k| lc.contains(k));
    let net = ["zzgl. mwst", "zzgl. ust", "zzgl mwst", "zuzüglich mwst", "zuzüglich der gesetzlichen", "zzgl. gesetzl", "exkl. mwst", "excl. vat", "excluding vat", "netto-preise", "nettopreise", "preise netto", "plus vat"].iter().any(|k| lc.contains(k));
    match (net, gross) {
        (true, false) => (true, None),
        (true, true) => (false, Some("Netto- und Bruttoangaben gefunden: Preise als brutto gelesen".into())),
        _ => (false, None),
    }
}

fn currency_of(cs: &[char], lc: &str) -> Option<String> {
    if cs.contains(&'€') || lc.contains("eur") {
        Some("EUR".into())
    } else if lc.contains("chf") {
        Some("CHF".into())
    } else if cs.contains(&'$') || lc.contains("usd") {
        Some("USD".into())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Positions
// ---------------------------------------------------------------------------

const H_ARTNR: &[&str] = &["artnr", "art.-nr", "art.nr", "art-nr", "artikelnr", "artikel-nr", "artikelnummer", "bestellnr", "bestell-nr", "best.-nr", "sku", "item no", "part no"];
const H_NAME: &[&str] = &["artikel", "bezeichnung", "beschreibung", "produkt", "description", "item"];
const H_QTY: &[&str] = &["anzahl", "menge", "stückzahl", "stück", "qty", "quantity", "anz."];
const H_UNIT: &[&str] = &["einzelpreis", "e-preis", "stückpreis", "unit price", "preis/st", "price"];
const H_TOTAL: &[&str] = &["gesamtpreis", "gesamt", "summe", "total", "betrag"];
const H_POS: &[&str] = &["pos.", "pos"];
const FOOTER: &[&str] = &[
    "zwischensumme",
    "summe",
    "gesamtsumme",
    "gesamtbetrag",
    "endbetrag",
    "versandkosten",
    "versand",
    "porto",
    "mwst",
    "mehrwertsteuer",
    "umsatzsteuer",
    "nettobetrag",
    "netto",
    "subtotal",
    "total",
    "zahlungsart",
    "lieferadresse",
    "rechnungsadresse",
    "shipping",
];

/// The header row of the position table.
#[derive(Debug)]
struct Header {
    /// first character after the header
    end: usize,
    /// columns when the header cells are separated by tabs: (artnr, name, qty, unit, total)
    cols: Option<[Option<usize>; 5]>,
    pos_column: bool,
}

fn hits(lc: &[char], from: usize, to: usize, words: &[&str]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for w in words {
        let p: Vec<char> = w.chars().collect();
        if to < p.len() {
            continue;
        }
        for i in from..=to.saturating_sub(p.len()) {
            if lc[i..i + p.len()] == p[..] {
                out.push((i, i + p.len()));
            }
        }
    }
    out
}

fn column_of(cell: &str) -> Option<usize> {
    let l = cell.trim().to_lowercase();
    if l.is_empty() {
        return None;
    }
    let has = |ws: &[&str]| ws.iter().any(|w| l.contains(w));
    if has(H_ARTNR) {
        Some(0)
    } else if has(H_UNIT) && !has(&["gesamt"]) {
        Some(3)
    } else if has(H_TOTAL) {
        Some(4)
    } else if has(H_QTY) {
        Some(2)
    } else if has(H_NAME) {
        Some(1)
    } else if l.starts_with("preis") {
        Some(3)
    } else {
        None
    }
}

fn find_header(c: &Chars) -> Option<Header> {
    let mut line_start = 0;
    while line_start < c.lc.len() {
        let line_end = c.lc[line_start..].iter().position(|ch| *ch == '\n').map(|x| line_start + x).unwrap_or(c.lc.len());
        let groups = [H_ARTNR, H_NAME, H_QTY, H_UNIT, H_TOTAL];
        let mut all: Vec<(usize, usize, usize)> = Vec::new();
        for (g, words) in groups.iter().enumerate() {
            for (a, b) in hits(&c.lc, line_start, line_end, words) {
                all.push((a, b, g));
            }
        }
        all.sort();
        // the chain of header words from the first one (gaps of at most 3 characters)
        if let Some(&(first, mut end, _)) = all.first() {
            let mut seen = [false; 5];
            for &(a, b, g) in &all {
                if a > end + 3 {
                    break;
                }
                seen[g] = true;
                end = end.max(b);
            }
            let n = seen.iter().filter(|s| **s).count();
            if n >= 3 && seen[2] && (seen[3] || seen[4]) {
                let text = c.text(line_start, line_end);
                let pos_column = H_POS.iter().any(|p| c.text(line_start, first).to_lowercase().trim().starts_with(p) || text.to_lowercase().trim_start().starts_with(p));
                let cols = if text.contains('\t') {
                    let mut cols = [None; 5];
                    for (i, cell) in text.split('\t').enumerate() {
                        if let Some(k) = column_of(cell) {
                            cols[k].get_or_insert(i);
                        }
                    }
                    (cols[2].is_some() && (cols[3].is_some() || cols[4].is_some())).then_some(cols)
                } else {
                    None
                };
                let end = if cols.is_some() { line_end } else { end };
                return Some(Header { end, cols, pos_column });
            }
        }
        line_start = line_end + 1;
    }
    None
}

/// Where the table ends: the first footer word at a line start or right after an amount.
fn table_end(c: &Chars, from: usize) -> usize {
    let mut best = c.cs.len();
    for w in FOOTER {
        for p in c.find_label(w) {
            if p < from || p >= best {
                continue;
            }
            let mut b = p;
            while b > from && matches!(c.cs[b - 1], ' ' | '\t') {
                b -= 1;
            }
            let before = if b == 0 { '\n' } else { c.cs[b - 1] };
            if b == from || before == '\n' || before == '€' || before.is_ascii_digit() || (b >= 3 && c.text(b - 3, b) == "EUR") {
                best = p;
            }
        }
    }
    best
}

/// Unit words that may follow a quantity (`12 St.`).
const UNIT_WORDS: &[&str] = &["stück", "stk.", "stk", "st.", "st", "pcs.", "pcs", "pc.", "pc", "x"];

/// A quantity at the end of `pre` (`… 12`, `… 12 St.`): (quantity, start of its digits).
fn trailing_qty(pre: &[char]) -> Option<(Decimal, usize)> {
    let mut e = pre.len();
    while e > 0 && pre[e - 1].is_whitespace() {
        e -= 1;
    }
    let lower: String = pre[..e].iter().collect::<String>().to_lowercase();
    for u in UNIT_WORDS {
        if lower.ends_with(u) {
            let s = e - u.chars().count();
            // the unit word stands alone (`12 St.` or `12St.`), not inside a word
            if s > 0 && !pre[s - 1].is_alphabetic() {
                e = s;
                break;
            }
        }
    }
    while e > 0 && pre[e - 1].is_whitespace() {
        e -= 1;
    }
    let mut s = e;
    while s > 0 && (pre[s - 1].is_ascii_digit() || pre[s - 1] == ',') {
        s -= 1;
    }
    if s == e || (s > 0 && !pre[s - 1].is_whitespace()) {
        return None;
    }
    let q = parse_num(&pre[s..e].iter().collect::<String>())?;
    (q > Decimal::ZERO).then_some((q, s))
}

/// A position before its two amounts: (name text, quantity, unit price) of every reading that fits.
fn readings(pre: &[char], unit: &Money, total: Decimal) -> Vec<(String, Decimal, Decimal)> {
    let mut out: Vec<(String, Decimal, Decimal)> = Vec::new();
    let mut push = |name: String, q: Decimal, u: Decimal| {
        if q > Decimal::ZERO && same_amount(q * u, total) && !out.iter().any(|(_, a, b)| *a == q && *b == u) {
            out.push((name, q, u));
        }
    };
    let pre_s: String = pre.iter().collect();
    if !unit.grouped {
        // the digits before the decimal separator: name tail | quantity | unit price
        let run: Vec<char> = unit.int_digits.chars().collect();
        for i in 0..run.len() {
            for j in i + 1..run.len() {
                let q: String = run[i..j].iter().collect();
                let u: String = run[j..].iter().collect();
                if q.starts_with('0') || (u.len() > 1 && u.starts_with('0')) {
                    continue;
                }
                let (Ok(q), Ok(u)) = (Decimal::from_str(&q), Decimal::from_str(&format!("{u}.{}", unit.frac))) else { continue };
                let tail: String = run[..i].iter().collect();
                // a quantity glued to the name must not leave a number glued to another number
                push(format!("{pre_s}{tail}"), q, u);
            }
        }
    }
    // the quantity apart (`… 12 St. 2,40 €`)
    if let Some((q, s)) = trailing_qty(pre) {
        push(pre[..s].iter().collect(), q, unit.value);
    }
    out
}

/// Article number and description of a position's text.
#[derive(Debug, Clone, PartialEq)]
enum Split {
    /// clear: (article number, description)
    Clear(Option<String>, String),
    /// digits glued to digits of the description: (the digit run, the rest)
    Glued(String, String),
}

fn norm_nr(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_uppercase()
}

fn split_artnr(text: &str, known: &[String], pos_column: bool) -> Split {
    let mut t = clean(text);
    // a leading position number (`1 455533 …`) when the table has a Pos column
    if pos_column {
        let mut it = t.splitn(2, ' ');
        if let (Some(a), Some(rest)) = (it.next(), it.next()) {
            if a.len() <= 3 && a.chars().all(|c| c.is_ascii_digit()) && rest.chars().next().is_some_and(|c| c.is_alphanumeric()) {
                t = rest.to_string();
            }
        }
    }
    // a known order number of the supplier at the start (the longest)
    let tn: Vec<char> = t.chars().collect();
    let mut best: Option<(usize, &String)> = None;
    for k in known {
        let kn: Vec<char> = norm_nr(k).chars().collect();
        if kn.len() < 3 {
            continue;
        }
        // walk the text, skipping separators inside the number
        let (mut i, mut m) = (0, 0);
        while i < tn.len() && m < kn.len() {
            let ch = tn[i].to_uppercase().next().unwrap_or(tn[i]);
            if ch == kn[m] {
                m += 1;
            } else if !(matches!(tn[i], ' ' | '-' | '.' | '/') && m > 0) {
                break;
            }
            i += 1;
        }
        // whole number matched and it does not go on with a letter-or-digit of the same kind
        if m == kn.len() && best.is_none_or(|(l, _)| i > l) {
            best = Some((i, k));
        }
    }
    if let Some((i, k)) = best {
        return Split::Clear(Some(k.trim().to_string()), clean(&tn[i..].iter().collect::<String>()));
    }
    let first: String = tn.iter().take_while(|c| !c.is_whitespace()).collect();
    let rest_after_first: String = tn.iter().skip(first.chars().count()).collect();
    let digits = first.chars().filter(char::is_ascii_digit).count();
    if digits >= 3 && first.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '/' | '.' | '_')) {
        let lead: String = first.chars().take_while(char::is_ascii_digit).collect();
        let after_lead: String = first.chars().skip(lead.chars().count()).collect();
        // a number standing alone (`464660 …`, `SMD-0603-10K …`)
        if after_lead.is_empty() || lead.len() < 3 {
            return Split::Clear(Some(first.trim_end_matches('.').to_string()), clean(&rest_after_first));
        }
        // digits glued to a unit (`45553310St.`): where the number ends is not known
        let low = after_lead.to_lowercase();
        let unit = UNIT_WORDS.iter().chain(["er", "mm", "cm", "m", "g", "kg", "ml", "l", "v", "a", "w", "%"].iter()).any(|u| low.starts_with(u) && !low[u.len()..].starts_with(|c: char| c.is_alphabetic()));
        if unit {
            return Split::Glued(lead, format!("{after_lead}{rest_after_first}"));
        }
        // one or two letters belong to the number (`1550B`)
        if after_lead.chars().count() <= 2 {
            return Split::Clear(Some(first.trim_end_matches('.').to_string()), clean(&rest_after_first));
        }
        // digits meet a word (`464660Sichtbox`)
        return Split::Clear(Some(lead), clean(&format!("{after_lead}{rest_after_first}")));
    }
    Split::Clear(None, t)
}

fn line_from(text: &str, q: Option<Decimal>, u: Option<Decimal>, total: Option<Decimal>, roh: &str, known: &[String], pos_column: bool) -> (Line, Option<Split>) {
    let split = split_artnr(text, known, pos_column);
    let line = Line { menge: q, einzelpreis: u, gesamtpreis: total, roh: clean(roh).chars().take(500).collect(), ..Default::default() };
    (line, Some(split))
}

/// Resolves glued article numbers with the length of the clear ones.
fn finish(mut rows: Vec<(Line, Option<Split>)>) -> Vec<Line> {
    let lens: Vec<usize> = rows
        .iter()
        .filter_map(|(_, s)| match s {
            Some(Split::Clear(Some(nr), _)) if nr.chars().all(|c| c.is_ascii_digit()) => Some(nr.len()),
            _ => None,
        })
        .collect();
    let consensus = match lens.first() {
        Some(l) if lens.iter().all(|x| x == l) => Some(*l),
        _ => None,
    };
    let mut out = Vec::new();
    for (mut line, split) in rows.drain(..) {
        match split {
            Some(Split::Clear(nr, name)) => {
                line.artikel_nr = nr;
                line.bezeichnung = Some(name).filter(|n| !n.is_empty());
            }
            Some(Split::Glued(run, rest)) => match consensus {
                Some(l) if run.len() == l => {
                    line.artikel_nr = Some(run);
                    line.bezeichnung = Some(clean(&rest));
                }
                Some(l) if run.len() > l => {
                    line.artikel_nr = Some(run[..l].to_string());
                    line.bezeichnung = Some(clean(&format!("{}{rest}", &run[l..])));
                }
                _ => {
                    line.unklar = true;
                    line.bezeichnung = Some(clean(&format!("{run}{rest}")));
                }
            },
            None => {}
        }
        out.push(line);
    }
    out
}

/// Positions of a table with tab-separated cells.
fn rows_by_columns(c: &Chars, from: usize, to: usize, cols: [Option<usize>; 5], known: &[String], pos_column: bool) -> Vec<Line> {
    let text = c.text(from, to);
    let mut rows = Vec::new();
    for l in text.lines() {
        if !l.contains('\t') || l.trim().is_empty() {
            continue;
        }
        let cells: Vec<&str> = l.split('\t').collect();
        let cell = |k: usize| cols[k].and_then(|i| cells.get(i)).map(|s| s.trim()).filter(|s| !s.is_empty());
        let q = cell(2).and_then(parse_num);
        let u = cell(3).and_then(parse_money_cell);
        let total = cell(4).and_then(parse_money_cell);
        if q.is_none() && u.is_none() && total.is_none() {
            continue;
        }
        let name = cell(1).unwrap_or("");
        let (mut line, split) = match cell(0) {
            Some(nr) => (
                Line { artikel_nr: Some(nr.to_string()), bezeichnung: Some(clean(name)).filter(|n| !n.is_empty()), menge: q, einzelpreis: u, gesamtpreis: total, roh: clean(l), unklar: false },
                None,
            ),
            None => line_from(name, q, u, total, l, known, pos_column),
        };
        let fits = match (q, u, total) {
            (Some(q), Some(u), Some(t)) => same_amount(q * u, t),
            (Some(_), Some(_), None) | (Some(_), None, Some(_)) => true,
            _ => false,
        };
        if !fits {
            line.unklar = true;
        }
        rows.push((line, split));
    }
    finish(rows)
}

/// Positions of text whose cells are not separated: each one ends with two amounts.
fn rows_by_amounts(c: &Chars, from: usize, to: usize, known: &[String], pos_column: bool, header: bool) -> Vec<Line> {
    let section = &c.cs[from..to];
    let mut money = scan_money(section);
    if money.iter().filter(|m| m.currency).count() >= 2 {
        money.retain(|m| m.currency);
    }
    let mut rows = Vec::new();
    let mut prev_end = 0;
    let mut k = 0;
    while k + 1 < money.len() {
        let (u, t) = (&money[k], &money[k + 1]);
        if t.start < u.end {
            k += 1;
            continue;
        }
        let between: String = section[u.end..t.start].iter().collect();
        if !between.trim().is_empty() || u.start < prev_end {
            k += 1;
            continue;
        }
        let pre = &section[prev_end..u.digits_at];
        let roh: String = section[prev_end..t.end].iter().collect();
        let r = readings(pre, u, t.value);
        match r.as_slice() {
            [(name, q, up)] => rows.push(line_from(name, Some(*q), Some(*up), Some(t.value), &roh, known, pos_column)),
            _ if header => rows.push((
                Line { bezeichnung: Some(clean(&pre.iter().collect::<String>())).filter(|n| !n.is_empty()), gesamtpreis: Some(t.value), unklar: true, roh: clean(&roh).chars().take(500).collect(), ..Default::default() },
                None,
            )),
            // without a table header only what fits is a position
            _ => {}
        }
        prev_end = t.end;
        k += 2;
    }
    finish(rows)
}

// ---------------------------------------------------------------------------
// The whole document
// ---------------------------------------------------------------------------

/// Reads `text` (mail text or PDF text; `subject` helps with the order
/// number). `known`: order numbers of the supplier's open order lines (cut
/// glued article numbers). Runs under `catch_unwind` like the e-invoice scan
/// (`einvoice_read`): a bug in the reader on an odd text costs this one
/// document (empty result with a note), never the fetch.
pub fn parse(subject: Option<&str>, text: &str, known: &[String]) -> Parsed {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| parse_text(subject, text, known))) {
        Ok(p) => p,
        Err(_) => Parsed { hinweise: vec!["Der Text der Auftragsbestätigung ließ sich nicht lesen (interner Fehler im Leser); bitte von Hand prüfen".into()], ..Default::default() },
    }
}

/// Whether a mail is an order confirmation (under `catch_unwind`; a panic: no).
pub fn detect_safe(subject: &str, text: &str, files: &[String]) -> Detect {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| detect(subject, text, files))).unwrap_or_default()
}

fn parse_text(subject: Option<&str>, text: &str, known: &[String]) -> Parsed {
    // mail bodies come with CRLF: one kind of line break for the reader
    let text = &text.replace("\r\n", "\n").replace('\r', "\n");
    let full = match subject {
        Some(s) if !s.trim().is_empty() => format!("{}\n\n{text}", s.trim()),
        _ => text.to_string(),
    };
    let c = Chars::new(&full);
    let lc: String = c.lc.iter().collect();
    let money = scan_money(&c.cs);
    let mut p = Parsed::default();
    let (bezug, ranges) = bezug_of(&c);
    let (auftrag, own) = auftrag_of(&c, &ranges);
    p.auftrag = auftrag;
    p.bezug = bezug.or(own);
    p.kunden_nr = first_token(&c, KUNDE_LABELS);
    p.datum = date_of(&c);
    p.zahlungsart = payment_of(&c);
    p.waehrung = currency_of(&c.cs, &lc);
    let (netto, note) = net_of(&lc);
    p.netto = netto;
    p.hinweise.extend(note);
    // positions only from the text itself (not the subject)
    let body_start = full.chars().count() - text.chars().count();
    let tc = Chars::new(text);
    match find_header(&tc) {
        Some(h) => {
            let end = table_end(&tc, h.end);
            p.positionen = match h.cols {
                Some(cols) => rows_by_columns(&tc, h.end, end, cols, known, h.pos_column),
                None => rows_by_amounts(&tc, h.end, end, known, h.pos_column, true),
            };
            // shipping and total after the table only (not a position named "Versand…")
            let after = Chars::new(&tc.text(end, tc.cs.len()));
            let am = scan_money(&after.cs);
            p.versand = shipping_of(&after, &am);
            p.summe = total_of(&after, &am);
        }
        None => {
            p.positionen = rows_by_amounts(&tc, 0, tc.cs.len(), known, false, false);
            let am: Vec<Money> = money.iter().filter(|m| m.digits_at >= body_start).cloned().collect();
            p.versand = shipping_of(&c, &am);
            p.summe = total_of(&c, &am);
        }
    }
    let unclear = p.positionen.iter().filter(|l| l.unklar).count();
    if unclear > 0 {
        p.hinweise.push(format!("{unclear} Position(en) nicht eindeutig gelesen: bitte prüfen"));
    }
    if p.positionen.is_empty() {
        p.hinweise.push("Keine Positionen erkannt".into());
    }
    p
}

#[cfg(test)]
#[path = "orderconf_parse_tests.rs"]
pub(crate) mod tests;
