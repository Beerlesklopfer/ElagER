// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reading bank statements (phase J4 of `docs/BUCHHALTUNG.md`): CAMT.053
//! (day statement) and CAMT.052 (intraday report) in the versions
//! `.001.02` – `.001.08`, MT940 (SWIFT text with the German `?20`–`?63`
//! subfields of `:86:`) and the PayPal activity CSV (German or English
//! headers, `;` or `,`, decimal comma or point). Pure functions, nothing is
//! stored here (`domain::bank` does that).
//!
//! * Only booked entries count: CAMT entries with a status other than `BOOK`
//!   and PayPal lines not completed are skipped with a note; PayPal lines in
//!   another currency than EUR as well (the journal is in euro).
//! * Amounts are signed: money in > 0, money out < 0. A CAMT entry with
//!   several transaction details of their own amounts (batch booking) gives
//!   one line per detail.
//! * PayPal: the fee of a transaction is a line of its own (reference
//!   `<code>-GEBUEHR`); the closing balance is the `Guthaben` column of the
//!   last line in time, when the export has it.
//! * XML without DTD (no entities), at most [`MAX_FILE`] bytes and
//!   [`MAX_NODES`] nodes.

use super::invalid;
use anyhow::Result;
use chrono::{Datelike, NaiveDate, NaiveTime};
use rust_decimal::Decimal;
use serde::Serialize;
use std::str::FromStr;

/// Largest statement file.
pub const MAX_FILE: usize = 20 * 1024 * 1024;
/// Most XML nodes of a CAMT file.
pub const MAX_NODES: u32 = 2_000_000;

pub const CAMT053: &str = "camt053";
pub const CAMT052: &str = "camt052";
pub const MT940: &str = "mt940";
pub const PAYPAL: &str = "paypal";

/// One line of a statement (signed amount).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub buchungstag: NaiveDate,
    pub valuta: Option<NaiveDate>,
    pub betrag: Decimal,
    pub waehrung: String,
    pub gegen_name: Option<String>,
    pub gegen_iban: Option<String>,
    pub gegen_bic: Option<String>,
    pub zweck: Option<String>,
    pub buchungstext: Option<String>,
    pub referenz: Option<String>,
    pub end_to_end: Option<String>,
    /// PayPal: the balance after this line
    pub saldo_nach: Option<Decimal>,
}

/// What a file holds.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Statement {
    pub format: String,
    /// the account the statement is of (CAMT IBAN; MT940 `:25:` as written)
    pub iban: Option<String>,
    pub konto_text: Option<String>,
    pub nummer: Option<String>,
    pub waehrung: Option<String>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    pub anfangssaldo: Option<Decimal>,
    pub endsaldo: Option<Decimal>,
    pub endsaldo_datum: Option<NaiveDate>,
    pub zeilen: Vec<Line>,
    pub hinweise: Vec<String>,
}

/// Recognises and reads a statement file.
pub fn parse(name: &str, bytes: &[u8]) -> Result<Statement> {
    if bytes.len() > MAX_FILE {
        return Err(invalid(format!("Kontoauszug {name} ist größer als {} MB", MAX_FILE >> 20)));
    }
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let start = body.iter().position(|b| !b.is_ascii_whitespace()).map(|i| &body[i..]).unwrap_or(&[]);
    if start.is_empty() {
        return Err(invalid(format!("Kontoauszug {name} ist leer")));
    }
    let mut st = if start.starts_with(b"<") {
        camt(body).map_err(|e| invalid(format!("CAMT-Datei {name} nicht lesbar: {e}")))?
    } else {
        let text = decode(body);
        if text.contains(":20:") && text.contains(":61:") || text.contains(":60F:") {
            mt940(&text).map_err(|e| invalid(format!("MT940-Datei {name} nicht lesbar: {e}")))?
        } else {
            paypal(&text).map_err(|e| invalid(format!("PayPal-CSV {name} nicht lesbar: {e}")))?
        }
    };
    let days: Vec<NaiveDate> = st.zeilen.iter().map(|l| l.buchungstag).collect();
    if st.von.is_none() {
        st.von = days.iter().min().copied();
    }
    if st.bis.is_none() {
        st.bis = days.iter().max().copied().or(st.endsaldo_datum);
    }
    Ok(st)
}

/// UTF-8 when it is, else Windows-1252 (MT940 and CSV of German banks).
fn decode(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(b).0.into_owned(),
    }
}

