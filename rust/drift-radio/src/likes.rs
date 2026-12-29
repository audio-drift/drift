//! The liked songs: kept in `likes.json` beside the settings, newest first,
//! as a list of `{"id", "title", "artist", "duration", "plays"}`, the last left
//! out at 0. A file of their own, as the settings are written whole on every
//! track and the likes only grow. The liked artists are kept the same way in
//! `artists.json`, as a list of `{"id", "name", "photo"}`, and so is what the
//! radio was started from last, in `recent.json`.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use drift_core::{Genre, Tile, Track};
use serde_json::{Value, json};

use crate::{log, settings};

/// A list in a file beside the settings, written whole on every change; without a path, for the demo and tests, never.
#[derive(Debug, Default)]
struct Store(Option<PathBuf>);

impl Store {
    /// The list kept in this file, empty if it doesn't exist yet. One that isn't a list is set aside as
    /// `<name>.broken`, not written over. One out of reach is left alone, and this run's list isn't saved.
    fn open(path: &Path) -> (Self, Vec<Value>) {
        let name = path.file_name().unwrap_or_default().display();
        let unsaved = |error: &std::io::Error| {
            log::note("likes", &format!("can't open {name}, so changes to it won't be saved: {error}"));
            (Self::default(), Vec::new())
        };
        let items = match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(Value::Array(items)) => items,
                _ => {
                    log::note("likes", &format!("{name} is broken, starting afresh; it is kept as {name}.broken"));
                    if let Err(e) = std::fs::rename(path, path.with_extension("json.broken")) {
                        return unsaved(&e);
                    }
                    Vec::new()
                }
            },
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return unsaved(&e),
        };
        (Self(Some(path.to_owned())), items)
    }

    fn save<T>(&self, list: &[T], item: impl Fn(&T) -> Value) {
        let Some(path) = &self.0 else { return };
        if let Err(e) = Self::write(path, &list.iter().map(item).collect::<Vec<_>>()) {
            log::note("likes", &format!("couldn't save {}: {e}", path.file_name().unwrap_or_default().display()));
        }
    }

    /// By a temporary file and a rename, so a crash midway leaves the old one whole.
    fn write(path: &Path, items: &[Value]) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temporary = path.with_extension("json.new");
        let mut file = File::create(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(items)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    }
}

/// The liked songs, saved on every change.
#[derive(Debug, Default)]
pub struct Likes {
    store: Store,
    tracks: Arc<Vec<Track>>,
    /// How often each was played, by id. Songs unliked in this run stay here, though not in the file,
    /// so one liked again has its count back.
    plays: HashMap<String, u32>,
}

impl Likes {
    /// The user's likes.
    pub fn open() -> Self {
        settings::config_dir().map(|dir| Self::at(&dir.join("likes.json"))).unwrap_or_default()
    }

    /// Likes kept in this file.
    pub fn at(path: &Path) -> Self {
        let (store, items) = Store::open(path);
        let songs: Vec<(Track, u32)> = items.iter().filter_map(read).collect();
        let plays = songs.iter().map(|(track, plays)| (track.id.clone(), *plays)).collect();
        let tracks = songs.into_iter().map(|(track, _)| track).collect();
        Self { store, tracks: Arc::new(tracks), plays }
    }

    /// Likes that are never saved, for the demo and tests.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The songs, the newest like first.
    pub fn tracks(&self) -> &Arc<Vec<Track>> {
        &self.tracks
    }

    /// The liked song with this id.
    pub fn get(&self, id: &str) -> Option<&Track> {
        self.tracks.iter().find(|track| track.id == id)
    }

    /// Likes a song. False if it was liked already.
    pub fn add(&mut self, track: Track) -> bool {
        if track.id.is_empty() || self.get(&track.id).is_some() {
            return false;
        }
        Arc::make_mut(&mut self.tracks).insert(0, track);
        self.save();
        true
    }

