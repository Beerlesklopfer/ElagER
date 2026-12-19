// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What a read code means: ElagER's own codes (`EL-V<variant>`, `EL-K<box>`, `EL-P<project>`,
//! `EL-R<reserve place>`) or the
//! label of a supplier's bag. Pure parsing, no database:
//!
//! - ISO/IEC 15434 (DigiKey, Mouser and others, Data Matrix or PDF417):
//!   `[)>` RS `06` GS field GS field … RS EOT, every field a data identifier
//!   (ANSI MH10.8.2) followed by its value: `P` customer part number (DigiKey: its own
//!   number unless the customer set one), `1P` manufacturer part number, `30P` DigiKey
//!   part number, `Q` quantity, `K` purchase order, `1K` sales order, `1T` lot,
//!   `9D`/`10D` date code, `4L` country of origin, `1V` manufacturer. Only DigiKey is
//!   named as the supplier (`30P`, its `Z` fields or a number ending in `-ND`); the other
//!   distributors' labels look alike and stay unnamed.
//! - LCSC (QR): `{pbn:…,on:SO…,pc:C17414,pm:0805W8F1001T5E,qty:100,…}`.
//! - TME (QR): `QTY:100 PN:… MFR:… MPN:… PO:…` separated by spaces.
//! - anything else (EAN of a Reichelt bag, an article number) stays plain text.

use serde::Serialize;

/// Fields read from a supplier's label; what the label does not carry stays empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Label {
    /// Supplier the payload belongs to (DigiKey, Mouser, LCSC, TME), if recognisable.
    pub supplier: Option<String>,
    /// Manufacturer part number.
    pub mpn: Option<String>,
    /// The supplier's own part number (order number, e.g. `296-1234-1-ND`, `C17414`).
    pub supplier_pn: Option<String>,
    /// ISO 15434 `P` that is not certainly the supplier's number: the customer's own part
    /// number. Shown, not looked up as an order number.
    pub customer_pn: Option<String>,
    pub quantity: Option<f64>,
    pub manufacturer: Option<String>,
    /// Sales order or purchase order.
    pub order: Option<String>,
    pub lot: Option<String>,
    pub date_code: Option<String>,
    pub country: Option<String>,
}