/// Collapses whitespace; None when empty.
fn clean(s: &str) -> Option<String> {
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then_some(t)
}

fn cut(s: Option<String>, n: usize) -> Option<String> {
    s.map(|s| s.chars().take(n).collect::<String>().trim_end().to_string()).filter(|s| !s.is_empty())
}

/// A usable IBAN (checked), else None.
fn iban_of(s: &str) -> Option<String> {
    super::validate::iban(s).ok()
}

/// References that are none.
fn reference(s: Option<&str>) -> Option<String> {
    let t = s?.trim();
    match t.to_uppercase().as_str() {
        "" | "NONREF" | "NOTPROVIDED" | "NOT PROVIDED" => None,
        _ => Some(t.chars().take(100).collect()),
    }
}

// ---------------------------------------------------------------------------
// CAMT.052 / CAMT.053
// ---------------------------------------------------------------------------

type Node<'a, 'i> = roxmltree::Node<'a, 'i>;

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

fn children<'a, 'i>(n: Node<'a, 'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    n.children().filter(move |c| c.is_element() && c.tag_name().name() == name)
}

fn path<'a, 'i>(n: Node<'a, 'i>, p: &[&str]) -> Option<Node<'a, 'i>> {
    p.iter().try_fold(n, |n, k| child(n, k))
}

fn text_at(n: Node, p: &[&str]) -> Option<String> {
    path(n, p).and_then(|x| x.text()).and_then(clean)
}

/// First descendant element `name` (any depth).
fn find<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.descendants().find(|c| c.is_element() && c.tag_name().name() == name)
}

/// `Dt` or the date of `DtTm` below `n`.
fn camt_date(n: Option<Node>) -> Option<NaiveDate> {
    let n = n?;
    let t = text_at(n, &["Dt"]).or_else(|| text_at(n, &["DtTm"]))?;
    NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok()
}

fn camt_amount(n: Node, sign_of: Node) -> Option<Decimal> {
    let a = Decimal::from_str(child(n, "Amt")?.text()?.trim()).ok()?;
    let ind = text_at(sign_of, &["CdtDbtInd"])?;
    Some(if ind == "DBIT" { -a } else { a })
}