    /// Takes a like back. False if there was none.
    pub fn remove(&mut self, id: &str) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        Arc::make_mut(&mut self.tracks).retain(|track| track.id != id);
        self.save();
        true
    }

    /// Where this song is among the likes.
    pub fn position(&self, id: &str) -> Option<usize> {
        self.tracks.iter().position(|track| track.id == id)
    }

    /// Puts a like taken back in its place again, or at the end if that is gone. Nothing if it is liked already.
    pub fn restore(&mut self, index: usize, track: Track) {
        if self.get(&track.id).is_some() {
            return;
        }
        let tracks = Arc::make_mut(&mut self.tracks);
        tracks.insert(index.min(tracks.len()), track);
        self.save();
    }

    /// Names a song that was liked while only its id was known. True if it had no name.
    pub fn name(&mut self, named: &Track) -> bool {
        if self.get(&named.id).is_none_or(|track| !track.title.is_empty()) {
            return false;
        }
        for track in Arc::make_mut(&mut self.tracks).iter_mut().filter(|track| track.id == named.id) {
            track.title.clone_from(&named.title);
            track.artist.clone_from(&named.artist);
        }
        self.save();
        true
    }

    /// How often this song was played while liked.
    pub fn plays(&self, id: &str) -> u32 {
        self.plays.get(id).copied().unwrap_or(0)
    }

    /// Counts a play of a liked song. False if it isn't liked.
    pub fn played(&mut self, id: &str) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        let plays = self.plays.entry(id.to_owned()).or_default();
        *plays = plays.saturating_add(1);
        self.save();
        true
    }

    /// The `count` songs played most, of those with as many plays the newer like first.
    pub fn most_played(&self, count: usize) -> Vec<Track> {
        let mut tracks: Vec<&Track> = self.tracks.iter().collect();
        // A stable sort, so equal ones stay newest first.
        tracks.sort_by_key(|track| Reverse(self.plays(&track.id)));
        tracks.into_iter().take(count).cloned().collect()
    }

    fn save(&self) {
        self.store.save(&self.tracks, |t| {
            let mut item = json!({"id": t.id, "title": t.title, "artist": t.artist, "duration": t.duration});
            let plays = self.plays(&t.id);
            if plays > 0 {
                item["plays"] = json!(plays);
            }
            item
        });
    }
}

/// A liked song and its plays: 0 in a file from before they were counted, or if they aren't a whole number.
fn read(item: &Value) -> Option<(Track, u32)> {
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
    let mut track = Track::new(text("id"), text("title"), text("artist"));
    track.duration = item["duration"].as_f64().unwrap_or(0.0);
    let plays = item["plays"].as_u64().and_then(|plays| u32::try_from(plays).ok()).unwrap_or(0);
    (!track.id.is_empty()).then_some((track, plays))
}

/// The liked artists, saved on every change: each the id of the page, the name and the photo's address.
#[derive(Debug, Default)]
pub struct LikedArtists {
    store: Store,
    artists: Arc<Vec<Tile>>,
}

impl LikedArtists {
    /// The user's liked artists.
    pub fn open() -> Self {
        settings::config_dir().map(|dir| Self::at(&dir.join("artists.json"))).unwrap_or_default()
    }

    /// Those kept in this file.
    pub fn at(path: &Path) -> Self {
        let (store, items) = Store::open(path);
        let artist = |item: &Value| {
            let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
            let artist = Tile { id: text("id"), title: text("name"), picture: text("photo"), details: String::new() };
            (!artist.id.is_empty()).then_some(artist)
        };
        Self { store, artists: Arc::new(items.iter().filter_map(artist).collect()) }
    }

    /// The artists, the newest like first.
    pub fn list(&self) -> &Arc<Vec<Tile>> {
        &self.artists
    }

    /// Whether the artist with this page is liked.
    pub fn has(&self, id: &str) -> bool {
        self.artists.iter().any(|artist| artist.id == id)
    }

    /// Likes an artist, or takes the like back.
    pub fn toggle(&mut self, artist: Tile) {
        let liked = self.has(&artist.id);
        let artists = Arc::make_mut(&mut self.artists);
        if liked {
            artists.retain(|other| other.id != artist.id);
        } else {
            artists.insert(0, artist);
        }
        self.save();
    }

    /// Takes over a liked artist's name and photo as their page has them now. True if either was another.
    pub fn refresh(&mut self, artist: &Tile) -> bool {
        let Some(index) = self.artists.iter().position(|old| old.id == artist.id && old != artist) else {
            return false;
        };
        Arc::make_mut(&mut self.artists)[index] = artist.clone();
        self.save();
        true
    }

    fn save(&self) {
        self.store.save(&self.artists, |a| json!({"id": a.id, "name": a.title, "photo": a.picture}));
    }
}

/// How many starts are kept, which is as many as Home shows.
pub const RECENTS: usize = 8;

