//! Minimal zero-dependency JSON/diagnostic helpers: string fields out of
//! cargo/rustc JSON lines, fingerprinting, summary-diagnostic detection.

pub(crate) fn fnv1a64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The `"code"` of a diagnostic (`"code":{"code":"unused_variables",…}`), or "".
pub(crate) fn diagnostic_code(line: &str) -> String {
    let marker = "\"code\":{\"code\":\"";
    let Some(idx) = line.find(marker) else {
        return String::new();
    };
    parse_json_string_at(line, idx + marker.len() - 1)
        .map(|(v, _)| v)
        .unwrap_or_default()
}

/// Stable fingerprint of a warning: level + code + file + normalized first
/// message line. Line numbers are deliberately ignored so unrelated edits
/// do not churn the baseline.
pub(crate) fn diagnostic_fingerprint(level: &str, code: &str, file: &str, message: &str) -> String {
    let first = message.lines().next().unwrap_or("");
    let norm: String = first.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{:016x}", fnv1a64(&format!("{level}|{code}|{file}|{norm}")))
}

/// Bare rustc JSON ends with a summary diagnostic ("1 warning emitted", no
/// code and no spans) — not a real warning; never count or escalate it.
pub(crate) fn is_rustc_summary_diagnostic(line: &str) -> bool {
    let msg = json_string_field(line, "message").unwrap_or_default();
    let msg = msg.trim();
    diagnostic_code(line).is_empty()
        && json_string_field(line, "file_name").is_none()
        && (msg.ends_with("warning emitted") || msg.ends_with("warnings emitted"))
}

pub(crate) fn parse_json_string_at(s: &str, open_quote: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    let mut out = String::new();
    let mut i = open_quote + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some((out, i)),
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                match bytes[i] {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'u' => {
                        let hex = s.get(i + 1..i + 5)?;
                        let mut code = u32::from_str_radix(hex, 16).ok()?;
                        i += 4;
                        // surrogate pair \uD83D\uDE00
                        if (0xD800..0xDC00).contains(&code)
                            && s[i + 1..].starts_with("\\u")
                            && let Some(hex2) = s.get(i + 3..i + 7)
                            && let Ok(low) = u32::from_str_radix(hex2, 16)
                            && (0xDC00..0xE000).contains(&low)
                        {
                            code = 0x10000 + (((code - 0xD800) << 10) | (low - 0xDC00));
                            i += 6;
                        }
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    other => out.push(other as char),
                }
                i += 1;
            }
            _ => {
                let ch = s[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    None
}

pub(crate) fn json_string_field(line: &str, field: &str) -> Option<String> {
    let marker = format!("\"{field}\":\"");
    let idx = line.find(&marker)?;
    parse_json_string_at(line, idx + marker.len() - 1).map(|(v, _)| v)
}

/// In cargo JSON the main diagnostic comes AFTER its children: `rendered`
/// first, then children with `level=note/help`, and only then the main
/// `level`/`message`. So for cargo messages take the LAST occurrence.
/// (Bare rustc JSON is the opposite: message/level come first — there, the first.)
pub(crate) fn json_string_field_last(line: &str, field: &str) -> Option<String> {
    let marker = format!("\"{field}\":\"");
    let idx = line.rfind(&marker)?;
    parse_json_string_at(line, idx + marker.len() - 1).map(|(v, _)| v)
}

pub(crate) fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn json_u32_field(line: &str, field: &str) -> Option<u32> {
    let pat = format!("\"{field}\":");
    let idx = line.find(&pat)?;
    let after = &line[idx + pat.len()..];
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}