fn camt(bytes: &[u8]) -> Result<Statement, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "kein UTF-8".to_string())?;
    let opt = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(text, opt).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    let ns = root.tag_name().namespace().unwrap_or("");
    let (format, wrapper, item) = if let Some(w) = child(root, "BkToCstmrStmt") {
        (CAMT053, w, "Stmt")
    } else if let Some(w) = child(root, "BkToCstmrAcctRpt") {
        (CAMT052, w, "Rpt")
    } else {
        return Err("weder CAMT.053 (BkToCstmrStmt) noch CAMT.052 (BkToCstmrAcctRpt)".into());
    };
    if !ns.is_empty() && !(ns.contains("camt.053.001.") || ns.contains("camt.052.001.")) {
        return Err(format!("Namensraum {ns} unbekannt (erwartet camt.052/camt.053 Version .001.02 bis .001.08)"));
    }
    if let Some(v) = ns.rsplit("camt.05").next().and_then(|s| s.rsplit('.').next()).and_then(|s| s.parse::<u32>().ok()) {
        if !(2..=8).contains(&v) {
            return Err(format!("Version .001.{v:02} nicht unterstützt (.001.02 bis .001.08)"));
        }
    }
    let mut st = Statement { format: format.into(), ..Default::default() };
    let mut parts = Vec::new();
    for s in children(wrapper, item) {
        let iban = text_at(s, &["Acct", "Id", "IBAN"]);
        let ccy = text_at(s, &["Acct", "Ccy"]);
        parts.push((iban, ccy, s));
    }
    if parts.is_empty() {
        return Err(format!("kein {item} in der Datei"));
    }
    let ibans: std::collections::BTreeSet<String> = parts.iter().filter_map(|p| p.0.clone()).collect();
    if ibans.len() > 1 {
        return Err(format!("Datei enthält Auszüge mehrerer Konten ({}) – je Konto eine Datei", ibans.into_iter().collect::<Vec<_>>().join(", ")));
    }
    st.iban = ibans.into_iter().next();
    st.konto_text = st.iban.clone();
    let mut skipped = 0;
    let mut closing: Option<(NaiveDate, Decimal)> = None;
    let mut opening: Option<(NaiveDate, Decimal)> = None;
    for (_, ccy, s) in &parts {
        if st.waehrung.is_none() {
            st.waehrung = ccy.clone();
        }
        if st.nummer.is_none() {
            st.nummer = cut(text_at(*s, &["ElctrncSeqNb"]).or_else(|| text_at(*s, &["LglSeqNb"])).or_else(|| text_at(*s, &["Id"])), 35);
        }
        if let Some(fr) = path(*s, &["FrToDt"]) {
            let f = text_at(fr, &["FrDtTm"]).and_then(|t| NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok());
            let t = text_at(fr, &["ToDtTm"]).and_then(|t| NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok());
            st.von = match (st.von, f) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            st.bis = match (st.bis, t) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
        }
        for bal in children(*s, "Bal") {
            let code = text_at(bal, &["Tp", "CdOrPrtry", "Cd"]).unwrap_or_default();
            let (Some(amount), Some(day)) = (camt_amount(bal, bal), camt_date(child(bal, "Dt"))) else { continue };
            match code.as_str() {
                "OPBD" | "PRCD" if opening.is_none_or(|(d, _)| day < d) => opening = Some((day, amount)),
                "CLBD" | "ITBD" if closing.is_none_or(|(d, _)| day >= d) => closing = Some((day, amount)),
                _ => {}
            }
        }
        for e in children(*s, "Ntry") {
            let status = text_at(e, &["Sts", "Cd"]).or_else(|| text_at(e, &["Sts"])).unwrap_or_else(|| "BOOK".into());
            if status != "BOOK" {
                skipped += 1;
                continue;
            }
            let Some(day) = camt_date(child(e, "BookgDt")).or_else(|| camt_date(child(e, "ValDt"))) else {
                return Err("Umsatz ohne Buchungsdatum".into());
            };
            let valuta = camt_date(child(e, "ValDt"));
            let total = camt_amount(e, e).ok_or("Umsatz ohne Betrag oder Soll/Haben-Kennzeichen")?;
            let ccy = child(e, "Amt").and_then(|a| a.attribute("Ccy")).unwrap_or("EUR").to_string();
            let bank_ref = reference(text_at(e, &["AcctSvcrRef"]).as_deref());
            let mut info = text_at(e, &["AddtlNtryInf"]);
            if text_at(e, &["RvslInd"]).as_deref() == Some("true") {
                info = Some(format!("Rückbuchung{}", info.map(|i| format!(": {i}")).unwrap_or_default()));
            }
            let details: Vec<Node> = children(e, "NtryDtls").flat_map(|d| children(d, "TxDtls").collect::<Vec<_>>()).collect();
            // a batch booking with amounts per detail: one line each – only when the
            // details add up to the entry in its currency (else the entry stays one line)
            let split = details.len() > 1 && {
                let parts: Vec<Option<Decimal>> = details.iter().map(|d| tx_amount(*d, e)).collect();
                let same_ccy = details.iter().all(|d| tx_ccy(*d).is_none_or(|c| c == ccy));
                let whole = parts.iter().all(Option::is_some) && same_ccy && parts.iter().flatten().copied().sum::<Decimal>() == total;
                if !whole && parts.iter().any(Option::is_some) {
                    st.hinweise.push(format!(
                        "Sammelbuchung vom {} über {} {ccy}: Einzelposten ergeben nicht den Betrag bzw. andere Währung – als ein Umsatz übernommen",
                        day.format("%d.%m.%Y"),
                        total
                    ));
                }
                whole
            };
            let list: Vec<(Option<Node>, Decimal, Option<String>)> = if split {
                details.iter().enumerate().map(|(i, d)| (Some(*d), tx_amount(*d, e).unwrap_or_default(), bank_ref.as_ref().map(|r| format!("{r}/{}", i + 1)))).collect()
            } else {
                vec![(details.first().copied(), total, bank_ref.clone())]
            };
            for (d, amount, r) in list {
                if amount.is_zero() {
                    continue;
                }
                let mut line = Line {
                    buchungstag: day,
                    valuta,
                    betrag: amount,
                    waehrung: ccy.clone(),
                    gegen_name: None,
                    gegen_iban: None,
                    gegen_bic: None,
                    zweck: None,
                    buchungstext: cut(info.clone(), 100),
                    referenz: r,
                    end_to_end: None,
                    saldo_nach: None,
                };
                if let Some(d) = d {
                    let incoming = amount > Decimal::ZERO;
                    let (party, acct, agent) = if incoming { ("Dbtr", "DbtrAcct", "DbtrAgt") } else { ("Cdtr", "CdtrAcct", "CdtrAgt") };
                    let parties = child(d, "RltdPties");
                    line.gegen_name = cut(parties.and_then(|p| child(p, party)).and_then(|p| find(p, "Nm")).and_then(|n| n.text()).and_then(clean), 140);
                    line.gegen_iban = parties.and_then(|p| child(p, acct)).and_then(|a| find(a, "IBAN")).and_then(|n| n.text()).and_then(iban_of);
                    line.gegen_bic = child(d, "RltdAgts")
                        .and_then(|a| child(a, agent))
                        .and_then(|a| find(a, "BIC").or_else(|| find(a, "BICFI")))
                        .and_then(|n| n.text())
                        .and_then(clean)
                        .map(|b| b.chars().take(11).collect());
                    let mut purpose: Vec<String> = Vec::new();
                    if let Some(rmt) = child(d, "RmtInf") {
                        purpose.extend(children(rmt, "Ustrd").filter_map(|u| u.text()).filter_map(clean));
                        for s in children(rmt, "Strd") {
                            if let Some(r) = path(s, &["CdtrRefInf", "Ref"]).and_then(|n| n.text()).and_then(clean) {
                                purpose.push(r);
                            }
                        }
                    }
                    line.zweck = (!purpose.is_empty()).then(|| purpose.join(" "));
                    line.end_to_end = reference(text_at(d, &["Refs", "EndToEndId"]).as_deref());
                    if line.referenz.is_none() {
                        line.referenz = reference(text_at(d, &["Refs", "AcctSvcrRef"]).as_deref());
                    }
                    if let Some(t) = text_at(d, &["AddtlTxInf"]) {
                        line.buchungstext = cut(Some(t), 100);
                    }
                }
                if line.zweck.is_none() {
                    line.zweck = info.clone();
                }
                st.zeilen.push(line);
            }
        }
    }
    if skipped > 0 {
        st.hinweise.push(format!("{skipped} vorgemerkte bzw. nicht gebuchte Umsätze (Status ≠ BOOK) nicht übernommen"));
    }
    st.anfangssaldo = opening.map(|o| o.1);
    if let Some((d, a)) = closing {
        st.endsaldo = Some(a);
        st.endsaldo_datum = Some(d);
    }
    Ok(st)
}