/// What a radio was started from: a song, a playlist's link, or what plays as a [`Genre`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recent {
    /// The song. For anything else, the id of its first song, for the cover, and the title of the whole.
    pub track: Track,
    /// The playlist's link, empty for anything else.
    pub link: String,
    /// The playlist, album, artist or search, with no title for anything else.
    pub genre: Genre,
}

impl Recent {
    /// What tells it from the others: a song's is its id. A playlist has one key by a link and from a search.
    pub fn key(&self) -> String {
        let Genre { title, params, query, playlist, .. } = &self.genre;
        if !title.is_empty() {
            format!("{params}/{}/{playlist}", query.to_lowercase())
        } else if !self.link.is_empty() {
            // Links to one playlist differ: the site, the song it was opened from, who shared it.
            let list = self.link.split(['?', '&', '#']).find_map(|part| part.strip_prefix("list="));
            list.filter(|id| !id.is_empty()).map_or_else(|| self.link.clone(), |id| format!("//{id}"))
        } else {
            self.track.id.clone()
        }
    }

    /// What it is, for the window to translate; empty for a song, which has its artist to show.
    pub fn kind(&self) -> &'static str {
        let genre = &self.genre;
        if genre.album {
            "Album"
        } else if genre.playlist.starts_with("RDAO") || genre.playlist.starts_with("UC") {
            "Artist"
        } else if !genre.playlist.is_empty() || !self.link.is_empty() {
            "Playlist"
        } else if !genre.title.is_empty() {
            "Radio"
        } else {
            ""
        }
    }
}

/// What the radio was started from last, saved on every change.
#[derive(Debug, Default)]
pub struct Recents {
    store: Store,
    list: Arc<Vec<Recent>>,
}

impl Recents {
    /// The user's.
    pub fn open() -> Self {
        settings::config_dir().map(|dir| Self::at(&dir.join("recent.json"))).unwrap_or_default()
    }

