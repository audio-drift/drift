//! Bytes to a JSON document, accepting what Qt's `QJsonDocument::fromJson`
//! accepts.
//!
//! Qt 6 differs from a strict RFC 8259 parser in ways the radio depends on,
//! all checked by a probe against Qt 6.4 (`rust/parity/probe`):
//!
//! - a leading UTF-8 byte order mark is skipped;
//! - arrays and objects nest up to [`MAX_DEPTH`] levels, against serde_json's
//!   default of 128;
//! - a lone UTF-16 surrogate escape (`"\ud83d"`) is kept in the string.
//!   A Rust `String` can't hold one, so it becomes U+FFFD; that is the one
//!   representational difference, and the parity harness canonicalises Qt's
//!   side the same way.
//!
//! The fast path is a plain parse; the repairs run only after it fails.

use std::borrow::Cow;

use crate::node::TapeNode;

/// The deepest nesting Qt 6 accepts, for arrays and objects alike.
pub const MAX_DEPTH: usize = 1024;

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// The input without a leading UTF-8 byte order mark.
///
/// ```
/// assert_eq!(drift_core::document::strip_bom(b"\xEF\xBB\xBF{}"), b"{}");
/// ```
pub fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(BOM).unwrap_or(bytes)
}

/// The deepest nesting of arrays and objects in raw JSON, brackets inside
/// strings not counted.
///
/// ```
/// assert_eq!(drift_core::document::nesting_depth(br#"[{"a":"[[["}]"#), 2);
/// ```
pub fn nesting_depth(bytes: &[u8]) -> usize {
    let (mut depth, mut max, mut in_string, mut escaped) = (0usize, 0usize, false, false);
    for &b in bytes {
        if in_string {
            match (escaped, b) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                max = max.max(depth);
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

fn hex4(bytes: &[u8], at: usize) -> Option<u32> {
    let digits = bytes.get(at..at + 4)?;
    let text = std::str::from_utf8(digits).ok()?;
    u32::from_str_radix(text, 16).ok().filter(|_| digits.iter().all(u8::is_ascii_hexdigit))
}

/// Replaces every unpaired surrogate escape inside strings with `\uFFFD`
/// (the same six bytes long). `None` when there is none, so the caller
/// knows whether a retry can help.
///
/// ```
/// use drift_core::document::repair_lone_surrogates;
/// let fixed = repair_lone_surrogates(br#"["x\ud83dy","\ud83d\ude00"]"#).unwrap();
/// assert_eq!(fixed, br#"["x\uFFFDy","\ud83d\ude00"]"#);
/// assert!(repair_lone_surrogates(br#"["\\ud83d"]"#).is_none());
/// ```
pub fn repair_lone_surrogates(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut fixed: Option<Vec<u8>> = None;
    let (mut i, mut in_string) = (0, false);
    while i < bytes.len() {
        match bytes[i] {
            b'"' => in_string = !in_string,
            b'\\' if in_string => {
                let unit = if bytes.get(i + 1) == Some(&b'u') { hex4(bytes, i + 2) } else { None };
                let Some(unit) = unit else {
                    i += 2; // \" \\ \n ...: the escaped byte is never a quote
                    continue;
                };
                let high = (0xD800..0xDC00).contains(&unit);
                let paired = high
                    && bytes.get(i + 6..i + 8) == Some(b"\\u")
                    && hex4(bytes, i + 8).is_some_and(|low| (0xDC00..0xE000).contains(&low));
                if paired {
                    i += 12;
                    continue;
                }
                if (0xD800..0xE000).contains(&unit) {
                    fixed.get_or_insert_with(|| bytes.to_vec())[i..i + 6].copy_from_slice(b"\\uFFFD");
                }
                i += 6;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    fixed
}

/// The repaired input for a second attempt after a failed parse, or `None`
/// when the input is too deep for Qt.
fn retry_input(bytes: &[u8]) -> Option<Cow<'_, [u8]>> {
    let input = repair_lone_surrogates(bytes).map_or(Cow::Borrowed(bytes), Cow::Owned);
    (nesting_depth(&input) <= MAX_DEPTH).then_some(input)
}

/// Parses with serde_json; `None` for anything Qt would reject.
///
/// ```
/// use drift_core::document::parse_serde;
/// let deep = format!("{}{}", "[".repeat(300), "]".repeat(300));
/// assert!(parse_serde(deep.as_bytes()).is_some());   // Qt allows 1024
/// assert!(parse_serde(b"\xEF\xBB\xBF{\"a\":1}").is_some());
/// assert!(parse_serde(b"{\"a\":1,}").is_none());
/// ```
pub fn parse_serde(bytes: &[u8]) -> Option<serde_json::Value> {
    let bytes = strip_bom(bytes);
    if let Ok(value) = serde_json::from_slice(bytes) {
        return Some(value);
    }
    let input = retry_input(bytes)?;
    let mut de = serde_json::Deserializer::from_slice(&input);
    de.disable_recursion_limit();
    let value = serde::Deserialize::deserialize(&mut de).ok()?;
    de.end().ok()?;
    Some(value)
}

/// Parses with simd-json into a tape (one flat array of nodes, strings
/// pointing into the buffer) and hands its root to `read`; `None` for
/// anything Qt would reject. simd-json parses in place, so the input is
/// copied into a scratch buffer first.
///
/// ```
/// use drift_core::document::with_simd;
/// let n = with_simd(br#"{"a":[1,2,3]}"#, |v| {
///     use drift_core::node::JsonNode;
///     v.get("a").map_or(0, |a| a.elements().count())
/// });
/// assert_eq!(n, Some(3));
/// ```
pub fn with_simd<R>(bytes: &[u8], read: impl FnOnce(TapeNode<'_>) -> R) -> Option<R> {
    let bytes = strip_bom(bytes);
    let mut buffer = bytes.to_vec();
    if let Ok(tape) = simd_json::to_tape(&mut buffer) {
        return Some(read(TapeNode::root(&tape)));
    }
    let input = retry_input(bytes)?;
    let mut buffer = input.into_owned();
    let mut buffers = simd_json::Buffers::with_max_depth(buffer.len(), MAX_DEPTH);
    let tape = simd_json::to_tape_with_buffers(&mut buffer, &mut buffers).ok()?;
    Some(read(TapeNode::root(&tape)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(depth: usize) -> Vec<u8> {
        format!("{}{}", "[".repeat(depth), "]".repeat(depth)).into_bytes()
    }

    #[test]
    fn depth_limit_is_qts() {
        // Deep recursion needs more than a test thread's 2 MB in debug builds.
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                assert!(parse_serde(&nested(MAX_DEPTH)).is_some());
                assert!(parse_serde(&nested(MAX_DEPTH + 1)).is_none());
                assert_eq!(with_simd(&nested(MAX_DEPTH), |_| ()), Some(()));
                assert_eq!(with_simd(&nested(MAX_DEPTH + 1), |_| ()), None);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn lone_surrogates_become_replacement_characters() {
        for raw in [&br#"{"t":"x\ud83dy"}"#[..], br#"{"t":"\udc00x\ud83d\ude00"}"#, br#"{"t":"\ud83d\ud83d\ude00"}"#] {
            let serde = parse_serde(raw).unwrap();
            let simd = with_simd(raw, |v| crate::node::text_of(crate::node::JsonNode::get(v, "t")).to_owned());
            assert_eq!(serde["t"].as_str(), simd.as_deref());
            assert!(serde["t"].as_str().unwrap().contains('\u{FFFD}'));
        }
    }

    #[test]
    fn rejects_what_qt_rejects() {
        for raw in [&b""[..], b"{", b"{} x", b"{\"a\":01}", b"{\"a\":\"\xff\"}", b"{\"a\":1e400}"] {
            assert!(parse_serde(raw).is_none(), "{raw:?}");
            assert!(with_simd(raw, |_| ()).is_none(), "{raw:?}");
        }
    }

    #[test]
    fn repair_skips_escapes_and_text_outside_strings() {
        assert!(repair_lone_surrogates(br#"{"a":"\n\"A"}"#).is_none());
        assert!(repair_lone_surrogates(br#"{"a":"\u12"}"#).is_none());
        assert!(repair_lone_surrogates(br#"{"a":"\uzzzz"}"#).is_none());
        assert!(repair_lone_surrogates(b"\\ud800").is_none());
        assert_eq!(nesting_depth(b"]]]["), 1);
    }
}
