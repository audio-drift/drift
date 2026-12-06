//! The radio's domain types: tracks, moods and genres, playlists.

/// One song in the radio: from a playlist, a radio mix or a search.
///
/// ```
/// use drift_core::Track;
/// let t = Track::new("pRpeEdMmmQ0", "Waka Waka", "Shakira");
/// assert!(!t.from_playlist);
/// assert_eq!(t.duration, 0.0);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    /// The YouTube video id, 11 characters for real tracks.
    pub id: String,
    /// The title as YouTube Music shows it.
    pub title: String,
    /// The artist, or the channel for playlist entries (" - Topic" removed).
    pub artist: String,
    /// Length in seconds; 0 when unknown.
    pub duration: f64,
    /// True for songs of the user's playlist, which may repeat once a cycle ends.
    pub from_playlist: bool,
}

impl Track {
    /// A track with an id, title and artist and nothing else known.
    pub fn new(id: impl Into<String>, title: impl Into<String>, artist: impl Into<String>) -> Self {
        Self { id: id.into(), title: title.into(), artist: artist.into(), ..Self::default() }
    }
}

/// A mood or genre: one from YouTube Music's "Moods & genres", or any other
/// found by searching for its playlists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Genre {
    /// Its name, in the UI language.
    pub title: String,
    /// Opens its page of curated playlists in "Moods & genres".
    pub params: String,
    /// "Moods & moments" or "Genres", in YouTube Music's words.
    pub section: String,
    /// Or: searched for, its playlists found that way.
    pub query: String,
    /// The country whose catalog listed it ("gl"); empty for the one YouTube Music picks.
    pub region: String,
    /// Or: one playlist picked from a search, its id.
    pub playlist: String,
}

/// A playlist found by searching or on a genre's page, as the window lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Playlist {
    /// The playlist id, without the "VL" of its browse page.
    pub id: String,
    /// Its title.
    pub title: String,
    /// "Phonk Wave • 1.2M views"
    pub details: String,
}
