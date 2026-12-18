// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Modified UTF-7 of IMAP folder names (RFC 3501 section 5.1.3).
//!
//! * Printable ASCII (0x20–0x7e) stands for itself, except `&`, written `&-`.
//! * Everything else is UTF-16 in a modified base64 (`,` instead of `/`, no
//!   padding) between `&` and `-`.
//!
//! [`decode`] turns a name as the server lists it into the text shown to the
//! user (an invalid name is shown as is); [`encode`] does the opposite for a
//! name the user typed.

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";

/// The folder name for IMAP commands (folder names typed by the user, e.g.
/// creating a folder later).
#[cfg_attr(not(test), allow(dead_code))]
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending: Vec<u16> = Vec::new();
    let flush = |pending: &mut Vec<u16>, out: &mut String| {
        if pending.is_empty() {
            return;
        }
        out.push('&');
        let bytes: Vec<u8> = pending.iter().flat_map(|u| u.to_be_bytes()).collect();
        for chunk in bytes.chunks(3) {
            let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            let chars = chunk.len() + 1;
            for i in 0..chars {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            }
        }
        out.push('-');
        pending.clear();
    };
    for c in s.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut pending, &mut out);
            if c == '&' {
                out.push_str("&-");
            } else {
                out.push(c);
            }
        } else {
            let mut buf = [0u16; 2];
            pending.extend_from_slice(c.encode_utf16(&mut buf));
        }
    }
    flush(&mut pending, &mut out);
    out
}

/// The name as text; None if `s` is no valid modified UTF-7.
pub fn try_decode(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.find('-')?;
        let enc = &after[..end];
        rest = &after[end + 1..];
        if enc.is_empty() {
            out.push('&');
            continue;
        }
        let mut bits: u32 = 0;
        let mut nbits = 0;
        let mut bytes = Vec::new();
        for ch in enc.bytes() {
            let v = B64.iter().position(|b| *b == ch)? as u32;
            bits = (bits << 6) | v;
            nbits += 6;
            if nbits >= 8 {
                nbits -= 8;
                bytes.push((bits >> nbits) as u8);
                bits &= (1 << nbits) - 1;
            }
        }
        // leftover bits must be zero padding, the bytes whole UTF-16 units
        if bits != 0 || bytes.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = bytes.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        let text = String::from_utf16(&units).ok()?;
        // printable ASCII must not be encoded (RFC 3501)
        if text.chars().any(|c| (' '..='~').contains(&c)) {
            return None;
        }
        out.push_str(&text);
    }
    out.push_str(rest);
    Some(out)
}

/// The name as text; an invalid name unchanged.
pub fn decode(s: &str) -> String {
    try_decode(s).unwrap_or_else(|| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_examples() {
        // RFC 3501 5.1.3
        assert_eq!(decode("~peter/mail/&U,BTFw-/&ZeVnLIqe-"), "~peter/mail/台北/日本語");
        assert_eq!(encode("~peter/mail/台北/日本語"), "~peter/mail/&U,BTFw-/&ZeVnLIqe-");
        assert_eq!(encode("Entw&rfe"), "Entw&-rfe");
        assert_eq!(decode("Entw&-rfe"), "Entw&rfe");
    }

    #[test]
    fn umlauts_round_trip() {
        for s in ["Gelöschte Elemente", "Entwürfe", "Projekte/Größe", "INBOX", "Ä", "äöüß€", "a&b&c", "😀 Spaß", ""] {
            let e = encode(s);
            assert!(e.is_ascii(), "{e}");
            assert_eq!(decode(&e), s, "{e}");
        }
        assert_eq!(encode("Gelöschte Elemente"), "Gel&APY-schte Elemente");
        assert_eq!(encode("Entwürfe"), "Entw&APw-rfe");
    }

    #[test]
    fn invalid_names_stay() {
        for s in ["&", "a&b", "&AB", "&ZeVnLIqe", "&QQ-", "&APY", "&AGE-"] {
            assert!(try_decode(s).is_none(), "{s}");
            assert_eq!(decode(s), s);
        }
    }
}
