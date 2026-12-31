//! The Terminal layout's page: Home, Up next, Liked, an artist's card, the lyrics or the search's results as one flat
//! list of rows, so that one cursor goes through all of them, and the font it is all written in.

use std::collections::HashMap;

use chrono::{Local, NaiveDate, NaiveDateTime, TimeDelta};
use drift_core::{Lyrics, Track};
use drift_radio::engine::{LyricsState, Snapshot, changed};
use slint::fontique_012::fontique::GenericFamily;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::app::{length, model, singers, sync};
use crate::{MainWindow, Section, Singer, TermKind, TermRow, Tr, WindowLayout};

/// A track's start may differ this many seconds from the one noted before the times are written anew: the position
/// comes in whole seconds.
const DRIFT: i64 = 2;
/// No time is known.
const NEVER: i32 = -1;

/// The monospace font: the system's, which on Omarchy is the terminal's own. What the others name is a typewriter's
/// (Courier) or dated, so a better one goes first there.
pub fn font() -> SharedString {
    let mut fonts = slint::fontique_012::shared_collection();
    let better: &[&str] = if cfg!(target_os = "linux") { &[] } else { &["Cascadia Mono", "Menlo"] };
    if let Some(name) = better.iter().find(|name| fonts.family_id(name).is_some()) {
        return (*name).into();
    }
    let id = fonts.generic_families(GenericFamily::Monospace).next();
    id.and_then(|id| fonts.family_name(id)).unwrap_or_default().into()
}

/// The day the window's times are counted from, as Slint has no larger whole numbers.
fn epoch() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2020, 1, 1).unwrap_or_default().into()
}

/// When the track playing began, had it played without a pause, in seconds since [`epoch`]; [`NEVER`] if it is paused
/// or repeats, as then nobody knows when the next one starts. Stays what it was `before` as long as that is about right.
pub fn started(view: &Snapshot, before: i32, now: NaiveDateTime) -> i32 {
    if !view.playing || view.repeat {
        return NEVER;
    }
    let at = (now - epoch()).num_seconds() - view.position;
    if before != NEVER && (at - i64::from(before)).abs() <= DRIFT {
        return before;
    }
    i32::try_from(at).unwrap_or(NEVER)
}

/// "21:47" for each song in Up next, as far as the lengths of those before it are known.
pub fn start_times(view: &Snapshot, started: i32) -> Vec<SharedString> {
    let duration = if view.duration > 0 { view.duration as f64 } else { view.current.duration };
    let mut at = (started != NEVER && duration > 0.0).then(|| f64::from(started) + duration);
    let time = |track: &Track| {
        let text = at.and_then(|at| epoch().checked_add_signed(TimeDelta::seconds(at as i64)));
        at = at.filter(|_| track.duration > 0.0).map(|at| at + track.duration);
        text.map(|time| time.format("%H:%M").to_string()).unwrap_or_default().into()
    };
    view.upcoming.iter().map(time).collect()
}

/// What tells a row from the others, wherever it is.
fn key(row: &TermRow) -> (TermKind, &str, i32) {
    (row.kind, row.id.as_str(), if row.id.is_empty() { row.index } else { 0 })
}

/// The keyboard's cursor can be on it.
fn picks(row: &TermRow) -> bool {
    !matches!(row.kind, TermKind::Heading | TermKind::Note)
}

/// The page's rows, one after another.
struct Page<'a> {
    view: &'a Snapshot,
    tr: &'a dyn Fn(&str) -> SharedString,
    rows: Vec<TermRow>,
}

