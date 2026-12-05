//! The response parsers: yt-dlp playlists and YouTube Music radio, search,
//! moods and genres, and playlists.
//!
//! Each parser has one generic body over [`JsonNode`] (`*_from`), and a
//! byte-level entry point here that uses serde_json. [`crate::simd`] has the
//! same entry points on simd-json. Malformed input never fails: it yields
//! nothing, as `QJsonDocument::fromJson` did.

use crate::document::parse_serde;
use crate::model::{Genre, Playlist, Track};
use crate::node::{JsonNode, element, member, number_of, text_of};
use crate::text::{DOT, first_section, flex_column, runs, seconds};
use crate::walk::collect_renderers;

/// Tracks of a yt-dlp `--flat-playlist -J` playlist. Private and deleted
/// videos (titled like "[Private video]") are skipped. A " - Topic" channel
/// suffix is dropped.
///
/// ```
/// let t = drift_core::parse_entries(br#"{"entries": [
///     {"id": "a1", "title": "Song", "channel": "Band - Topic", "duration": 200},
///     {"id": "b2", "title": "[Private video]"}]}"#);
/// assert_eq!((t.len(), t[0].artist.as_str(), t[0].from_playlist), (1, "Band", true));
/// ```
pub fn parse_entries(json: &[u8]) -> Vec<Track> {
    parse_serde(json).map(|root| entries_from(&root)).unwrap_or_default()
}

/// Tracks of a YouTube Music radio mix (`youtubei/v1/next`).
pub fn parse_radio(json: &[u8]) -> Vec<Track> {
    parse_serde(json).map(|root| radio_from(&root)).unwrap_or_default()
}

/// Songs of a YouTube Music search (`youtubei/v1/search`).
///
/// ```
/// let t = drift_core::parse_search(r#"{"x": [{"musicResponsiveListItemRenderer": {
///     "playlistItemData": {"videoId": "abc"},
///     "flexColumns": [
///       {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Gruppa Krovi"}]}}},
///       {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Kino • Album • 4:45"}]}}}]}}]}"#.as_bytes());
/// assert_eq!((t[0].artist.as_str(), t[0].duration), ("Kino", 285.0));
/// ```
pub fn parse_search(json: &[u8]) -> Vec<Track> {
    parse_serde(json).map(|root| search_from(&root)).unwrap_or_default()
}

/// The moods and genres of `browse` `FEmusic_moods_and_genres`, each with
/// its section.
pub fn parse_genres(json: &[u8]) -> Vec<Genre> {
    parse_serde(json).map(|root| genres_from(&root)).unwrap_or_default()
}

/// The playlists on a mood or genre's page (cards) or in a playlist search
/// (rows), each once.
pub fn parse_playlists(json: &[u8]) -> Vec<Playlist> {
    parse_serde(json).map(|root| playlists_from(&root)).unwrap_or_default()
}

/// Just the ids of [`parse_playlists`].
pub fn parse_genre_playlists(json: &[u8]) -> Vec<String> {
    parse_playlists(json).into_iter().map(|p| p.id).collect()
}

/// The root as Qt's `document.object()`: nothing unless it is an object.
fn root_object<'a, N: JsonNode<'a>>(root: N) -> Option<N> {
    (!root.is_array()).then_some(root)
}

/// [`parse_entries`] on a parsed document.
pub fn entries_from<'a, N: JsonNode<'a>>(root: N) -> Vec<Track> {
    let mut tracks = Vec::new();
    for entry in member(root_object(root), "entries").into_iter().flat_map(JsonNode::elements) {
        let title = text_of(entry.get("title"));
        let id = text_of(entry.get("id"));
        // Private and deleted videos stay in playlists as "[Private video]".
        if id.is_empty() || title.is_empty() || (title.starts_with('[') && title.ends_with(']')) {
            continue;
        }
        let mut artist = text_of(entry.get("channel"));
        if artist.is_empty() {
            artist = text_of(entry.get("uploader"));
        }
        tracks.push(Track {
            id: id.to_owned(),
            title: title.to_owned(),
            artist: strip_topic(artist),
            duration: number_of(entry.get("duration")),
            from_playlist: true,
        });
    }
    tracks
}

/// Removes `" - Topic$"`; PCRE's `$` also matches before a final newline.
fn strip_topic(artist: &str) -> String {
    const TOPIC: &str = " - Topic";
    if let Some(head) = artist.strip_suffix(TOPIC) {
        head.to_owned()
    } else if let Some(head) = artist.strip_suffix("\n").and_then(|a| a.strip_suffix(TOPIC)) {
        format!("{head}\n")
    } else {
        artist.to_owned()
    }
}

