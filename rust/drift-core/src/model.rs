//! The radio's domain types: tracks, moods and genres, playlists, artists.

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
    /// That playlist is an album: its songs play in its order before any mix.
    pub album: bool,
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

/// A picture with a name to press: an artist's release, or an artist.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tile {
    /// The release's playlist id, or the artist's page.
    pub id: String,
    /// The release's title, or the artist's name.
    pub title: String,
    /// "Single • 2026", "20.1M monthly audience"
    pub details: String,
    /// The address of its picture, empty for none.
    pub picture: String,
}

/// A song's lyrics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    /// The lines, blank ones between the verses too.
    pub lines: Vec<String>,
    /// The second each line starts at, in order; empty for lyrics without times.
    pub starts: Vec<f64>,
    /// "Source: Musixmatch", in the language asked for.
    pub source: String,
}

impl Lyrics {
    /// The line sung at this second: none before the first, or without times.
    pub fn line_at(&self, second: f64) -> Option<usize> {
        self.starts.partition_point(|start| *start <= second).checked_sub(1)
    }
}

/// An artist's page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Artist {
    /// The name.
    pub name: String,
    /// "20.1M monthly audience", empty for the little known.
    pub details: String,
    /// The address of the photo, empty for none.
    pub photo: String,
    /// The playlist of mostly the artist's own songs; empty if there is none.
    pub playlist: String,
    /// The most played songs.
    pub songs: Vec<Track>,
    /// Albums, then singles and EPs.
    pub releases: Vec<Tile>,
    /// Artists their listeners like too.
    pub similar: Vec<Tile>,
}