impl Page<'_> {
    fn add(&mut self, kind: TermKind, title: impl Into<SharedString>) -> &mut TermRow {
        self.rows.push(TermRow { kind, title: title.into(), share: -1.0, ..TermRow::default() });
        let last = self.rows.len() - 1;
        &mut self.rows[last]
    }

    fn song(&mut self, kind: TermKind, track: &Track, index: usize) -> &mut TermRow {
        let current = !track.id.is_empty() && track.id == self.view.current.id;
        let row = self.add(kind, track.title.as_str());
        row.id = track.id.as_str().into();
        row.index = at(index);
        row.details = track.artist.as_str().into();
        row.length = length(track);
        row.current = current;
        row
    }

    /// Something with a name and what is said of it.
    fn named(&mut self, kind: TermKind, id: &str, title: &str, details: &str, index: usize) {
        let row = self.add(kind, title);
        row.id = id.into();
        row.details = details.into();
        row.index = at(index);
    }

    fn home(&mut self) {
        let (view, tr) = (self.view, self.tr);
        if view.current.id.is_empty() {
            self.add(TermKind::Note, tr("Paste a playlist link or search for a song"));
        }
        if !view.playlist_url.is_empty() {
            self.add(TermKind::Playlist, tr("Play my playlist"));
        }
        self.add(TermKind::Heading, tr("Your most played"));
        if view.most_played.is_empty() {
            self.add(TermKind::Note, tr("Press H or the heart while a track plays to keep it here"));
        } else {
            self.add(TermKind::AllLiked, tr("Play all"));
        }
        let plays = |index: usize| view.plays.get(index).copied().unwrap_or(0);
        for (index, track) in view.most_played.iter().enumerate() {
            let row = self.song(TermKind::Liked, track, index);
            row.share = plays(index) as f32 / plays(0).max(1) as f32;
            row.length = plays(index).to_string().into();
        }
        self.add(TermKind::Heading, tr("Moods and genres"));
        if view.loading_genres {
            self.add(TermKind::Note, tr("Loading moods and genres…"));
        }
        for section in view.genres.iter() {
            self.add(TermKind::Heading, section.title.as_str());
            for (title, index) in &section.genres {
                let row = self.add(TermKind::Genre, title.as_str());
                row.index = at(*index);
                row.current = *title == view.genre;
            }
        }
        self.add(TermKind::Note, tr("Any other genre: search for it and open Playlists."));
    }

    fn up_next(&mut self, started: i32) {
        let view = self.view;
        if view.current.id.is_empty() {
            self.add(TermKind::Note, (self.tr)("Paste a playlist link or search for a song"));
        } else {
            let row = self.song(TermKind::Now, &view.current, 0);
            // The place stays the same whatever plays, and the cursor on it too.
            row.id = SharedString::new();
        }
        let liked: std::collections::HashSet<&str> = view.likes.iter().map(|track| track.id.as_str()).collect();
        let times = start_times(view, started);
        for (index, (track, time)) in view.upcoming.iter().zip(times).enumerate() {
            let row = self.song(TermKind::Queued, track, index);
            row.time = time;
            row.liked = liked.contains(track.id.as_str());
            row.from_playlist = track.from_playlist;
        }
    }

    /// `drawn` lends the artists' names, as a model only equals itself.
    fn liked(&mut self, drawn: &HashMap<SharedString, (SharedString, ModelRc<Singer>)>) {
        let (view, tr) = (self.view, self.tr);
        if view.likes.is_empty() {
            self.add(TermKind::Note, tr("Press H or the heart while a track plays to keep it here"));
        } else {
            self.add(TermKind::AllLiked, tr("Play all"));
        }
        if !view.liked_artists.is_empty() {
            self.add(TermKind::Heading, tr("Artists"));
            for (index, artist) in view.liked_artists.iter().enumerate() {
                self.named(TermKind::Artist, &artist.id, &artist.title, &artist.details, index);
            }
            if !view.likes.is_empty() {
                self.add(TermKind::Heading, tr("Songs"));
            }
        }
        for (index, track) in view.likes.iter().enumerate() {
            let names = drawn.get(track.id.as_str()).filter(|(artist, _)| *artist == track.artist.as_str());
            let names = names.map_or_else(|| singers(&track.artist), |(_, names)| names.clone());
            let row = self.song(TermKind::Liked, track, index);
            row.singers = names;
            row.unlikes = true;
        }
    }

    fn artist(&mut self) {
        let (view, tr) = (self.view, self.tr);
        let Some(artist) = &view.artist else { return };
        if view.loading_artist {
            self.add(TermKind::Note, tr("Loading…"));
            return;
        }
        if !artist.details.is_empty() {
            self.add(TermKind::Note, artist.details.as_str());
        }
        if !artist.playlist.is_empty() {
            self.add(TermKind::PlayArtist, tr("Play"));
        }
        let like = tr(if view.artist_liked { "Remove this artist from Liked" } else { "Like this artist" });
        self.add(TermKind::LikeArtist, like).liked = view.artist_liked;
        if !artist.songs.is_empty() {
            self.add(TermKind::Heading, tr("Top songs"));
        }
        for (index, track) in artist.songs.iter().enumerate() {
            let row = self.song(TermKind::TopSong, track, index);
            // The artist is only said when others sing along.
            if row.details == artist.name.as_str() {
                row.details = SharedString::new();
            }
        }
        if !artist.releases.is_empty() {
            self.add(TermKind::Heading, tr("Albums and singles"));
        }
        for (index, release) in artist.releases.iter().enumerate() {
            self.named(TermKind::Release, &release.id, &release.title, &release.details, index);
        }
        if !artist.similar.is_empty() {
            self.add(TermKind::Heading, tr("Similar artists"));
        }
        for (index, other) in artist.similar.iter().enumerate() {
            self.named(TermKind::Artist, &other.id, &other.title, &other.details, index);
        }
    }

    fn results(&mut self) {
        let (view, tr) = (self.view, self.tr);
        if !view.results.is_empty() {
            self.add(TermKind::Heading, tr("Songs"));
        }
        for (index, track) in view.results.iter().enumerate() {
            self.song(TermKind::Found, track, index);
        }
        if !view.artists.is_empty() {
            self.add(TermKind::Heading, tr("Artists"));
        }
        for (index, artist) in view.artists.iter().enumerate() {
            self.named(TermKind::FoundArtist, &artist.id, &artist.title, &artist.details, index);
        }
        if !view.playlists.is_empty() {
            self.add(TermKind::Heading, tr("Playlists"));
            self.add(TermKind::FoundAll, tr("Radio from all of them"));
        }
        for (index, playlist) in view.playlists.iter().enumerate() {
            self.named(TermKind::FoundPlaylist, &playlist.id, &playlist.title, &playlist.details, index);
        }
    }

    fn lyrics(&mut self) {
        let (view, tr) = (self.view, self.tr);
        let lyrics = match lyrics_or_note(view) {
            Ok(lyrics) => lyrics,
            Err(note) => {
                self.add(TermKind::Note, tr(note));
                return;
            }
        };
        if lyrics.starts.is_empty() {
            self.add(TermKind::Note, tr(UNTIMED));
        }
        for (index, line) in lyrics.lines.iter().enumerate() {
            // The cursor passes over the blank lines between the verses.
            let kind = if line.trim().is_empty() { TermKind::Note } else { TermKind::Lyric };
            let row = self.add(kind, line.as_str());
            row.index = at(index);
            row.current = view.lyrics_line == Some(index);
        }
        if !lyrics.source.is_empty() {
            self.add(TermKind::Note, lyrics.source.as_str());
        }
    }
}

