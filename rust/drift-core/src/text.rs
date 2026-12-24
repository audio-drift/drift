//! Text rules of the radio: renderer text runs, clock strings, song keys and
//! links, each matching the QString operation the C++ used.

use std::borrow::Cow;

use crate::model::Track;
use crate::node::{JsonNode, element, member, text_of};

/// The separator in YouTube Music's detail lines: "Artist • Album • 4:45".
pub const DOT: &str = " • ";

/// `{"runs": [{"text": …}, …]}` joined into one string.
///
/// ```
/// let v = serde_json::json!({"runs": [{"text": "Waka "}, {"text": "Waka"}, {"x": 1}]});
/// assert_eq!(drift_core::text::runs(Some(&v)), "Waka Waka");
/// ```
pub fn runs<'a, N: JsonNode<'a>>(text: Option<N>) -> String {
    member(text, "runs").into_iter().flat_map(JsonNode::elements).map(|run| text_of(run.get("text"))).collect()
}

/// The text of a search row's column: 0 its title, 1 its details.
pub fn flex_column<'a, N: JsonNode<'a>>(renderer: N, column: usize) -> String {
    let cell = element(renderer.get("flexColumns"), column);
    runs(member(member(cell, "musicResponsiveListItemFlexColumnRenderer"), "text"))
}

fn is_ascii_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0B' | '\x0C' | '\r')
}

/// `QString::toInt()`: ASCII whitespace around a decimal `i32` with an
/// optional sign; anything else, or out of range, is 0.
///
/// ```
/// use drift_core::text::qt_to_int;
/// assert_eq!(qt_to_int(" +5\n"), 5);
/// assert_eq!(qt_to_int("\u{a0}5"), 0);
/// assert_eq!(qt_to_int("2147483648"), 0);
/// ```
pub fn qt_to_int(text: &str) -> i32 {
    text.trim_matches(is_ascii_space).parse().unwrap_or(0)
}

/// Seconds in "1:02:03", "3:31" or "45"; a part that isn't a number counts
/// as 0. The C++ overflowed a signed int here (undefined behaviour) on
/// absurd input; this wraps, which is what GCC's code did, but defined.
///
/// ```
/// use drift_core::text::seconds;
/// assert_eq!(seconds("1:02:03"), 3723);
/// assert_eq!(seconds("3:x"), 180);
/// assert_eq!(seconds("99999999:99999999"), 99999999i32.wrapping_mul(60).wrapping_add(99999999));
/// ```
pub fn seconds(clock: &str) -> i32 {
    clock.split(':').fold(0i32, |total, part| total.wrapping_mul(60).wrapping_add(qt_to_int(part)))
}

/// `QString::section(" • ", 0, 0)`: everything before the first separator.
pub fn first_section(text: &str) -> &str {
    text.split(DOT).next().unwrap_or(text)
}

