//! The response parsers: yt-dlp playlists and YouTube Music radio, search,
//! moods and genres, playlists, artists, and lyrics.
//!
//! Each parser has one generic body over [`JsonNode`] (`*_from`), and a
//! byte-level entry point here that uses serde_json. [`crate::simd`] has the
//! same entry points on simd-json. Malformed input never fails: it yields
//! nothing, as `QJsonDocument::fromJson` did.

use crate::document::parse_serde;
use crate::model::{Artist, Genre, Lyrics, Playlist, Tile, Track};
use crate::node::{JsonNode, element, member, number_of, text_of};
use crate::text::{DOT, first_section, flex_column, runs, seconds};
use crate::walk::collect_renderers;

/// The most songs an artist's page gives.
const TOP_SONGS: usize = 5;
/// The most releases or artists one shelf of the page gives.
const SHELF_TILES: usize = 8;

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

/// An artist's page (`browse` with the artist's id); nothing if the page isn't an artist's, as a
/// plain channel's.
pub fn parse_artist(json: &[u8]) -> Option<Artist> {
    parse_serde(json).and_then(|root| artist_from(&root))
}

/// The artists of a YouTube Music search.
pub fn parse_artists(json: &[u8]) -> Vec<Tile> {
    parse_serde(json).map(|root| artists_from(&root)).unwrap_or_default()
}

/// A song's artists from the `next` of that song, each with the name and the id of the page, which is
/// empty for one without a page, as an uploader's channel.
pub fn parse_track_artists(json: &[u8]) -> Vec<(String, String)> {
    parse_serde(json).map(|root| track_artists_from(&root)).unwrap_or_default()
}

/// The id of the page with a song's lyrics from the `next` of that song, empty if it names none.
pub fn parse_lyrics_page(json: &[u8]) -> String {
    parse_serde(json).map(|root| lyrics_page_from(&root)).unwrap_or_default()
}