/// Said over lyrics that can't follow the song.
pub const UNTIMED: &str = "These lyrics come without times, so they don't follow the song";

/// The lyrics, or what to say in their place.
pub fn lyrics_or_note(view: &Snapshot) -> Result<&Lyrics, &'static str> {
    if view.current.id.is_empty() {
        return Err("Nothing is playing");
    }
    match &view.lyrics {
        LyricsState::Unasked | LyricsState::Loading => Err("Loading…"),
        LyricsState::Missing => Err("YouTube Music has no lyrics for this track"),
        LyricsState::Failed => Err("Couldn't load the lyrics. Press W twice to try again."),
        LyricsState::Found(lyrics) => Ok(lyrics),
    }
}

/// Notes on each row which one the cursor goes to from it, up and down: past the headings, or nowhere at the ends.
fn lead(rows: &mut [TermRow]) {
    let mut last = None;
    for (i, row) in rows.iter_mut().enumerate() {
        row.above = last.map_or(-1, at);
        last = if picks(row) { Some(i) } else { last };
    }
    let mut last = None;
    for (i, row) in rows.iter_mut().enumerate().rev() {
        row.below = last.map_or(-1, at);
        last = if picks(row) { Some(i) } else { last };
    }
}

pub fn at(index: usize) -> i32 {
    i32::try_from(index).unwrap_or(i32::MAX)
}