/// The amount of a transaction detail (signed by its own indicator, else the entry's).
/// Currency of a detail's amount, when it names one.
fn tx_ccy(d: Node) -> Option<String> {
    path(d, &["AmtDtls", "TxAmt", "Amt"]).or_else(|| child(d, "Amt")).and_then(|a| a.attribute("Ccy")).map(str::to_string)
}

fn tx_amount(d: Node, entry: Node) -> Option<Decimal> {
    let amt = path(d, &["AmtDtls", "TxAmt", "Amt"]).or_else(|| child(d, "Amt"))?;
    let a = Decimal::from_str(amt.text()?.trim()).ok()?;
    let ind = text_at(d, &["CdtDbtInd"]).or_else(|| text_at(entry, &["CdtDbtInd"]))?;
    Some(if ind == "DBIT" { -a } else { a })
}

// ---------------------------------------------------------------------------
// MT940
// ---------------------------------------------------------------------------

/// `YYMMDD` (00–79: 2000s).
fn yymmdd(s: &str) -> Option<NaiveDate> {
    let y: i32 = s.get(0..2)?.parse().ok()?;
    let m: u32 = s.get(2..4)?.parse().ok()?;
    let d: u32 = s.get(4..6)?.parse().ok()?;
    NaiveDate::from_ymd_opt(if y < 80 { 2000 + y } else { 1900 + y }, m, d)
}

/// An MT940 amount: digits with a decimal comma.
fn mt_amount(s: &str) -> Option<Decimal> {
    let s = s.trim();
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit() || c == ',') {
        return None;
    }
    let t = s.replace(',', ".");
    let t = t.strip_suffix('.').unwrap_or(&t);
    Decimal::from_str(t).ok()
}

/// `:60F:`/`:62F:` balance: C|D, YYMMDD, currency, amount.
fn mt_balance(v: &str) -> Option<(NaiveDate, String, Decimal)> {
    let v = v.trim();
    let sign = v.get(0..1)?;
    let day = yymmdd(v.get(1..7)?)?;
    let ccy = v.get(7..10)?.to_string();
    let a = mt_amount(v.get(10..)?)?;
    Some((day, ccy, if sign == "D" { -a } else { a }))
}

