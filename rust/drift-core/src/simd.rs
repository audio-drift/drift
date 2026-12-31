//! The parsers of [`crate::parse`] on simd-json: SIMD structural scanning
//! into a borrowed DOM whose strings point into the input buffer.
//!
//! Same input, same output, as the serde_json entry points (the test suite
//! checks both); this is the faster path.
//!
//! ```
//! let json = br#"{"entries": [{"id": "a1", "title": "Song", "duration": 200}]}"#;
//! assert_eq!(drift_core::simd::parse_entries(json), drift_core::parse_entries(json));
//! ```

use crate::document::with_simd;
use crate::model::{Artist, Genre, Lyrics, Playlist, Tile, Track};
use crate::parse;

/// [`crate::parse_entries`] on simd-json.
pub fn parse_entries(json: &[u8]) -> Vec<Track> {
    with_simd(json, |root| parse::entries_from(root)).unwrap_or_default()
}

/// [`crate::parse_radio`] on simd-json.
pub fn parse_radio(json: &[u8]) -> Vec<Track> {
    with_simd(json, |root| parse::radio_from(root)).unwrap_or_default()
}

/// [`crate::parse_search`] on simd-json.
pub fn parse_search(json: &[u8]) -> Vec<Track> {
    with_simd(json, |root| parse::search_from(root)).unwrap_or_default()
}

/// [`crate::parse_genres`] on simd-json.
pub fn parse_genres(json: &[u8]) -> Vec<Genre> {
    with_simd(json, |root| parse::genres_from(root)).unwrap_or_default()
}

/// [`crate::parse_playlists`] on simd-json.
pub fn parse_playlists(json: &[u8]) -> Vec<Playlist> {
    with_simd(json, |root| parse::playlists_from(root)).unwrap_or_default()
}

/// [`crate::parse_genre_playlists`] on simd-json.
pub fn parse_genre_playlists(json: &[u8]) -> Vec<String> {
    parse_playlists(json).into_iter().map(|p| p.id).collect()
}

/// [`crate::parse_artist`] on simd-json.
pub fn parse_artist(json: &[u8]) -> Option<Artist> {
    with_simd(json, |root| parse::artist_from(root)).flatten()
}

/// [`crate::parse_artists`] on simd-json.
pub fn parse_artists(json: &[u8]) -> Vec<Tile> {
    with_simd(json, |root| parse::artists_from(root)).unwrap_or_default()
}

/// [`crate::parse_track_artists`] on simd-json.
pub fn parse_track_artists(json: &[u8]) -> Vec<(String, String)> {
    with_simd(json, |root| parse::track_artists_from(root)).unwrap_or_default()
}

/// [`crate::parse_lyrics_page`] on simd-json.
pub fn parse_lyrics_page(json: &[u8]) -> String {
    with_simd(json, |root| parse::lyrics_page_from(root)).unwrap_or_default()
}

/// [`crate::parse_lyrics`] on simd-json.
pub fn parse_lyrics(json: &[u8]) -> Option<Lyrics> {
    with_simd(json, |root| parse::lyrics_from(root)).flatten()
}