/// The page there is something for: without results, Up next has the search's place.
fn page(section: Section, view: &Snapshot) -> Section {
    let found = !(view.results.is_empty() && view.playlists.is_empty() && view.artists.is_empty());
    match section {
        Section::Results if !found => Section::UpNext,
        Section::Track => Section::UpNext,
        section => section,
    }
}

/// Whose rows change with these parts of the snapshot.
const LISTED: u32 = changed::CURRENT
    | changed::PLAYING
    | changed::POSITION
    | changed::DURATION
    | changed::REPEAT
    | changed::UPCOMING
    | changed::RESULTS
    | changed::GENRES
    | changed::GENRE
    | changed::PLAYLIST_URL
    | changed::LIKES
    | changed::LIKED_ARTISTS
    | changed::MOST_PLAYED
    | changed::PLAYS
    | changed::ARTIST
    | changed::LYRICS
    | changed::LYRICS_LINE;

/// Brings the rows up to date after a change of the snapshot.
pub fn refresh(window: &MainWindow, view: &Snapshot, all: bool) {
    if window.get_layout() != WindowLayout::Terminal || !(all || view.changed(LISTED)) {
        return;
    }
    // Each second only the position changes, and with it nothing here as long as the track plays on.
    let rest = LISTED & !changed::POSITION;
    if all || view.changed(rest) || started(view, window.get_started(), now()) != window.get_started() {
        list(window, view);
    }
}

pub fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

