//! Text encoding helpers shared by host modules.
#![allow(dead_code)]

pub(crate) fn normalize_encoding(label: &str) -> Option<&'static str> {
    let label = label.trim().to_ascii_lowercase();
    match label.as_str() {
        "utf-8" | "utf8" | "unicode-1-1-utf-8" | "unicode11utf8" | "unicode20utf8"
        | "x-unicode20utf8" => Some("utf-8"),
        "utf-16le" | "utf16le" | "ucs-2" | "ucs2" | "unicodefffe" => Some("utf-16le"),
        "utf-16be" | "utf16be" => Some("utf-16be"),
        "latin1" | "iso-8859-1" | "iso8859-1" | "iso88591" | "windows-1252"
        | "cp1252" | "x-cp1252" => Some("windows-1252"),
        "ascii" | "us-ascii" | "usascii" => Some("windows-1252"),
        _ => None,
    }
}

pub(crate) fn normalize_node_encoding(label: &str) -> Option<&'static str> {
    let label = label.trim().to_ascii_lowercase();
    match label.as_str() {
        "utf8" | "utf-8" => Some("utf-8"),
        "utf16le" | "utf-16le" | "ucs2" | "ucs-2" => Some("utf-16le"),
        "latin1" | "binary" => Some("latin1"),
        "ascii" => Some("ascii"),
        "hex" => Some("hex"),
        "base64" => Some("base64"),
        "base64url" => Some("base64url"),
        "buffer" => Some("utf-8"),
        _ => None,
    }
}

fn windows_1252_char(byte: u8) -> char {
    match byte {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        other => other as char,
    }
}

pub(crate) fn decode_bytes(bytes: &[u8], encoding: &str, fatal: bool) -> Result<String, String> {
    match encoding {
        "utf-8" => {
            if fatal {
                std::str::from_utf8(bytes)
                    .map(str::to_owned)
                    .map_err(|error| error.to_string())
            } else {
                Ok(String::from_utf8_lossy(bytes).into_owned())
            }
        }
        "utf-16le" | "utf-16be" => {
            let little = encoding == "utf-16le";
            if fatal && bytes.len() % 2 != 0 {
                return Err("invalid utf-16 sequence: odd byte length".into());
            }
            let (chunks, _) = bytes.as_chunks::<2>();
            let units = chunks.iter().map(|chunk| {
                if little {
                    u16::from_le_bytes(*chunk)
                } else {
                    u16::from_be_bytes(*chunk)
                }
            });
            let mut out = String::with_capacity(bytes.len());
            for decoded in char::decode_utf16(units) {
                match decoded {
                    Ok(ch) => out.push(ch),
                    Err(_) if fatal => return Err("invalid utf-16 sequence".into()),
                    Err(_) => out.push('\u{FFFD}'),
                }
            }
            if fatal && bytes.len() % 2 != 0 {
                return Err("invalid utf-16 sequence: odd byte length".into());
            }
            Ok(out)
        }
        "windows-1252" => Ok(bytes.iter().map(|byte| windows_1252_char(*byte)).collect()),
        "latin1" => Ok(bytes.iter().map(|byte| *byte as char).collect()),
        "ascii" => Ok(bytes.iter().map(|byte| (*byte & 0x7F) as char).collect()),
        other => Err(format!("unsupported encoding: {other}")),
    }
}

pub(crate) fn encode_string(text: &str, encoding: &str) -> Result<Vec<u8>, String> {
    match encoding {
        "utf-8" => Ok(text.as_bytes().to_vec()),
        "utf-16le" => {
            let mut out = Vec::with_capacity(text.len() * 2);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            Ok(out)
        }
        "utf-16be" => {
            let mut out = Vec::with_capacity(text.len() * 2);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            Ok(out)
        }
        "latin1" | "ascii" => Ok(text
            .encode_utf16()
            .map(|unit| (unit & 0xFF) as u8)
            .collect()),
        "hex" => {
            let mut out = Vec::with_capacity(text.len() / 2);
            let bytes = text.as_bytes();
            let mut index = 0;
            while index + 1 < bytes.len() {
                let pair = std::str::from_utf8(&bytes[index..index + 2])
                    .ok()
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok());
                if let Some(byte) = pair {
                    out.push(byte);
                }
                index += 2;
            }
            Ok(out)
        }
        "base64" | "base64url" => base64_decode(text),
        other => Err(format!("unsupported encoding: {other}")),
    }
}

pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut index = 0;
    while index < bytes.len() {
        let b0 = bytes[index] as u32;
        let b1 = bytes.get(index + 1).copied().unwrap_or(0) as u32;
        let b2 = bytes.get(index + 2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if index + 1 < bytes.len() {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if index + 2 < bytes.len() {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        index += 3;
    }
    out
}

fn base64_value(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some((byte - b'A') as u32),
        b'a'..=b'z' => Some((byte - b'a' + 26) as u32),
        b'0'..=b'9' => Some((byte - b'0' + 52) as u32),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

pub(crate) fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        if byte == b'=' || byte.is_ascii_whitespace() {
            continue;
        }
        let Some(value) = base64_value(byte) else {
            return Err("invalid base64 string".into());
        };
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

pub(crate) fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xF) as usize] as char);
    }
    out
}

pub(crate) fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    out.push(byte);
                    index += 3;
                } else {
                    out.push(b'%');
                    index += 1;
                }
            }
            b'+' if plus_as_space => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn form_url_encode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        if *byte == b' ' {
            out.push('+');
        } else if byte.is_ascii_alphanumeric() || matches!(byte, b'*' | b'-' | b'.' | b'_') {
            out.push(*byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0xF) as usize] as char);
        }
    }
    out
}
