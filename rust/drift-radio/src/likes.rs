//! The liked songs: kept in `likes.json` beside the settings, newest first,
//! as a list of `{"id", "title", "artist", "duration"}`. A file of their own,
//! as the settings are written whole on every track and the likes only grow.

use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use drift_core::Track;
use serde_json::{Value, json};

use crate::{log, settings};

/// The liked songs, saved on every change.
#[derive(Debug, Default)]
pub struct Likes {
    /// Where they are saved; none for the demo and tests.
    path: Option<PathBuf>,
    tracks: Arc<Vec<Track>>,
}

impl Likes {
    /// The user's likes.
    pub fn open() -> Self {
        settings::config_dir().map(|dir| Self::at(&dir.join("likes.json"))).unwrap_or_default()
    }

    /// Likes kept in this file, empty if it doesn't exist yet. One that isn't
    /// a list of songs is set aside as `likes.json.broken`, not written over.
    pub fn at(path: &Path) -> Self {
        let tracks = match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(Value::Array(items)) => items.iter().filter_map(read).collect(),
                _ => {
                    log::note("likes", "likes.json is broken, starting afresh; it is kept as likes.json.broken");
                    if let Err(e) = std::fs::rename(path, path.with_extension("json.broken")) {
                        return Self::unsaved(&e);
                    }
                    Vec::new()
                }
            },
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Self::unsaved(&e),
        };
        Self { path: Some(path.to_owned()), tracks: Arc::new(tracks) }
    }

    /// Likes that are never saved, for the demo and tests.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The file is there but out of reach: this run's likes must not replace it.
    fn unsaved(error: &std::io::Error) -> Self {
        log::note("likes", &format!("can't open likes.json, so likes won't be saved: {error}"));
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

    fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Err(e) = write(path, &self.tracks) {
            log::note("likes", &format!("couldn't save likes.json: {e}"));
        }
    }
}

fn read(item: &Value) -> Option<Track> {
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
    let mut track = Track::new(text("id"), text("title"), text("artist"));
    track.duration = item["duration"].as_f64().unwrap_or(0.0);
    (!track.id.is_empty()).then_some(track)
}

/// By a temporary file and a rename, so a crash midway leaves the old one whole.
fn write(path: &Path, tracks: &[Track]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let items: Vec<Value> = tracks
        .iter()
        .map(|t| json!({"id": t.id, "title": t.title, "artist": t.artist, "duration": t.duration}))
        .collect();
    let temporary = path.with_extension("json.new");
    let mut file = File::create(&temporary)?;
    file.write_all(&serde_json::to_vec_pretty(&items)?)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)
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
}