/// `QString::simplified()`: Unicode whitespace trimmed at both ends and
/// collapsed to one space inside.
///
/// ```
/// assert_eq!(drift_core::text::simplified(" a\u{a0}\u{3000}b\t c\u{200b} "), "a b c\u{200b}");
/// ```
pub fn simplified(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split(char::is_whitespace).filter(|word| !word.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// `QString::toLower()`: the full per-character mapping (`İ` becomes two
/// code points) without `str::to_lowercase`'s final-sigma rule, which Qt
/// doesn't have.
///
/// ```
/// assert_eq!(drift_core::text::qt_lower("ΑΣ ΣΑ"), "ασ σα");
/// ```
pub fn qt_lower(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.chars().flat_map(char::to_lowercase).collect()
}

/// Removes `\s*[\(\[][^\)\]]*[\)\]]` (PCRE, `\s` ASCII only): bracketed tags
/// such as "(Official Video)" or "[Lyrics]" with the spaces before them.
fn remove_tags(text: &str) -> Cow<'_, str> {
    if !text.contains(['(', '[']) {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let (mut out, mut kept, mut i) = (String::with_capacity(text.len()), 0, 0);
    while i < bytes.len() {
        let mut open = i;
        while open < bytes.len() && is_ascii_space(char::from(bytes[open])) {
            open += 1;
        }
        if open < bytes.len() && matches!(bytes[open], b'(' | b'[') {
            let Some(close) = bytes[open + 1..].iter().position(|b| matches!(b, b')' | b']')) else {
                break; // no closer after this opener, so none after a later one either
            };
            // Matches start and end on ASCII bytes, so these are char boundaries.
            out.push_str(&text[kept..i]);
            i = open + 1 + close + 1;
            kept = i;
            continue;
        }
        // No match starts anywhere in i..=open.
        i = open.max(i) + 1;
    }
    out.push_str(&text[kept..]);
    Cow::Owned(out)
}

/// The same song often comes back as an official video, a lyric video and
/// an audio upload; this key ignores the "Artist - " prefix and bracketed
/// tags so the radio plays it once. Falls back to the id.
///
/// ```
/// use drift_core::{Track, song_key};
/// let a = Track::new("a", "Kino - Gruppa Krovi (Official Video)", "");
/// let b = Track::new("b", "GRUPPA KROVI [Lyrics]", "");
/// assert_eq!(song_key(&a), song_key(&b));
/// assert_eq!(song_key(&Track::new("id", "(Live)", "")), "id");
/// ```
pub fn song_key(track: &Track) -> String {
    let lower = qt_lower(&track.title);
    let title = lower.find(" - ").map_or(lower.as_str(), |dash| &lower[dash + 3..]);
    let key = simplified(&remove_tags(title));
    if key.is_empty() { track.id.clone() } else { key }
}

/// A playlist link starts its radio; anything else is a search.
///
/// ```
/// use drift_core::is_link;
/// assert!(is_link("  https://music.youtube.com/playlist?list=PL1"));
/// assert!(is_link("list=PL1"));
/// assert!(!is_link("city pop"));
/// ```
pub fn is_link(text: &str) -> bool {
    // `QString::trimmed()` trims Unicode whitespace, as `str::trim` does.
    let trimmed = text.trim();
    trimmed.starts_with("http://") || trimmed.starts_with("https://") || trimmed.contains("list=")
}

/// The video id in a `drift://play/<id>` link (scheme and path in any case,
/// an optional trailing slash), or "" for anything else. The link comes
/// from outside (a web page, Discord), so only an ASCII video id gets
/// through. The C++ regex let `ſ` and the Kelvin sign in as well, through
/// PCRE2's Unicode case folding.
///
/// ```
/// use drift_core::link_id;
/// assert_eq!(link_id(" DRIFT://PLAY/pRpeEdMmmQ0/\n"), "pRpeEdMmmQ0");
/// assert_eq!(link_id("drift://play/ſſſſſſſſſſſ"), "");
/// assert_eq!(link_id("drift://play/short"), "");
/// ```
pub fn link_id(link: &str) -> String {
    const PREFIX: &str = "drift://play/";
    let id = match link.trim().split_at_checked(PREFIX.len()) {
        Some((head, rest)) if head.eq_ignore_ascii_case(PREFIX) => rest.strip_suffix('/').unwrap_or(rest),
        _ => "",
    };
    if is_video_id(id) { id.to_owned() } else { String::new() }
}

/// Whether this is a YouTube video's id, rather than the made-up one of a file played with `--play`.
pub fn is_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The web link to a track: the page (`docs/index.html`) that opens it in the visitor's Drift.
///
/// ```
/// use drift_core::{share_link, video_link_id};
/// assert_eq!(share_link("pRpeEdMmmQ0"), "https://audio-drift.github.io/drift/?v=pRpeEdMmmQ0");
/// assert_eq!(video_link_id(&share_link("pRpeEdMmmQ0")), "pRpeEdMmmQ0");
/// ```
pub fn share_link(id: &str) -> String {
    format!("https://audio-drift.github.io/drift/?v={id}")
}

/// The video id in a YouTube, YouTube Music or Drift link to one song or video, or ""
/// for anything else. A link that names a playlist too is the playlist's.
///
/// ```
/// use drift_core::video_link_id;
/// assert_eq!(video_link_id("drift://play/pRpeEdMmmQ0"), "pRpeEdMmmQ0");
/// assert_eq!(video_link_id("https://music.youtube.com/watch?v=pRpeEdMmmQ0&si=x"), "pRpeEdMmmQ0");
/// assert_eq!(video_link_id("https://youtu.be/pRpeEdMmmQ0?t=5"), "pRpeEdMmmQ0");
/// assert_eq!(video_link_id("https://www.youtube.com/watch?v=pRpeEdMmmQ0&list=PL1"), "");
/// ```
pub fn video_link_id(link: &str) -> String {
    let opened = link_id(link);
    if !opened.is_empty() {
        return opened;
    }
    let link = link.trim();
    let Some(rest) = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://")) else {
        return String::new();
    };
    let rest = rest.split('#').next().unwrap_or(rest);
    let (address, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = address.split_once('/').unwrap_or((address, ""));
    let path = path.strip_suffix('/').unwrap_or(path);
    let value = |key: &str| query.split('&').find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='));
    if value("list").is_some_and(|list| !list.is_empty()) {
        return String::new();
    }
    let id = match host.to_ascii_lowercase().as_str() {
        "youtu.be" => Some(path),
        "audio-drift.github.io" if path == "drift" || path == "drift/index.html" => value("v"),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            if path == "watch" {
                value("v")
            } else {
                path.strip_prefix("shorts/").or_else(|| path.strip_prefix("live/"))
            }
        }
        _ => None,
    };
    id.filter(|id| is_video_id(id)).unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_follow_pcre() {
        assert_eq!(remove_tags("a (x) b [y]"), "a b");
        assert_eq!(remove_tags("a\u{a0}(x)"), "a\u{a0}");
        assert_eq!(remove_tags("a\t(x)"), "a");
        assert_eq!(remove_tags("a (x] b (c"), "a b (c");
        assert_eq!(remove_tags("[a(b]c)"), "c)");
        assert_eq!(remove_tags("  x  "), "  x  ");
        assert_eq!(remove_tags("日本 (全角)"), "日本");
        assert_eq!(remove_tags("（全角）"), "（全角）");
    }

    #[test]
    fn link_edges() {
        assert_eq!(link_id("drift://play/abcdefghijk//"), "");
        assert_eq!(link_id("drift://play/abc\ndefghijk"), "");
        assert_eq!(link_id("drift://plaé"), "");
        assert_eq!(link_id("\u{3000}drift://play/a_c-efghijk\u{a0}"), "a_c-efghijk");
    }

    #[test]
    fn video_link_edges() {
        for link in [
            " http://YouTube.com/watch?app=desktop&v=a_c-efghijk#t=1 ",
            "https://m.youtube.com/shorts/a_c-efghijk/",
            "https://www.youtube.com/live/a_c-efghijk?feature=share",
            "https://music.youtube.com/watch?v=a_c-efghijk&list=",
            " https://audio-drift.github.io/drift/?v=a_c-efghijk ",
            "http://Audio-Drift.github.io/drift?v=a_c-efghijk",
            "https://audio-drift.github.io/drift/index.html?v=a_c-efghijk#t",
            // Someone's room, which this Drift can't join, and the song that played there.
            "https://audio-drift.github.io/drift/?v=a_c-efghijk&room=0123456789abcdef0123456789abcdef",
            " DRIFT://play/a_c-efghijk/ ",
        ] {
            assert_eq!(video_link_id(link), "a_c-efghijk", "{link}");
        }
        for link in [
            "https://music.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/@channel",
            "https://youtube.com.example.com/watch?v=a_c-efghijk",
            "https://example.com/watch?v=a_c-efghijk",
            "https://audio-drift.github.io/drift/",
            "https://audio-drift.github.io/drift/?v=short",
            "https://audio-drift.github.io/other/?v=a_c-efghijk",
            "https://audio-drift.github.io.example.com/drift/?v=a_c-efghijk",
            "drift://play/short",
            "drift://join/a_c-efghijk",
            "a song https://youtu.be/a_c-efghijk",
            "a_c-efghijk",
            "https://",
        ] {
            assert_eq!(video_link_id(link), "", "{link}");
        }
    }

    #[test]
    fn first_section_and_lower() {
        assert_eq!(first_section(" • a • b"), "");
        assert_eq!(first_section("Shakira"), "Shakira");
        assert_eq!(qt_lower("İ"), "i\u{307}");
        assert_eq!(qt_lower("ABC"), "abc");
    }
}