/// The lyrics on that page: with times as the Android app gets it, without as the web player does. Nothing if the
/// song has none.
pub fn parse_lyrics(json: &[u8]) -> Option<Lyrics> {
    parse_serde(json).and_then(|root| lyrics_from(&root))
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
        let duration = match column.split(DOT).skip(1).last() {
            Some(last) if last.contains(':') => f64::from(seconds(last)),
            _ => 0.0,
        };
        let artist = first_section(&column).to_owned();
        tracks.push(Track { id: id.to_owned(), title, artist, duration, from_playlist: false });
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

/// The largest picture there.
fn picture<'a, N: JsonNode<'a>>(value: Option<N>) -> String {
    let sizes = collect_renderers(value, "thumbnails").into_iter().next();
    text_of(member(sizes.into_iter().flat_map(JsonNode::elements).last(), "url")).to_owned()
}

/// The id of the playlist a play button starts.
fn played<'a, N: JsonNode<'a>>(button: Option<N>, endpoint: &str) -> String {
    text_of(member(collect_renderers(button, endpoint).into_iter().next(), "playlistId")).to_owned()
}

/// [`parse_artist`] on a parsed document.
pub fn artist_from<'a, N: JsonNode<'a>>(root: N) -> Option<Artist> {
    let root = root_object(root)?;
    let header = member(root.get("header"), "musicImmersiveHeaderRenderer")?;
    let name = runs(header.get("title"));
    if name.is_empty() {
        return None;
    }
    let shelf = collect_renderers(root.get("contents"), "musicShelfRenderer").into_iter().next();
    let mut songs = shelf.map(search_from).unwrap_or_default();
    songs.truncate(TOP_SONGS);
    let mut playlist = played(header.get("playButton"), "watchEndpoint");
    if playlist.is_empty() {
        // "Show all" of the top songs.
        let page = browse_id(member(shelf, "bottomEndpoint"));
        page.strip_prefix("VL").unwrap_or_default().clone_into(&mut playlist);
    }
    let (mut releases, mut similar) = (Vec::new(), Vec::new());
    // The shelves' titles are in the UI's language, so what a card is shows in the page it opens.
    for shelf in collect_renderers(root.get("contents"), "musicCarouselShelfRenderer") {
        let (mut shelf_releases, mut shelf_similar) = (Vec::new(), Vec::new());
        for card in collect_renderers(shelf.get("contents"), "musicTwoRowItemRenderer") {
            let page = browse_id(card.get("navigationEndpoint"));
            let (tiles, id) = if page.starts_with("MPREb_") {
                (&mut shelf_releases, played(card.get("thumbnailOverlay"), "watchPlaylistEndpoint"))
            } else if page.starts_with("UC") {
                (&mut shelf_similar, page.to_owned())
            } else {
                continue;
            };
            let title = runs(card.get("title"));
            if !id.is_empty() && !title.is_empty() && tiles.len() < SHELF_TILES {
                let details = runs(card.get("subtitle"));
                tiles.push(Tile { id, title, details, picture: picture(card.get("thumbnailRenderer")) });
            }
        }
        releases.append(&mut shelf_releases);
        similar.append(&mut shelf_similar);
    }
    let details = runs(header.get("monthlyListenerCount"));
    Some(Artist { name, details, photo: picture(header.get("thumbnail")), playlist, songs, releases, similar })
}

/// [`parse_artists`] on a parsed document.
pub fn artists_from<'a, N: JsonNode<'a>>(root: N) -> Vec<Tile> {
    let mut artists = Vec::new();
    for row in collect_renderers(root_object(root), "musicResponsiveListItemRenderer") {
        let id = browse_id(row.get("navigationEndpoint"));
        let title = flex_column(row, 0);
        if !id.starts_with("UC") || title.is_empty() {
            continue;
        }
        // "Artist • 20.1M monthly audience": the kind says nothing in a list of artists.
        let details = flex_column(row, 1).split_once(DOT).map(|(_, rest)| rest.to_owned()).unwrap_or_default();
        artists.push(Tile { id: id.to_owned(), title, details, picture: picture(row.get("thumbnail")) });
    }
    artists
}

/// [`parse_track_artists`] on a parsed document.
pub fn track_artists_from<'a, N: JsonNode<'a>>(root: N) -> Vec<(String, String)> {
    let song = collect_renderers(root_object(root), "playlistPanelVideoRenderer").into_iter().next();
    let mut artists = Vec::new();
    // "Shakira", " & ", "Burna Boy", " • ", "1.5B views": each artist a run with a link.
    for run in member(member(song, "longBylineText"), "runs").into_iter().flat_map(JsonNode::elements) {
        let name = text_of(run.get("text"));
        if name.contains(DOT) {
            break;
        }
        if matches!(name.trim(), "" | "," | "&") {
            continue;
        }
        let endpoint = run.get("navigationEndpoint");
        let kind = collect_renderers(endpoint, "browseEndpointContextMusicConfig").into_iter().next();
        let is_artist = text_of(member(kind, "pageType")) == "MUSIC_PAGE_TYPE_ARTIST";
        artists.push((name.to_owned(), if is_artist { browse_id(endpoint).to_owned() } else { String::new() }));
    }
    artists
}

/// [`parse_lyrics_page`] on a parsed document.
pub fn lyrics_page_from<'a, N: JsonNode<'a>>(root: N) -> String {
    let links = collect_renderers(root_object(root), "browseEndpoint");
    let pages = links.into_iter().map(|link| text_of(link.get("browseId")));
    pages.into_iter().find(|page| page.starts_with("MPLY")).unwrap_or_default().to_owned()
}

/// [`parse_lyrics`] on a parsed document.
pub fn lyrics_from<'a, N: JsonNode<'a>>(root: N) -> Option<Lyrics> {
    let root = root_object(root);
    let mut lyrics = Lyrics::default();
    if let Some(timed) = collect_renderers(root, "lyricsData").into_iter().next() {
        for line in timed.get("timedLyricsData").into_iter().flat_map(JsonNode::elements) {
            lyrics.lines.push(text_of(line.get("lyricLine")).trim().to_owned());
            // Milliseconds, in a string.
            let start = text_of(member(line.get("cueRange"), "startTimeMilliseconds"));
            lyrics.starts.extend(start.parse::<u32>().map(|start| f64::from(start) / 1000.0));
        }
        // Some songs' lines come so without any times. A part of them, or times out of order, would light up the
        // wrong lines.
        if lyrics.starts.len() != lyrics.lines.len() || !lyrics.starts.is_sorted() {
            lyrics.starts.clear();
        }
        text_of(timed.get("sourceMessage")).clone_into(&mut lyrics.source);
    } else if let Some(plain) = collect_renderers(root, "musicDescriptionShelfRenderer").into_iter().next() {
        lyrics.lines = runs(plain.get("description")).lines().map(|line| line.trim().to_owned()).collect();
        lyrics.source = runs(plain.get("footer"));
    }
    lyrics.lines.iter().any(|line| !line.is_empty()).then_some(lyrics)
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
