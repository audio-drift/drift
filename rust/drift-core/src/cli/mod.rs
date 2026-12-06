//! The CLI's modes: shared JSON conversions, then one module per mode.

pub mod bench;
pub mod parity;

use drift_core::Track;
use drift_core::fold::fold_char;
use drift_core::text::qt_lower;
use serde_json::{Value, json};

/// A double as the 16 hex digits of its bits: exact across both drivers.
pub fn bits(value: f64) -> String {
    format!("{:016x}", value.to_bits())
}

/// A track from the case file's `{"id", "title", "artist", "duration": bits, "fromPlaylist"}`.
pub fn track_from(value: &Value) -> Track {
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
    let duration = u64::from_str_radix(value["duration"].as_str().unwrap_or("0"), 16).unwrap_or(0);
    Track {
        id: text("id"),
        title: text("title"),
        artist: text("artist"),
        duration: f64::from_bits(duration),
        from_playlist: value["fromPlaylist"].as_bool().unwrap_or(false),
    }
}

/// A track as the drivers print it.
pub fn track_json(track: &Track) -> Value {
    json!({"id": track.id, "title": track.title, "artist": track.artist, "dur": bits(track.duration),
           "fp": track.from_playlist})
}

/// Prints, for every code point that isn't plain (it lowercases or folds
/// to something else, or is whitespace): code point, lowercase, simple
/// fold, whitespace. The same table `legacy_driver unicode` prints from Qt.
pub fn unicode() {
    use std::io::Write;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for c in (0..=0x10FFFFu32).filter_map(char::from_u32) {
        let lower = qt_lower(c.encode_utf8(&mut [0; 4]));
        let fold = fold_char(c);
        let space = c.is_whitespace();
        if lower.chars().ne([c]) || fold != c || space {
            let hex: Vec<String> = lower.chars().map(|l| format!("{:x}", u32::from(l))).collect();
            let _ = writeln!(out, "{:x}\t{}\t{:x}\t{}", u32::from(c), hex.join(" "), u32::from(fold), u8::from(space));
        }
    }
}