/// [`parse_radio`] on a parsed document.
pub fn radio_from<'a, N: JsonNode<'a>>(root: N) -> Vec<Track> {
    let renderers = collect_renderers(root_object(root), "playlistPanelVideoRenderer");
    let mut tracks = Vec::with_capacity(renderers.len());
    for renderer in renderers {
        let id = text_of(renderer.get("videoId"));
        let title = runs(renderer.get("title"));
        if id.is_empty() || title.is_empty() {
            continue;
        }
        // "Shakira & Burna Boy • 1.3B views • 8.8M likes"
        let byline = runs(renderer.get("longBylineText"));
        tracks.push(Track {
            id: id.to_owned(),
            title,
            artist: first_section(&byline).to_owned(),
            duration: f64::from(seconds(&runs(renderer.get("lengthText")))),
            from_playlist: false,
        });
    }
    tracks
}

/// [`parse_search`] on a parsed document.
pub fn search_from<'a, N: JsonNode<'a>>(root: N) -> Vec<Track> {
    let renderers = collect_renderers(root_object(root), "musicResponsiveListItemRenderer");
    let mut tracks = Vec::with_capacity(renderers.len());
    for renderer in renderers {
        let id = text_of(member(renderer.get("playlistItemData"), "videoId"));
        let title = flex_column(renderer, 0);
        if id.is_empty() || title.is_empty() {
            continue;
        }
        // "Кино • Группа крови • 4:45": artist, album, length.
        let column = flex_column(renderer, 1);
        let details: Vec<&str> = column.split(DOT).collect();
        let last = details[details.len() - 1];
        let duration = if details.len() > 1 && last.contains(':') { f64::from(seconds(last)) } else { 0.0 };
        tracks.push(Track { id: id.to_owned(), title, artist: details[0].to_owned(), duration, from_playlist: false });
    }
    tracks
}

/// [`parse_genres`] on a parsed document.
pub fn genres_from<'a, N: JsonNode<'a>>(root: N) -> Vec<Genre> {
    // One grid per section, its header the section's name, a button per mood or genre.
    let mut genres = Vec::new();
    for grid in collect_renderers(root_object(root), "gridRenderer") {
        let section = runs(member(member(grid.get("header"), "gridHeaderRenderer"), "title"));
        for button in collect_renderers(grid.get("items"), "musicNavigationButtonRenderer") {
            let title = runs(button.get("buttonText"));
            let params = text_of(member(member(button.get("clickCommand"), "browseEndpoint"), "params"));
            if !title.is_empty() && !params.is_empty() {
                genres.push(Genre { title, params: params.to_owned(), section: section.clone(), ..Genre::default() });
            }
        }
    }
    genres
}

fn browse_id<'a, N: JsonNode<'a>>(endpoint: Option<N>) -> &'a str {
    text_of(member(member(endpoint, "browseEndpoint"), "browseId"))
}

/// [`parse_playlists`] on a parsed document.
pub fn playlists_from<'a, N: JsonNode<'a>>(root: N) -> Vec<Playlist> {
    // A genre's page has cards, a search has rows; both link to the playlist's page.
    let root = root_object(root);
    let mut playlists: Vec<Playlist> = Vec::new();
    let mut add = |page: &str, title: String, details: String| {
        // A playlist's page is "VL" and its id; albums, artists and songs share the shelves.
        if let Some(id) = page.strip_prefix("VL")
            && !id.is_empty()
            && !playlists.iter().any(|p| p.id == id)
        {
            playlists.push(Playlist { id: id.to_owned(), title, details });
        }
    };
    for card in collect_renderers(root, "musicTwoRowItemRenderer") {
        let mut page = browse_id(card.get("navigationEndpoint"));
        if page.is_empty() {
            let first_run = element(member(card.get("title"), "runs"), 0);
            page = browse_id(member(first_run, "navigationEndpoint"));
        }
        add(page, runs(card.get("title")), runs(card.get("subtitle")));
    }
    for row in collect_renderers(root, "musicResponsiveListItemRenderer") {
        // "Playlist • Phonk Wave • 1.2M views": the kind says nothing in a list of playlists.
        let column = flex_column(row, 1);
        let mut details: Vec<&str> = column.split(DOT).filter(|part| !part.is_empty()).collect();
        if details.first() == Some(&"Playlist") {
            details.remove(0);
        }
        add(browse_id(row.get("navigationEndpoint")), flex_column(row, 0), details.join(DOT));
    }
    playlists
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topic_suffix() {
        assert_eq!(strip_topic("Band - Topic"), "Band");
        assert_eq!(strip_topic("Band - Topic\n"), "Band\n");
        assert_eq!(strip_topic("X - Topic - Topic"), "X - Topic");
        assert_eq!(strip_topic("Band"), "Band");
    }

    #[test]
    fn non_object_roots_read_as_empty() {
        assert!(
            parse_radio(br#"[{"playlistPanelVideoRenderer": {"videoId": "a", "title": {"runs": [{"text": "t"}]}}}]"#)
                .is_empty()
        );
        assert!(parse_entries(b"5").is_empty());
        assert!(parse_genre_playlists(b"null").is_empty());
    }
}
