//! The radio's domain types: tracks, genres, playlists, artists.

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

/// What a radio is played from by its playlists: a genre found by searching for
/// them, one playlist, an album or an artist.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Genre {
    /// Its name.
    pub title: String,
    /// Opens its page of playlists in YouTube Music's "Moods & genres". Only older versions of Drift
    /// offered those; one that was playing then still resumes.
    pub params: String,
    /// Or: searched for, its playlists found that way.
    pub query: String,
    /// The country whose "Moods & genres" listed it ("gl"); empty for the one YouTube Music picks.
    pub region: String,
    /// Or: one playlist, its id, or the id of an artist's page ("UC…"), which names the playlist.
    pub playlist: String,
    /// That playlist is an album: its songs play in its order before any mix.
    pub album: bool,
}

/// Says in [`Genre::to_list`] that the playlist is an album.
const ALBUM: &str = "album";

impl Genre {
    /// It has a name and something to load its playlists from.
    pub fn is_playable(&self) -> bool {
        !self.title.is_empty() && !(self.params.is_empty() && self.query.is_empty() && self.playlist.is_empty())
    }

    /// It as it is saved.
    ///
    /// ```
    /// use drift_core::Genre;
    /// let album = Genre { title: "Album".into(), playlist: "OLAKx".into(), album: true, ..Genre::default() };
    /// assert_eq!(album.to_list(), ["Album", "", "", "", "OLAKx", "album"]);
    /// assert_eq!(Genre::from_list(&album.to_list()), album);
    /// ```
    pub fn to_list(&self) -> Vec<&str> {
        let mut list = vec![&*self.title, &self.params, &self.query, &self.region, &self.playlist];
        list.extend(self.album.then_some(ALBUM));
        list
    }

    /// Reads [`Genre::to_list`]; what is missing is empty.
    pub fn from_list(list: &[impl AsRef<str>]) -> Self {
        let part = |i: usize| list.get(i).map(|part| part.as_ref().to_owned()).unwrap_or_default();
        Self {
            title: part(0),
            params: part(1),
            query: part(2),
            region: part(3),
            playlist: part(4),
            album: part(5) == ALBUM,
        }
    }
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
