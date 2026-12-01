//! Turn the decoder's named fields into bounded, human-readable frame details.

use serde_json::Value;

const PREVIEW_OCTETS: usize = 64;
const MESSAGE_CHARS: usize = 768;

pub(super) fn clipped(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let mut result: String = chars
        .by_ref()
        .take(max)
        .map(|ch| {
            if ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                '�'
            } else {
                ch
            }
        })
        .collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

pub(super) fn field(value: &Value, name: &str) -> Option<String> {
    Some(clipped(value[name].as_str()?, 96))
}

pub(super) fn append(parts: &mut Vec<String>, label: &str, value: Option<String>) {
    if let Some(value) = value {
        parts.push(format!("{label} {value}"));
    }
}

pub(super) fn number(value: &Value, name: &str) -> Option<String> {
    Some(value[name].as_u64()?.to_string())
}

/// Printable payloads must decode from actual bytes. Mark truncated hex and
/// keep protected/opaque payloads in hexadecimal regardless of their bit pattern.
pub(super) fn octets(hex: &str, printable: bool) -> Option<String> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    let end = hex.len().min(PREVIEW_OCTETS * 2);
    let prefix = hex.get(..end)?;
    let bytes: Option<Vec<_>> = prefix
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digits = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(digits, 16).ok()
        })
        .collect();
    let bytes = bytes?;
    let suffix = if end < hex.len() {
        format!("… ({} bytes)", hex.len() / 2)
    } else {
        String::new()
    };
    if printable
        && let Ok(text) = std::str::from_utf8(&bytes)
        && text.chars().all(|c| !c.is_control())
    {
        return Some(format!(
            "“{}”{suffix} [{prefix}]",
            clipped(text, PREVIEW_OCTETS)
        ));
    }
    Some(format!("{prefix}{suffix}"))
}

pub(super) fn message(parts: &[String]) -> String {
    clipped(&parts.join(" · "), MESSAGE_CHARS)
}

pub(super) fn remote_ids(parts: &mut Vec<String>, field_value: &Value) {
    if let Some(ids) = field_value["remote_id_basic_ids"].as_array() {
        for id in ids.iter().take(4) {
            append(
                parts,
                "Remote ID",
                field(id, "id_text").or_else(|| field(id, "id_hex")),
            );
        }
    }
}