/// Lists the page that shows. The cursor stays on what it was on, wherever that has gone, and on another page is on its
/// first row; what moved takes no press for a moment.
pub fn list(window: &MainWindow, view: &Snapshot) {
    if window.get_layout() != WindowLayout::Terminal {
        return;
    }
    let started = started(view, window.get_started(), now());
    window.set_started(started);
    if window.get_rows().as_any().downcast_ref::<VecModel<TermRow>>().is_none() {
        window.set_rows(model(Vec::new()));
    }
    let shown = window.get_rows();
    let Some(shown) = shown.as_any().downcast_ref::<VecModel<TermRow>>() else { return };

    let global = window.global::<Tr>();
    let tr = |text: &str| global.invoke_tr(text.into());
    let mut page_rows = Page { view, tr: &tr, rows: Vec::new() };
    let section = page(window.get_section(), view);
    match section {
        Section::Home => page_rows.home(),
        Section::Liked => {
            let named = shown.iter().filter(|row| row.unlikes);
            page_rows.liked(&named.map(|row| (row.id, (row.details, row.singers))).collect());
        }
        Section::Artist => page_rows.artist(),
        Section::Lyrics => page_rows.lyrics(),
        Section::Results => page_rows.results(),
        Section::UpNext | Section::Track => page_rows.up_next(started),
    }
    let mut rows = page_rows.rows;
    let mut total = 0;
    for row in rows.iter_mut().filter(|row| picks(row)) {
        total += 1;
        row.nth = total;
    }
    lead(&mut rows);

    let same_page = window.get_rows_section() == section;
    let before = window.get_cursor();
    let picked = usize::try_from(before).ok().and_then(|at| shown.row_data(at)).filter(|_| same_page);
    let moved = rows.len() < shown.row_count() || shown.iter().zip(&rows).any(|(old, new)| key(&old) != key(new));
    let place = usize::try_from(before).unwrap_or(0);
    // A song may be in the queue twice, so the nearest of those alike.
    let same = |picked: &TermRow| {
        let alike = rows.iter().enumerate().filter(|(_, row)| key(row) == key(picked));
        alike.map(|(at, _)| at).min_by_key(|at| at.abs_diff(place))
    };
    // The search's songs, artists and playlists come in any order, and another search has others: the cursor waits on
    // the first row for all of them, until it is moved.
    let waits = section == Section::Results && !window.get_cursor_moved();
    let found = picked.as_ref().filter(|_| !waits).and_then(same);
    // What was picked is gone: the row now in its place, or the last one.
    let near = |from: usize| {
        let after = rows.iter().enumerate().skip(from).find(|(_, row)| picks(row));
        after.or_else(|| rows.iter().enumerate().rfind(|(_, row)| picks(row))).map(|(at, _)| at)
    };
    // In the lyrics it goes with the song until it is moved, past the blank lines, and waits on the first one.
    let follows = section == Section::Lyrics && !window.get_cursor_moved();
    let line = view.lyrics_line.map_or(NEVER, at);
    let sung = rows.iter().rposition(|row| row.kind == TermKind::Lyric && row.index <= line);
    let sung = sung.or_else(|| rows.iter().position(picks)).filter(|_| follows);
    let cursor = sung.or(found).or_else(|| near(if waits || picked.is_none() { 0 } else { place }));
    let gone = picked.as_ref().is_some_and(|picked| cursor.is_none_or(|at| key(&rows[at]) != key(picked)));
    let seen = window.invoke_cursor_in_sight();

    window.set_cursor(cursor.map_or(-1, at));
    window.set_rows_total(total);
    window.set_rows_section(section);
    sync(shown, rows);
    if !same_page {
        window.invoke_rows_opened();
    } else if moved {
        window.invoke_rows_moved(gone, seen);
    }
    // Who scrolled away from the cursor is left there. Lyrics that have just come had no cursor.
    if sung.is_some() && (!same_page || picked.is_none() || (seen && cursor.map(at) != Some(before))) {
        window.invoke_center_cursor();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(lengths: &[f64]) -> std::sync::Arc<Vec<Track>> {
        let song = |(i, duration): (usize, &f64)| {
            let mut track = Track::new(format!("id{i}"), format!("Song {i}"), "Artist");
            track.duration = *duration;
            track
        };
        lengths.iter().enumerate().map(song).collect::<Vec<_>>().into()
    }

    #[test]
    fn says_when_each_song_starts() {
        let view = Snapshot {
            playing: true,
            duration: 200,
            position: 80,
            upcoming: songs(&[60.0, 0.0, 60.0]),
            ..Snapshot::default()
        };
        let now = NaiveDate::from_ymd_opt(2026, 12, 29).and_then(|day| day.and_hms_opt(23, 57, 0)).expect("a time");
        let at = started(&view, NEVER, now);
        // Nobody knows how long the second is, and so when the third starts.
        assert_eq!(start_times(&view, at), ["23:59", "00:00", ""]);

        // A second more or less doesn't write them anew, a jump does.
        let later =
            |position, seconds| started(&Snapshot { position, ..view.clone() }, at, now + TimeDelta::seconds(seconds));
        assert_eq!((later(81, 0), later(85, 6)), (at, at));
        assert_eq!(later(110, 0), at - 30);
        for unknown in [Snapshot { playing: false, ..view.clone() }, Snapshot { repeat: true, ..view.clone() }] {
            assert_eq!(started(&unknown, at, now), NEVER);
            assert_eq!(start_times(&unknown, NEVER), ["", "", ""]);
        }
    }
}