impl Label {
    fn is_empty(&self) -> bool {
        self.mpn.is_none() && self.supplier_pn.is_none() && self.customer_pn.is_none() && self.quantity.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Meaning {
    /// Kanban card `EL-V<variant>`.
    Variant { id: i64 },
    /// Box label `EL-K<box>`.
    Box { id: i64 },
    /// Project label `EL-P<project>`.
    Project { id: i64 },
    /// Label of a bag in the reserve store `EL-R<reserve place>` (a `bauteilkiste` row).
    Reserve { id: i64 },
    /// A supplier's bag label.
    Label(Label),
    /// Plain text (EAN, article number, …).
    Plain { text: String },
}

const RS: char = '\u{1e}';
const GS: char = '\u{1d}';
const EOT: char = '\u{04}';

/// Reads what the text of one code means.
pub fn interpret(text: &str) -> Meaning {
    if let Some((kind, id)) = super::search::scan_code(text) {
        return match kind {
            'V' => Meaning::Variant { id },
            'P' => Meaning::Project { id },
            'R' => Meaning::Reserve { id },
            _ => Meaning::Box { id },
        };
    }
    if let Some(l) = iso15434(text).or_else(|| lcsc(text)).or_else(|| tme(text)) {
        return Meaning::Label(l);
    }
    Meaning::Plain { text: clean(text) }
}

/// Visible text: control characters dropped, outer spaces trimmed.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
}

fn some(s: &str) -> Option<String> {
    let s = clean(s);
    (!s.is_empty()).then_some(s)
}

/// Largest quantity believed from a label.
const MAX_QUANTITY: f64 = 1e7;

/// A quantity as printed: whole pieces, digits only, at most [`MAX_QUANTITY`].
fn quantity(s: &str) -> Option<f64> {
    let s = clean(s);
    if s.is_empty() || s.len() > 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<f64>().ok().filter(|q| *q <= MAX_QUANTITY)
}

/// Splits a field into its data identifier (up to three digits and a letter) and value.
fn data_identifier(field: &str) -> Option<(&str, &str)> {
    let digits = field.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 3 {
        return None;
    }
    let letter = field.as_bytes().get(digits)?;
    letter.is_ascii_uppercase().then(|| field.split_at(digits + 1))
}

/// ISO/IEC 15434 with format 06 (data identifiers); also without the envelope when at
/// least three fields are separated by GS (a single GS is too weak a sign).
fn iso15434(text: &str) -> Option<Label> {
    let envelope = text.trim_start().strip_prefix("[)>");
    let body = match envelope {
        Some(rest) => {
            let rest = rest.trim_start_matches(RS);
            // format 06; other formats (e.g. 05 = GS1) are not read here
            rest.strip_prefix("06")?
        }
        None if text.matches(GS).count() >= 2 => text,
        None => return None,
    };
    let mut l = Label::default();
    let mut digikey = false;
    let mut known = 0;
    for field in body.split([GS, RS, EOT]) {
        let field = field.trim_matches(|c: char| c.is_control() || c == ' ');
        let Some((di, value)) = data_identifier(field) else { continue };
        let set = |slot: &mut Option<String>| {
            if slot.is_none() {
                *slot = some(value);
            }
        };
        match di {
            "P" => set(&mut l.customer_pn),
            "1P" => set(&mut l.mpn),
            "30P" => {
                // DigiKey's own part number wins over the customer part number
                if let Some(v) = some(value) {
                    l.supplier_pn = Some(v);
                }
                digikey = true;
            }
            "Q" => l.quantity = l.quantity.or_else(|| quantity(value)),
            "1K" => l.order = some(value).or(l.order.take()),
            "K" => set(&mut l.order),
            "1T" => set(&mut l.lot),
            "9D" | "10D" => set(&mut l.date_code),
            "4L" => set(&mut l.country),
            "1V" => set(&mut l.manufacturer),
            "11Z" | "12Z" | "13Z" | "20Z" => digikey = true,
            _ => continue,
        }
        known += 1;
    }
    if known == 0 || (envelope.is_none() && known < 2) || l.is_empty() {
        return None;
    }
    // a P ending in -ND is DigiKey's own number (no customer number set): an order number
    if l.supplier_pn.is_none() && l.customer_pn.as_deref().is_some_and(|p| p.to_ascii_uppercase().ends_with("-ND")) {
        l.supplier_pn = l.customer_pn.take();
    }
    if l.supplier_pn.as_deref().is_some_and(|p| p.to_ascii_uppercase().ends_with("-ND")) {
        digikey = true;
    }
    // DigiKey repeats its number in P when the customer set none
    if l.customer_pn.is_some() && l.customer_pn == l.supplier_pn {
        l.customer_pn = None;
    }
    l.supplier = digikey.then(|| "DigiKey".into());
    Some(l)
}

/// LCSC: `{pbn:…,on:…,pc:C…,pm:…,qty:…,mc:…,…}`.
fn lcsc(text: &str) -> Option<Label> {
    let t = text.trim();
    let inner = t.strip_prefix('{')?;
    let inner = inner.strip_suffix('}').unwrap_or(inner);
    let mut l = Label { supplier: Some("LCSC".into()), ..Default::default() };
    let mut known = false;
    for pair in inner.split(',') {
        let Some((k, v)) = pair.split_once(':') else { continue };
        let v = v.trim().trim_matches('"');
        let v = if v.eq_ignore_ascii_case("null") { "" } else { v };
        match k.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "pc" => l.supplier_pn = some(v),
            "pm" => l.mpn = some(v),
            "qty" => l.quantity = quantity(v),
            "on" => l.order = some(v),
            "pbn" => l.lot = some(v),
            "mc" => l.manufacturer = some(v),
            _ => continue,
        }
        known = true;
    }
    (known && !l.is_empty()).then_some(l)
}