/// The fields of one `:86:` (German structured `?NN`, else free text).
#[derive(Default)]
struct Details {
    text: Option<String>,
    purpose: Option<String>,
    bic: Option<String>,
    account: Option<String>,
    name: Option<String>,
    e2e: Option<String>,
}

fn mt_details(v: &str) -> Details {
    let raw: String = v.lines().collect::<Vec<_>>().join("");
    let mut d = Details::default();
    // structured: three digits (GVC) and a separator, usually '?'
    let b = raw.as_bytes();
    let structured = b.len() > 4 && b[..3].iter().all(u8::is_ascii_digit) && !b[3].is_ascii_alphanumeric();
    if !structured {
        d.purpose = clean(&raw);
        return d;
    }
    let sep = raw[3..].chars().next().unwrap_or('?');
    let mut purpose = String::new();
    let mut name = String::new();
    for part in raw[3..].split(sep).skip(1) {
        let (code, val) = (part.get(..2).unwrap_or(""), part.get(2..).unwrap_or(""));
        match code {
            "00" => d.text = clean(val),
            "20" | "21" | "22" | "23" | "24" | "25" | "26" | "27" | "28" | "29" | "60" | "61" | "62" | "63" => purpose.push_str(val),
            "30" => d.bic = clean(val),
            "31" => d.account = clean(val),
            "32" | "33" => name.push_str(val),
            _ => {}
        }
    }
    // SEPA keywords inside the purpose: SVWZ+ is the purpose proper, EREF+ the end-to-end id
    let keys = ["EREF+", "KREF+", "MREF+", "CRED+", "DEBT+", "SVWZ+", "ABWA+", "ABWE+", "COAM+", "OAMT+", "IBAN+", "BIC+"];
    let at = |k: &str| purpose.find(k);
    let value_of = |k: &str| -> Option<String> {
        let i = at(k)? + k.len();
        let end = keys.iter().filter_map(|o| purpose[i..].find(o)).min().map(|e| i + e).unwrap_or(purpose.len());
        clean(&purpose[i..end])
    };
    d.e2e = value_of("EREF+");
    d.purpose = value_of("SVWZ+").or_else(|| clean(&purpose));
    if d.purpose.is_some() && at("SVWZ+").is_some() {
        // keep the references searchable: invoice numbers sometimes stand in EREF
        if let Some(e) = &d.e2e {
            d.purpose = Some(format!("{} {e}", d.purpose.clone().unwrap_or_default()));
        }
    }
    d.name = clean(&name);
    d
}

fn mt940(text: &str) -> Result<Statement, String> {
    // fields: ":NN[A]:" at the start of a line; continuation lines belong to the last field
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let l = line.trim_end_matches('\r');
        let tag = l.strip_prefix(':').and_then(|r| r.find(':').filter(|i| (2..=3).contains(i)).map(|i| (r[..i].to_string(), r[i + 1..].to_string())));
        match tag {
            Some((t, v)) if t.chars().take(2).all(|c| c.is_ascii_digit()) => fields.push((t, v)),
            _ if l.trim() == "-" || l.starts_with("{") || l.trim().is_empty() => {}
            _ => {
                if let Some(f) = fields.last_mut() {
                    f.1.push('\n');
                    f.1.push_str(l);
                }
            }
        }
    }
    if !fields.iter().any(|(t, _)| t == "61" || t.starts_with("60")) {
        return Err("keine Felder :60F: oder :61:".into());
    }
    let mut st = Statement { format: MT940.into(), ..Default::default() };
    let mut accounts = std::collections::BTreeSet::new();
    let mut last: Option<usize> = None;
    for (t, v) in &fields {
        match t.as_str() {
            "25" => {
                let a = v.trim().to_string();
                accounts.insert(a.split('/').map(str::trim).collect::<Vec<_>>().join("/"));
                if st.konto_text.is_none() {
                    st.konto_text = cut(Some(a.clone()), 34);
                    // an IBAN, possibly with the currency appended
                    let compact: String = a.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                    st.iban = iban_of(&compact).or_else(|| compact.get(..compact.len().saturating_sub(3)).and_then(iban_of));
                }
            }
            "28C" | "28" => {
                if st.nummer.is_none() {
                    st.nummer = cut(clean(v), 35);
                }
            }
            "60F" | "60M" => {
                let (day, ccy, a) = mt_balance(v).ok_or_else(|| format!("Anfangssaldo :{t}: unlesbar: {v}"))?;
                if st.anfangssaldo.is_none() {
                    st.anfangssaldo = Some(a);
                    st.von = Some(day);
                    st.waehrung = Some(ccy);
                }
            }
            "62F" | "62M" => {
                let (day, _, a) = mt_balance(v).ok_or_else(|| format!("Endsaldo :{t}: unlesbar: {v}"))?;
                if st.endsaldo_datum.is_none_or(|d| day >= d) {
                    st.endsaldo = Some(a);
                    st.endsaldo_datum = Some(day);
                }
            }
            "61" => {
                let line = mt_line(v, st.waehrung.as_deref().unwrap_or("EUR")).ok_or_else(|| format!("Umsatzzeile :61: unlesbar: {}", v.lines().next().unwrap_or("")))?;
                st.zeilen.push(line);
                last = Some(st.zeilen.len() - 1);
            }
            "86" => {
                if let Some(i) = last.take() {
                    let d = mt_details(v);
                    let l = &mut st.zeilen[i];
                    l.zweck = cut(d.purpose, 2000);
                    if d.text.is_some() {
                        l.buchungstext = cut(d.text, 100);
                    }
                    l.gegen_name = cut(d.name, 140);
                    l.gegen_iban = d.account.as_deref().and_then(iban_of);
                    l.gegen_bic = d.bic.map(|b| b.chars().take(11).collect());
                    l.end_to_end = reference(d.e2e.as_deref());
                }
            }
            _ => {}
        }
    }
    if accounts.len() > 1 {
        return Err(format!("Datei enthält Auszüge mehrerer Konten ({}) – je Konto eine Datei", accounts.into_iter().collect::<Vec<_>>().join(", ")));
    }
    Ok(st)
}

