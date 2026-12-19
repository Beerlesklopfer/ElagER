// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Modified UTF-7 of IMAP mailbox names (RFC 3501 §5.1.3): printable ASCII
//! stays as it is (`&` becomes `&-`), every other run of characters is
//! written as `&` + modified BASE64 of its UTF-16BE (`,` instead of `/`, no
//! padding) + `-`. So `Projekte/Lüfter` goes to the server as
//! `Projekte/L&APw-fter`.

use anyhow::{bail, Result};

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";

fn printable(c: char) -> bool {
    ('\u{20}'..='\u{7e}').contains(&c)
}

/// Encodes `s` (any Unicode) as a mailbox name for the server.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run: Vec<u16> = Vec::new();
    let flush = |run: &mut Vec<u16>, out: &mut String| {
        if run.is_empty() {
            return;
        }
        let bytes: Vec<u8> = run.iter().flat_map(|u| u.to_be_bytes()).collect();
        out.push('&');
        for chunk in bytes.chunks(3) {
            let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            let chars = chunk.len() + 1;
            for i in 0..chars {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            }
        }
        out.push('-');
        run.clear();
    };
    for c in s.chars() {
        if printable(c) {
            flush(&mut run, &mut out);
            out.push(c);
            if c == '&' {
                out.push('-');
            }
        } else {
            let mut buf = [0u16; 2];
            run.extend_from_slice(c.encode_utf16(&mut buf));
        }
    }
    flush(&mut run, &mut out);
    out
}

/// Decodes a mailbox name as the server lists it; an invalid name is an error.
pub fn decode(s: &str) -> Result<String> {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '&' {
            if !printable(c) {
                bail!("Ungültiges Zeichen im Ordnernamen „{s}“");
            }
            out.push(c);
            continue;
        }
        let mut bits: u32 = 0;
        let mut nbits = 0;
        let mut units: Vec<u16> = Vec::new();
        let mut bytes: Vec<u8> = Vec::new();
        let mut closed = false;
        let mut empty = true;
        for d in it.by_ref() {
            if d == '-' {
                closed = true;
                break;
            }
            empty = false;
            let v = B64.iter().position(|b| *b as char == d).ok_or_else(|| anyhow::anyhow!("Ungültiger Ordnername „{s}“"))? as u32;
            bits = (bits << 6) | v;
            nbits += 6;
            if nbits >= 8 {
                nbits -= 8;
                bytes.push(((bits >> nbits) & 0xff) as u8);
            }
        }
        if !closed {
            bail!("Ungültiger Ordnername „{s}“: „&“ ohne „-“");
        }
        if empty {
            out.push('&');
            continue;
        }
        if bytes.len() % 2 != 0 {
            bail!("Ungültiger Ordnername „{s}“");
        }
        for pair in bytes.chunks(2) {
            units.push(u16::from_be_bytes([pair[0], pair[1]]));
        }
        out.push_str(&String::from_utf16(&units).map_err(|_| anyhow::anyhow!("Ungültiger Ordnername „{s}“"))?);
    }
    Ok(out)
}

/// A mailbox name for display: decoded, an invalid name as listed (the
/// mail app shows every folder the server has, also oddly named ones).
pub fn display(s: &str) -> String {
    decode(s).unwrap_or_else(|_| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_examples() {
        // RFC 3501 §5.1.3
        assert_eq!(encode("~peter/mail/台北/日本語"), "~peter/mail/&U,BTFw-/&ZeVnLIqe-");
        assert_eq!(decode("~peter/mail/&U,BTFw-/&ZeVnLIqe-").unwrap(), "~peter/mail/台北/日本語");
        assert_eq!(encode("&Jjo!"), "&-Jjo!");
        assert_eq!(decode("&-Jjo!").unwrap(), "&Jjo!");
    }

    #[test]
    fn umlauts_and_ascii() {
        assert_eq!(encode("Projekte/Lüfter"), "Projekte/L&APw-fter");
        assert_eq!(encode("Größe & Maß"), "Gr&APYA3w-e &- Ma&AN8-");
        assert_eq!(encode("Netzteil 5V"), "Netzteil 5V");
        for s in ["Lüfter/Steuerung", "Ärger", "ÖÜß", "a&b", "😀 Emoji", "Tab\there", "", "€"] {
            assert_eq!(decode(&encode(s)).unwrap(), s, "{s}");
            assert!(encode(s).chars().all(|c| ('\u{20}'..='\u{7e}').contains(&c)), "{s}");
        }
    }

    #[test]
    fn invalid_names() {
        assert!(decode("a&APw").is_err(), "unterminated");
        assert!(decode("a&A*w-").is_err(), "not base64");
        assert!(decode("ä").is_err(), "8 bit on the wire");
        // shown as listed
        assert_eq!(display("a&APw"), "a&APw");
        assert_eq!(display("Gel&APY-schte"), "Gelöschte");
    }
}