    /// Those kept in this file.
    pub fn at(path: &Path) -> Self {
        let (store, items) = Store::open(path);
        let recent = |item: &Value| {
            let genre: Vec<&str> = item["genre"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let recent = Recent {
                track: read(item)?.0,
                link: item["link"].as_str().unwrap_or_default().to_owned(),
                genre: Genre::from_list(&genre),
            };
            (genre.is_empty() || recent.genre.is_playable()).then_some(recent)
        };
        Self { store, list: Arc::new(items.iter().filter_map(recent).take(RECENTS).collect()) }
    }

    /// The last one first.
    pub fn list(&self) -> &Arc<Vec<Recent>> {
        &self.list
    }

    /// The one with this [`Recent::key`].
    pub fn get(&self, key: &str) -> Option<&Recent> {
        self.list.iter().find(|recent| recent.key() == key)
    }

    /// Puts one first, in place of an earlier start of the same.
    pub fn add(&mut self, recent: Recent) {
        let key = recent.key();
        let list = Arc::make_mut(&mut self.list);
        list.retain(|other| other.key() != key);
        list.insert(0, recent);
        list.truncate(RECENTS);
        self.store.save(&self.list, |r| {
            let t = &r.track;
            let mut item = json!({"id": t.id, "title": t.title, "artist": t.artist, "duration": t.duration});
            if !r.link.is_empty() {
                item["link"] = json!(r.link);
            }
            if !r.genre.title.is_empty() {
                item["genre"] = json!(r.genre.to_list());
            }
            item
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("drift-likes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn saves_and_reads_back_newest_first() {
        let dir = dir("save");
        let path = dir.join("likes.json");
        let mut likes = Likes::at(&path);
        let mut song = Track::new("a", "Группа крови", "Кино");
        song.duration = 285.0;
        assert!(likes.add(song.clone()));
        assert!(!likes.add(song.clone()));
        assert!(likes.add(Track::new("b", "", "")));
        assert!(likes.add(Track::new("c", "C", "X")));
        assert!(likes.remove("c"));
        assert!(!likes.remove("c"));
        // A drift:// link's track gets its name later; one with a name keeps it.
        assert!(likes.name(&Track::new("b", "B", "Y")));
        assert!(!likes.name(&Track::new("b", "Other", "Z")));
        assert_eq!(**Likes::at(&path).tracks(), [Track::new("b", "B", "Y"), song]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_like_goes_back_to_its_place() {
        let dir = dir("restore");
        let path = dir.join("likes.json");
        let mut likes = Likes::at(&path);
        let [a, b, c] = ["a", "b", "c"].map(|id| Track::new(id, id, "X"));
        likes.add(a.clone());
        likes.add(b.clone());
        likes.add(c.clone());
        assert_eq!(likes.position("b"), Some(1));
        likes.remove("b");
        assert_eq!(likes.position("b"), None);
        likes.restore(1, b.clone());
        likes.restore(0, b.clone()); // it is liked again already
        assert_eq!(**Likes::at(&path).tracks(), [c.clone(), b.clone(), a.clone()]);
        // Others went meanwhile, so its place is past the end.
        likes.remove("a");
        likes.remove("b");
        likes.restore(2, a.clone());
        assert_eq!(**Likes::at(&path).tracks(), [c, a]);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn ids(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|track| track.id.as_str()).collect()
    }

    #[test]
    fn plays_are_kept_with_the_likes() {
        let dir = dir("plays");
        let path = dir.join("likes.json");
        let mut likes = Likes::at(&path);
        let [a, b, c] = ["a", "b", "c"].map(|id| Track::new(id, id, "X"));
        likes.add(a.clone());
        likes.add(b);
        likes.add(c);
        assert_eq!(ids(&likes.most_played(8)), ["c", "b", "a"]); // no counts yet, so the newest first
        assert!(likes.played("a") && likes.played("a") && likes.played("a") && likes.played("c"));
        assert!(!likes.played("x"));
        let read = Likes::at(&path);
        assert_eq!(read.tracks(), likes.tracks());
        for likes in [&likes, &read] {
            assert_eq!(["a", "b", "c", "x"].map(|id| likes.plays(id)), [3, 0, 1, 0]);
            assert_eq!(ids(&likes.most_played(8)), ["a", "c", "b"]);
            assert_eq!(ids(&likes.most_played(2)), ["a", "c"]);
        }
        let saved = || std::fs::read_to_string(&path).expect("the file");
        assert_eq!(saved().matches("plays").count(), 2); // b has none to save
        likes.played("b");
        assert_eq!(ids(&likes.most_played(8)), ["a", "c", "b"]); // as many as c, which was liked later
        // Unliked, it takes its count out of the file.
        likes.remove("a");
        assert_eq!(saved().matches("plays").count(), 2);
        // Liked again in the same run, it has its count back.
        likes.add(a.clone());
        assert_eq!((likes.plays("a"), Likes::at(&path).plays("a")), (3, 3));
        likes.remove("a");
        likes.restore(0, a.clone());
        assert_eq!((likes.plays("a"), Likes::at(&path).plays("a")), (3, 3));
        // In a later one it starts over.
        likes.remove("a");
        let mut later = Likes::at(&path);
        later.add(a);
        assert_eq!(later.plays("a"), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn odd_counts_read_as_none() {
        let dir = dir("odd-plays");
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("likes.json");
        let file = r#"[{"id": "a"}, {"id": "b", "plays": null}, {"id": "c", "plays": "3"}, {"id": "d", "plays": -1},
            {"id": "e", "plays": 1.5}, {"id": "f", "plays": 1e30}, {"id": "g", "plays": 7}]"#;
        std::fs::write(&path, file).expect("a file");
        let mut likes = Likes::at(&path);
        assert_eq!(ids(likes.tracks()), ["a", "b", "c", "d", "e", "f", "g"]);
        assert_eq!(["a", "b", "c", "d", "e", "f", "g"].map(|id| likes.plays(id)), [0, 0, 0, 0, 0, 0, 7]);
        assert!(likes.played("f"));
        assert_eq!(Likes::at(&path).plays("f"), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_broken_file_is_set_aside() {
        let dir = dir("broken");
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("likes.json");
        std::fs::write(&path, b"[{\"id\": \"a\", ").expect("a file");
        let mut likes = Likes::at(&path);
        assert!(likes.tracks().is_empty());
        likes.add(Track::new("b", "B", "Y"));
        assert_eq!(std::fs::read(dir.join("likes.json.broken")).expect("the old file"), b"[{\"id\": \"a\", ");
        assert_eq!(Likes::at(&path).tracks().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_out_of_reach_is_left_alone() {
        // A folder in its place can't be read as a file, nor written over.
        let dir = dir("unreadable");
        let path = dir.join("likes.json");
        std::fs::create_dir_all(&path).expect("a folder");
        let mut likes = Likes::at(&path);
        assert!(likes.add(Track::new("b", "B", "Y")));
        assert!(path.is_dir());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn artists_are_saved_and_read_back() {
        let dir = dir("artists");
        let path = dir.join("artists.json");
        let artist = |id: &str, title: &str, picture: &str| Tile {
            id: id.to_owned(),
            title: title.to_owned(),
            details: String::new(),
            picture: picture.to_owned(),
        };
        let mut artists = LikedArtists::at(&path);
        artists.toggle(artist("UCa", "Kino", "https://p/a"));
        artists.toggle(artist("UCb", "Shakira", ""));
        artists.toggle(artist("UCc", "C", ""));
        artists.toggle(artist("UCc", "C", ""));
        // A page may have another name by now, as in another language. One that isn't liked stays out.
        assert!(artists.refresh(&artist("UCa", "Кино", "https://p/b")));
        assert!(!artists.refresh(&artist("UCa", "Кино", "https://p/b")));
        assert!(!artists.refresh(&artist("UCc", "C", "")));
        let expected = [artist("UCb", "Shakira", ""), artist("UCa", "Кино", "https://p/b")];
        assert_eq!(**LikedArtists::at(&path).list(), expected);
        assert!(artists.has("UCa") && !artists.has("UCc"));

        // An odd entry is left out, and a broken file set aside.
        std::fs::write(&path, r#"[{"name": "No page"}, 3, {"id": "UCa", "photo": 1}]"#).expect("a file");
        assert_eq!(**LikedArtists::at(&path).list(), [artist("UCa", "", "")]);
        std::fs::write(&path, "{}").expect("a file");
        assert!(LikedArtists::at(&path).list().is_empty());
        assert_eq!(std::fs::read(dir.join("artists.json.broken")).expect("the old file"), b"{}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recents_are_saved_and_read_back() {
        let dir = dir("recents");
        let path = dir.join("recent.json");
        let song = |id: &str| Recent { track: Track::new(id, id, "X"), ..Recent::default() };
        let titled = |title: &str| Track::new("first", title, "");
        let link = Recent {
            track: titled("Road trip"),
            link: "https://music.youtube.com/playlist?list=PLx".into(),
            ..Recent::default()
        };
        let genre = |title: &str, query: &str, playlist: &str, album: bool| {
            let [query, playlist] = [query, playlist].map(str::to_owned);
            let genre = Genre { title: title.into(), query, playlist, album, ..Genre::default() };
            Recent { track: titled(title), genre, ..Recent::default() }
        };
        let all = [
            (song("a"), ""),
            (link, "Playlist"),
            (genre("Phonk Hits", "", "PLphonk", false), "Playlist"),
            (genre("Album", "", "OLAKr", true), "Album"),
            (genre("Кино", "", "RDAOx", false), "Artist"),
            (genre("Little known", "", "UCa", false), "Artist"),
            (genre("Phonk", "phonk", "", false), "Radio"),
        ];
        let mut recents = Recents::at(&path);
        for (recent, kind) in &all {
            assert_eq!(recent.kind(), *kind, "{recent:?}");
            recents.add(recent.clone());
        }
        let expected: Vec<Recent> = all.iter().rev().map(|(recent, _)| recent.clone()).collect();
        assert_eq!(**Recents::at(&path).list(), expected);
        // Each is found by its own key.
        assert!(expected.iter().all(|recent| recents.get(&recent.key()) == Some(recent)));
        assert_eq!(recents.get("gone"), None);

        // Started again it moves to the front, and only the last few stay.
        recents.add(song("a"));
        assert_eq!((recents.list().len(), &recents.list()[0]), (7, &song("a")));
        for id in ["b", "c", "d"] {
            recents.add(song(id));
        }
        let read = Recents::at(&path);
        assert_eq!((read.list().len(), read.list()), (RECENTS, recents.list()));
        assert_eq!(read.list()[..4], ["d", "c", "b", "a"].map(song));

        // An odd entry is left out, as is one with nothing to play, and a broken file set aside.
        let odd = r#"[{"title": "No id"}, 3, {"id": "a", "title": "a", "artist": "X", "genre": ["Nothing"]},
            {"id": "a", "title": "a", "artist": "X", "genre": 5, "link": 7}]"#;
        std::fs::write(&path, odd).expect("a file");
        assert_eq!(**Recents::at(&path).list(), [song("a")]);
        std::fs::write(&path, "{}").expect("a file");
        assert!(Recents::at(&path).list().is_empty());
        assert_eq!(std::fs::read(dir.join("recent.json.broken")).expect("the old file"), b"{}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