/// `:61:` – YYMMDD [MMDD] C|D|RC|RD [funds code] amount N<type> customer ref [//bank ref] [\n details].
fn mt_line(v: &str, ccy: &str) -> Option<Line> {
    let first = v.lines().next()?.trim();
    let valuta = yymmdd(first.get(0..6)?)?;
    let mut rest = &first[6..];
    let mut booked = valuta;
    if rest.len() >= 4 && rest[..4].chars().all(|c| c.is_ascii_digit()) {
        let m: u32 = rest[..2].parse().ok()?;
        let d: u32 = rest[2..4].parse().ok()?;
        // the entry date may lie in the year before or after the value date
        let candidates = [valuta.year() - 1, valuta.year(), valuta.year() + 1];
        booked = candidates.iter().filter_map(|y| NaiveDate::from_ymd_opt(*y, m, d)).min_by_key(|x| (*x - valuta).num_days().abs())?;
        rest = &rest[4..];
    }
    let (sign, after) = if let Some(r) = rest.strip_prefix("RC") {
        (-1, r)
    } else if let Some(r) = rest.strip_prefix("RD") {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('C') {
        (1, r)
    } else {
        (-1, rest.strip_prefix('D')?)
    };
    // optional funds code (third letter of the currency)
    let after = match after.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => &after[1..],
        _ => after,
    };
    let n = after.find(|c: char| !(c.is_ascii_digit() || c == ','))?;
    let a = mt_amount(&after[..n])?;
    let tail = &after[n..];
    // N + three characters of the transaction type, then the references
    let refs = tail.get(4..).unwrap_or("");
    let bank_ref = refs.split_once("//").map(|(_, b)| b.trim().to_string());
    let reversal = rest.starts_with('R');
    Some(Line {
        buchungstag: booked,
        valuta: Some(valuta),
        betrag: if sign < 0 { -a } else { a },
        waehrung: ccy.to_string(),
        gegen_name: None,
        gegen_iban: None,
        gegen_bic: None,
        zweck: None,
        buchungstext: reversal.then(|| "Rückbuchung".to_string()),
        referenz: reference(bank_ref.as_deref()),
        end_to_end: None,
        saldo_nach: None,
    })
}

// ---------------------------------------------------------------------------
// PayPal activity CSV
// ---------------------------------------------------------------------------