/// All fields of an LCSC label as written, by key in label order (empty and `null` values
/// as None), for showing the label as it is: `pc` LCSC part number, `pm` manufacturer part
/// number, `qty` quantity, `on` order number, `pbn` picking batch, `mc` manufacturer code,
/// `cc`, `pdi`, `hp`, `wc` (LCSC internal). None when the text is no LCSC label.
pub fn lcsc_fields(text: &str) -> Option<indexmap::IndexMap<String, Option<String>>> {
    lcsc(text)?;
    let t = text.trim();
    let inner = t.strip_prefix('{')?;
    let inner = inner.strip_suffix('}').unwrap_or(inner);
    let mut out = indexmap::IndexMap::new();
    for pair in inner.split(',') {
        let Some((k, v)) = pair.split_once(':') else { continue };
        let k = clean(k.trim().trim_matches('"')).to_ascii_lowercase();
        let v = clean(v.trim().trim_matches('"'));
        if k.is_empty() || k.len() > 16 || out.len() >= 32 {
            continue;
        }
        let v = (!v.is_empty() && !v.eq_ignore_ascii_case("null")).then(|| v.chars().take(200).collect());
        out.entry(k).or_insert(v);
    }
    Some(out)
}

/// TME: `QTY:100 PN:… MFR:… MPN:… PO:…` (the link after it is ignored). The manufacturer
/// may have spaces (`MFR:Texas Instruments`): words up to the next field belong to it.
fn tme(text: &str) -> Option<Label> {
    let mut l = Label { supplier: Some("TME".into()), ..Default::default() };
    let mut known = 0;
    let mut mfr: Option<String> = None;
    let mut in_mfr = false;
    for tok in text.split_whitespace() {
        let field = tok.split_once(':').filter(|(k, _)| matches!(*k, "QTY" | "PN" | "MPN" | "MFR" | "PO"));
        let Some((k, v)) = field else {
            if tok.starts_with("http://") || tok.starts_with("https://") {
                break;
            }
            if in_mfr {
                if let Some(m) = &mut mfr {
                    m.push(' ');
                    m.push_str(tok);
                }
            }
            continue;
        };
        in_mfr = k == "MFR";
        match k {
            "QTY" => l.quantity = quantity(v),
            "PN" => l.supplier_pn = some(v),
            "MPN" => l.mpn = some(v),
            "MFR" => mfr = Some(v.to_string()),
            _ => l.order = some(v),
        }
        known += 1;
    }
    l.manufacturer = mfr.as_deref().and_then(some);
    (known >= 2 && !l.is_empty()).then_some(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(text: &str) -> Label {
        match interpret(text) {
            Meaning::Label(l) => l,
            m => panic!("no label: {m:?}"),
        }
    }

    #[test]
    fn el_codes() {
        assert_eq!(interpret("EL-V399"), Meaning::Variant { id: 399 });
        assert_eq!(interpret("EL-K22"), Meaning::Box { id: 22 });
        assert_eq!(interpret("EL-P7"), Meaning::Project { id: 7 });
        assert_eq!(interpret(" el-p12 "), Meaning::Project { id: 12 });
        assert_eq!(serde_json::to_value(interpret("EL-P7")).unwrap(), serde_json::json!({"kind": "project", "id": 7}));
        assert_eq!(interpret(" el-k5\n"), Meaning::Box { id: 5 });
        assert_eq!(interpret("EL-X1"), Meaning::Plain { text: "EL-X1".into() });
    }

    #[test]
    fn digikey_data_matrix() {
        let s = "[)>\u{1e}06\u{1d}P296-1395-5-ND\u{1d}1PSN74HC00N\u{1d}30P296-1395-5-ND\u{1d}K\u{1d}1K75314159\u{1d}10K88776655\u{1d}9D2338\u{1d}1TQ1234567\u{1d}11K1\u{1d}4LMY\u{1d}Q25\u{1d}11ZPICK\u{1d}12Z1234567\u{1d}13Z999999\u{1d}20Z0000000000000\u{1e}\u{04}";
        let l = label(s);
        assert_eq!(l.supplier.as_deref(), Some("DigiKey"));
        assert_eq!(l.mpn.as_deref(), Some("SN74HC00N"));
        assert_eq!(l.supplier_pn.as_deref(), Some("296-1395-5-ND"));
        assert_eq!(l.quantity, Some(25.0));
        assert_eq!(l.order.as_deref(), Some("75314159"));
        assert_eq!(l.lot.as_deref(), Some("Q1234567"));
        assert_eq!(l.date_code.as_deref(), Some("2338"));
        assert_eq!(l.country.as_deref(), Some("MY"));
    }

    #[test]
    fn digikey_customer_number_and_30p() {
        // the customer's own number in P, DigiKey's in 30P: the order number is DigiKey's
        let s = "[)>\u{1e}06\u{1d}PMEIN-R1\u{1d}1PRC0805FR-0710KL\u{1d}30P311-10.0KCRCT-ND\u{1d}Q100\u{1e}\u{04}";
        let l = label(s);
        assert_eq!(l.supplier_pn.as_deref(), Some("311-10.0KCRCT-ND"));
        assert_eq!(l.customer_pn.as_deref(), Some("MEIN-R1"));
        assert_eq!(l.mpn.as_deref(), Some("RC0805FR-0710KL"));
        assert_eq!(l.quantity, Some(100.0));
    }

    #[test]
    fn mouser_data_matrix() {
        // Mouser-like label: read, but not named (1V is only the manufacturer)
        let s = "[)>\u{1e}06\u{1d}K4711\u{1d}14K001\u{1d}1PLM358DR\u{1d}Q10\u{1d}11K123456789\u{1d}4LCN\u{1d}1VTexas Instruments\u{1e}\u{04}";
        let l = label(s);
        assert_eq!(l.supplier, None);
        assert_eq!(l.mpn.as_deref(), Some("LM358DR"));
        assert_eq!(l.supplier_pn, None);
        assert_eq!(l.quantity, Some(10.0));
        assert_eq!(l.manufacturer.as_deref(), Some("Texas Instruments"));
        assert_eq!(l.order.as_deref(), Some("4711"));
    }

    #[test]
    fn fields_without_envelope() {
        // a scanner or printer that lost the header: GS-separated fields still read
        let l = label("P595-LM358DR\u{1d}1PLM358DR\u{1d}Q5");
        assert_eq!((l.customer_pn.as_deref(), l.mpn.as_deref(), l.quantity), (Some("595-LM358DR"), Some("LM358DR"), Some(5.0)));
        // P without 30P is the customer's number, not an order number to look up
        assert_eq!((l.supplier_pn, l.supplier), (None, None));
        // a single GS is no label
        assert!(matches!(interpret("1PLM358DR\u{1d}Q5"), Meaning::Plain { .. }));
        assert!(matches!(interpret("ABC\u{1d}Q5\u{1d}XYZ"), Meaning::Plain { .. }));
    }

    #[test]
    fn digikey_number_in_p() {
        // no customer number: DigiKey's own number stands in P
        let l = label("[)>\u{1e}06\u{1d}P296-1395-5-ND\u{1d}1PSN74HC00N\u{1d}Q25\u{1e}\u{04}");
        assert_eq!((l.supplier_pn.as_deref(), l.customer_pn.as_deref(), l.supplier.as_deref()), (Some("296-1395-5-ND"), None, Some("DigiKey")));
    }

    #[test]
    fn other_iso_formats_are_plain() {
        // format 05 (GS1) is not read as data identifiers
        assert!(matches!(interpret("[)>\u{1e}05\u{1d}0101234567890128\u{1e}\u{04}"), Meaning::Plain { .. }));
        // an envelope without known fields
        assert!(matches!(interpret("[)>\u{1e}06\u{1d}\u{1e}\u{04}"), Meaning::Plain { .. }));
    }

    #[test]
    fn lcsc_qr() {
        let s = "{pbn:PICK2203290012,on:SO2203290012,pc:C17414,pm:0805W8F1001T5E,qty:100,mc:,cc:1,pdi:43571288,hp:null,wc:ZH}";
        let l = label(s);
        assert_eq!(l.supplier.as_deref(), Some("LCSC"));
        assert_eq!(l.supplier_pn.as_deref(), Some("C17414"));
        assert_eq!(l.mpn.as_deref(), Some("0805W8F1001T5E"));
        assert_eq!(l.quantity, Some(100.0));
        assert_eq!(l.order.as_deref(), Some("SO2203290012"));
        assert_eq!(l.manufacturer, None);
        // a JSON-like variant with quotes
        let l = label("{\"pc\":\"C2040\",\"pm\":\"RP2040\",\"qty\":\"10\"}");
        assert_eq!((l.supplier_pn.as_deref(), l.mpn.as_deref(), l.quantity), (Some("C2040"), Some("RP2040"), Some(10.0)));
    }

    #[test]
    fn lcsc_fields_as_written() {
        let f = lcsc_fields("{pbn:PICK2506210121,on:WM2506210141,pc:C114584,pm:WS2812S,qty:10,mc:,cc:1,pdi:163352065,hp:null,wc:ZH}").unwrap();
        let keys: Vec<&str> = f.keys().map(String::as_str).collect();
        assert_eq!(keys, ["pbn", "on", "pc", "pm", "qty", "mc", "cc", "pdi", "hp", "wc"]);
        let get = |k: &str| f[k].as_deref();
        assert_eq!((get("pc"), get("pm"), get("qty"), get("on")), (Some("C114584"), Some("WS2812S"), Some("10"), Some("WM2506210141")));
        assert_eq!((get("pbn"), get("cc"), get("pdi"), get("wc")), (Some("PICK2506210121"), Some("1"), Some("163352065"), Some("ZH")));
        assert_eq!((get("mc"), get("hp")), (None, None), "empty and null are no value");
        // quoted keys and values, no LCSC label at all
        let f = lcsc_fields("{\"pc\":\"C2040\",\"pm\":\"RP2040\"}").unwrap();
        assert_eq!(f["pm"].as_deref(), Some("RP2040"));
        assert_eq!(lcsc_fields("{hello}"), None);
        assert_eq!(lcsc_fields("EL-K12"), None);
        assert_eq!(lcsc_fields("QTY:50 PN:X MPN:Y"), None);
    }

    #[test]
    fn tme_qr() {
        let l = label("QTY:50 PN:SMD0805-10K MFR:ROYALOHM MPN:0805S8F1002T5E PO:12345/1 https://www.tme.eu/details/smd0805-10k");
        assert_eq!(l.supplier.as_deref(), Some("TME"));
        assert_eq!(l.supplier_pn.as_deref(), Some("SMD0805-10K"));
        assert_eq!(l.mpn.as_deref(), Some("0805S8F1002T5E"));
        assert_eq!(l.quantity, Some(50.0));
        assert_eq!(l.manufacturer.as_deref(), Some("ROYALOHM"));
        // a manufacturer with spaces keeps them
        let l = label("QTY:10 PN:LM358DT MFR:Texas Instruments MPN:LM358DT PO:1/2 https://www.tme.eu/x");
        assert_eq!(l.manufacturer.as_deref(), Some("Texas Instruments"));
        assert_eq!((l.mpn.as_deref(), l.order.as_deref()), (Some("LM358DT"), Some("1/2")));
    }

    #[test]
    fn plain_codes() {
        assert_eq!(interpret("4016138112233"), Meaning::Plain { text: "4016138112233".into() });
        assert_eq!(interpret(" 1/4W 10K \n"), Meaning::Plain { text: "1/4W 10K".into() });
        // a single colon pair is no TME label, braces without fields no LCSC label
        assert!(matches!(interpret("PN:ABC"), Meaning::Plain { .. }));
        assert!(matches!(interpret("{hello}"), Meaning::Plain { .. }));
    }

    #[test]
    fn quantities() {
        assert_eq!(quantity(" 25 "), Some(25.0));
        assert_eq!(quantity("10000000"), Some(1e7));
        assert_eq!(quantity("10000001"), None);
        assert_eq!(quantity("1e9"), None);
        assert_eq!(quantity("1,000"), None);
        assert_eq!(quantity("2.5"), None);
        assert_eq!(quantity("inf"), None);
        assert_eq!(quantity("-1"), None);
        assert_eq!(quantity(""), None);
        assert_eq!(quantity("abc"), None);
    }

    #[test]
    fn data_identifiers() {
        assert_eq!(data_identifier("1PSN74"), Some(("1P", "SN74")));
        assert_eq!(data_identifier("Q10"), Some(("Q", "10")));
        assert_eq!(data_identifier("20Z000"), Some(("20Z", "000")));
        assert_eq!(data_identifier("1234P"), None);
        assert_eq!(data_identifier("p1"), None);
        assert_eq!(data_identifier(""), None);
    }
}