/// An amount of a PayPal export: `1.234,56`, `-12,34`, `1,234.56`, `12.50`.
/// The separator followed by exactly two digits at the end is the decimal one.
pub(crate) fn csv_amount(s: &str) -> Option<Decimal> {
    let t: String = s.trim().chars().filter(|c| !c.is_whitespace() && *c != '\u{a0}' && *c != '€').collect();
    if t.is_empty() {
        return None;
    }
    let (neg, digits) = match t.strip_prefix('-') {
        Some(r) => (true, r.to_string()),
        None => (false, t.strip_prefix('+').unwrap_or(&t).to_string()),
    };
    if !digits.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') {
        return None;
    }
    let (int, frac) = match digits.rfind(['.', ',']) {
        Some(i) if digits.len() - i - 1 == 2 => (&digits[..i], &digits[i + 1..]),
        Some(_) => return None,
        None => (digits.as_str(), "0"),
    };
    let int: String = int.chars().filter(char::is_ascii_digit).collect();
    let d = Decimal::from_str(&format!("{}.{frac}", if int.is_empty() { "0" } else { &int })).ok()?;
    Some(if neg { -d } else { d })
}

/// `31.12.2026` or `2026-12-31`; slashes are ambiguous (day/month order) and refused.
fn csv_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    NaiveDate::parse_from_str(s, "%d.%m.%Y").ok().or_else(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
}

/// Column names (German, English) of the export.
const COLS: &[(&str, &[&str])] = &[
    ("datum", &["datum", "date"]),
    ("zeit", &["uhrzeit", "time"]),
    ("name", &["name"]),
    ("typ", &["typ", "type"]),
    ("status", &["status"]),
    ("waehrung", &["währung", "waehrung", "currency"]),
    ("brutto", &["brutto", "gross"]),
    ("gebuehr", &["gebühr", "gebuehr", "fee"]),
    ("netto", &["netto", "net"]),
    ("code", &["transaktionscode", "transaction id"]),
    ("bezug", &["zugehöriger transaktionscode", "reference txn id"]),
    ("betreff", &["betreff", "subject"]),
    ("hinweis", &["hinweis", "note"]),
    ("rechnung", &["rechnungsnummer", "invoice number"]),
    ("artikel", &["artikelbezeichnung", "item title"]),
    ("guthaben", &["guthaben", "balance"]),
    ("wirkung", &["auswirkung auf guthaben", "balance impact"]),
    ("email_von", &["absender e-mail-adresse", "from email address"]),
    ("email_an", &["empfänger e-mail-adresse", "to email address"]),
];

fn paypal(text: &str) -> Result<Statement, String> {
    let text = text.trim_start_matches('\u{feff}');
    let header = text.lines().next().ok_or("leer")?;
    let delim = if header.matches(';').count() > header.matches(',').count() { b';' } else { b',' };
    let mut rd = csv::ReaderBuilder::new().delimiter(delim).flexible(true).has_headers(true).from_reader(text.as_bytes());
    let heads: Vec<String> = rd.headers().map_err(|e| e.to_string())?.iter().map(|h| h.trim().trim_matches('"').to_lowercase()).collect();
    let col = |k: &str| -> Option<usize> {
        let names = COLS.iter().find(|c| c.0 == k)?.1;
        heads.iter().position(|h| names.contains(&h.as_str()))
    };
    let (Some(c_date), Some(c_gross), Some(c_code)) = (col("datum"), col("brutto"), col("code")) else {
        return Err("Spalten Datum, Brutto und Transaktionscode fehlen – ist das der Aktivitäten-Export von PayPal (CSV)?".into());
    };
    let mut st = Statement { format: PAYPAL.into(), waehrung: Some("EUR".into()), ..Default::default() };
    let (mut pending, mut foreign, mut memo) = (0, 0, 0);
    let mut rows: Vec<(NaiveDate, Option<NaiveTime>, Line, Option<Line>)> = Vec::new();
    for (i, rec) in rd.records().enumerate() {
        let rec = rec.map_err(|e| format!("Zeile {}: {e}", i + 2))?;
        let get = |c: Option<usize>| c.and_then(|c| rec.get(c)).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if rec.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let raw_date = get(Some(c_date)).ok_or(format!("Zeile {}: Datum fehlt", i + 2))?;
        let day = csv_date(&raw_date).ok_or(format!("Zeile {}: Datum „{raw_date}“ nicht lesbar (TT.MM.JJJJ oder JJJJ-MM-TT; den deutschen Export wählen)", i + 2))?;
        if let Some(s) = get(col("status")) {
            let s = s.to_lowercase();
            if !(s == "abgeschlossen" || s == "completed") {
                pending += 1;
                continue;
            }
        }
        if get(col("wirkung")).is_some_and(|w| w.eq_ignore_ascii_case("memo")) {
            memo += 1;
            continue;
        }
        let ccy = get(col("waehrung")).unwrap_or_else(|| "EUR".into()).to_uppercase();
        if ccy != "EUR" {
            foreign += 1;
            continue;
        }
        let raw = get(Some(c_gross)).unwrap_or_default();
        let gross = csv_amount(&raw).ok_or(format!("Zeile {}: Brutto „{raw}“ nicht lesbar", i + 2))?;
        let fee = match get(col("gebuehr")) {
            Some(f) => csv_amount(&f).ok_or(format!("Zeile {}: Gebühr „{f}“ nicht lesbar", i + 2))?,
            None => Decimal::ZERO,
        };
        let balance = match get(col("guthaben")) {
            Some(b) => Some(csv_amount(&b).ok_or(format!("Zeile {}: Guthaben „{b}“ nicht lesbar", i + 2))?),
            None => None,
        };
        let code = get(Some(c_code));
        let time = get(col("zeit")).and_then(|t| NaiveTime::parse_from_str(&t, "%H:%M:%S").ok());
        let typ = get(col("typ"));
        let mut purpose: Vec<String> = Vec::new();
        for k in ["betreff", "hinweis", "rechnung", "artikel"] {
            if let Some(v) = get(col(k)) {
                if !purpose.contains(&v) {
                    purpose.push(v);
                }
            }
        }
        if let Some(b) = get(col("bezug")) {
            purpose.push(format!("Bezug {b}"));
        }
        let partner = get(col("name")).or_else(|| if gross > Decimal::ZERO { get(col("email_von")) } else { get(col("email_an")) });
        let main = (!gross.is_zero()).then(|| Line {
            buchungstag: day,
            valuta: None,
            betrag: gross,
            waehrung: ccy.clone(),
            gegen_name: cut(partner.clone(), 140),
            gegen_iban: None,
            gegen_bic: None,
            zweck: cut((!purpose.is_empty()).then(|| purpose.join(" ")), 2000),
            buchungstext: cut(typ.clone(), 100),
            referenz: code.clone(),
            end_to_end: None,
            // the balance after the fee when there is one
            saldo_nach: if fee.is_zero() { balance } else { None },
        });
        let fee_line = (!fee.is_zero()).then(|| Line {
            buchungstag: day,
            valuta: None,
            betrag: fee,
            waehrung: ccy.clone(),
            gegen_name: Some("PayPal".into()),
            gegen_iban: None,
            gegen_bic: None,
            zweck: Some(format!("PayPal-Gebühr zu {}{}", code.clone().unwrap_or_default(), partner.as_ref().map(|p| format!(" ({p})")).unwrap_or_default())),
            buchungstext: Some("Gebühr".into()),
            referenz: code.as_ref().map(|c| format!("{c}-GEBUEHR")),
            end_to_end: None,
            saldo_nach: balance,
        });
        let Some(main) = main.or_else(|| fee_line.clone()) else { continue };
        let fee_line = if main.buchungstext.as_deref() == Some("Gebühr") && main.referenz == fee_line.as_ref().and_then(|f| f.referenz.clone()) { None } else { fee_line };
        rows.push((day, time, main, fee_line));
    }
    // the export is newest first: in time order, ties kept in file order
    if rows.first().map(|r| (r.0, r.1)) > rows.last().map(|r| (r.0, r.1)) {
        rows.reverse();
    }
    rows.sort_by_key(|r| (r.0, r.1));
    for (_, _, main, fee) in rows {
        st.zeilen.push(main);
        st.zeilen.extend(fee);
    }
    if let Some(l) = st.zeilen.iter().rev().find(|l| l.saldo_nach.is_some()) {
        st.endsaldo = l.saldo_nach;
        st.endsaldo_datum = Some(l.buchungstag);
    }
    if pending > 0 {
        st.hinweise.push(format!("{pending} nicht abgeschlossene Zeilen (Status ≠ Abgeschlossen) nicht übernommen"));
    }
    if memo > 0 {
        st.hinweise.push(format!("{memo} Zeilen ohne Auswirkung auf das Guthaben (Memo) nicht übernommen"));
    }
    if foreign > 0 {
        st.hinweise.push(format!("{foreign} Zeilen in fremder Währung nicht übernommen (das Journal führt Euro) – Umrechnung prüfen"));
    }
    Ok(st)
}

#[cfg(test)]
#[path = "bankimport_tests.rs"]
pub(crate) mod tests;
