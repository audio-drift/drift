//! The Palette layout: one field, and under it a list of all there is to play, open and do. A list opens over another
//! (a step), the field narrows down the one on top, and Esc goes back. What a row does is an [`Act`], kept here beside
//! the rows the window shows.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use drift_core::{Tile, Track};
use drift_radio::engine::{LyricsState, Snapshot, changed};
use drift_radio::net;
use slint::{ComponentHandle, Image, Model, SharedString, VecModel};

use crate::app::{length, link_to_share, model, picture, pixels, singers, small_cover, sync};
use crate::terminal::{UNTIMED, at, lyrics_or_note, now, start_times, started};
use crate::{MainWindow, PaletteIcon, PaletteKind, PaletteRow, Section, Tr, WindowLayout};

/// The side of the covers' places in `main.slint`.
const COVER: f32 = 30.0;
/// How many songs of Up next the first list has.
const NEXT: usize = 3;
/// How much of what is Drift's own is offered for what was typed, before the search itself.
const SONGS: usize = 5;
const ARTISTS: usize = 3;
const GENRES: usize = 4;

/// The layouts by their names in Settings.
pub const NAMES: [(&str, WindowLayout); 8] = [
    ("Classic", WindowLayout::Classic),
    ("Spotify-like", WindowLayout::Menu),
    ("Quiet", WindowLayout::Quiet),
    ("Poster", WindowLayout::Poster),
    ("One line", WindowLayout::OneLine),
    ("Terminal", WindowLayout::Terminal),
    ("Palette", WindowLayout::Palette),
    ("Glass", WindowLayout::Glass),
];

/// Where a song was found, and so what else can be done with it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum From {
    UpNext,
    Liked,
    Elsewhere,
}

/// A list that opens over the first one.
#[derive(Clone, Debug, PartialEq)]
enum Level {
    UpNext,
    Liked,
    MostPlayed,
    Genres,
    Lyrics,
    Settings,
    Themes,
    Layouts,
    Results,
    /// By the page's id, or without one by a song and the name.
    Artist {
        id: String,
        song: String,
        name: String,
    },
    /// What to do with a song; `play` is what Enter does on it.
    Song {
        track: Box<Track>,
        from: From,
        play: Box<Act>,
    },
}

/// What Enter does on a row. `at` is a row's place, which the engine wants to know, and may change.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Open(Level),
    // These start something, and the first list is there again.
    Queued {
        id: String,
        at: usize,
    },
    Liked(String),
    Found {
        id: String,
        at: usize,
    },
    TopSong(String),
    Release(String),
    AllLiked,
    Playlist,
    Genre(i32),
    FoundPlaylist {
        id: String,
        at: usize,
    },
    FoundAll,
    PlayArtist,
    Submit(String),
    // These are done to a song, and its list is there again.
    First {
        id: String,
        at: usize,
    },
    Remove {
        id: String,
        at: usize,
    },
    Unlike(String),
    CopyLink(String),
    // These leave the list as it is.
    /// A line of the lyrics of the track with this id.
    Line {
        id: String,
        at: usize,
    },
    LikeQueued(String),
    LikeArtist,
    Pause,
    Next,
    Previous,
    Like,
    Dislike,
    Repeat,
    Volume,
    Undo,
    Normalize,
    Discord,
    Browser,
    // The rest open something else.
    Theme(String),
    Layout(WindowLayout),
    Shrink,
    Help,
    Panel,
    ReportBug,
    Quit,
}

/// What comes of the list after an [`Act`].
#[derive(PartialEq)]
enum After {
    First,
    Back,
    Stay,
}

impl Act {
    /// What tells a row from the others, wherever it is.
    fn key(&self) -> SharedString {
        match self {
            Self::Queued { id, .. } => format!("queued {id}"),
            Self::Found { id, .. } => format!("found {id}"),
            Self::FoundPlaylist { id, .. } => format!("playlist {id}"),
            Self::First { id, .. } => format!("first {id}"),
            Self::Remove { id, .. } => format!("remove {id}"),
            other => format!("{other:?}"),
        }
        .into()
    }

    fn after(&self) -> After {
        match self {
            Self::Queued { .. }
            | Self::Liked(_)
            | Self::Found { .. }
            | Self::TopSong(_)
            | Self::Release(_)
            | Self::AllLiked
            | Self::Playlist
            | Self::Genre(_)
            | Self::FoundPlaylist { .. }
            | Self::FoundAll
            | Self::PlayArtist
            | Self::Submit(_)
            | Self::Shrink
            | Self::Help
            | Self::Panel => After::First,
            Self::First { .. } | Self::Remove { .. } | Self::Unlike(_) | Self::CopyLink(_) | Self::Theme(_) => {
                After::Back
            }
            _ => After::Stay,
        }
    }

    /// Pressed again and again it goes on, so the second press of a double Enter counts.
    fn repeats(&self) -> bool {
        matches!(self, Self::Next | Self::Previous | Self::Pause | Self::Undo) || self.switches()
    }

    /// It only switches something, or sets it.
    fn switches(&self) -> bool {
        matches!(
            self,
            Self::LikeQueued(_)
                | Self::LikeArtist
                | Self::Like
                | Self::Repeat
                | Self::Volume
                | Self::Normalize
                | Self::Discord
                | Self::Browser
        )
    }

    fn run(&self, window: &MainWindow) {
        match self {
            Self::Queued { at: row, .. } => window.invoke_play_queued(at(*row)),
            Self::Liked(id) => window.invoke_play_liked(id.into()),
            Self::Found { at: row, .. } => window.invoke_play_similar(at(*row)),
            Self::TopSong(id) => window.invoke_play_artist_song(id.into()),
            Self::Release(id) => window.invoke_play_release(id.into()),
            Self::AllLiked => window.invoke_play_likes(),
            Self::Playlist => window.invoke_submit(window.get_playlist_url()),
            Self::Genre(index) => window.invoke_play_genre(*index),
            Self::FoundPlaylist { at: row, .. } => window.invoke_play_playlist(at(*row)),
            Self::FoundAll => window.invoke_play_query(window.get_query()),
            Self::PlayArtist => window.invoke_play_artist(),
            Self::Submit(text) => window.invoke_submit(text.into()),
            Self::First { id, at: row } => window.invoke_play_next(id.into(), at(*row)),
            Self::Remove { id, at: row } => window.invoke_remove_queued(id.into(), at(*row)),
            Self::Unlike(id) => window.invoke_unlike(id.into()),
            Self::Line { id, at: row } => window.invoke_play_line(id.into(), at(*row)),
            Self::CopyLink(link) => window.invoke_copy_link(link.into()),
            Self::LikeQueued(id) => window.invoke_like_queued(id.into()),
            Self::LikeArtist => window.invoke_toggle_artist_like(),
            Self::Pause => window.invoke_toggle_pause(),
            Self::Next => window.invoke_next(),
            Self::Previous => window.invoke_previous(),
            Self::Like => window.invoke_toggle_like(),
            Self::Dislike => window.invoke_dislike(),
            Self::Repeat => window.invoke_set_repeat(!window.get_repeat()),
            Self::Undo => window.invoke_undo(),
            Self::Normalize => window.invoke_set_normalize(!window.get_normalize()),
            Self::Discord => window.invoke_set_discord(!window.get_discord()),
            Self::Browser => window.invoke_next_browser(),
            Self::Theme(id) => window.invoke_pick_theme(id.into()),
            Self::Layout(layout) => window.invoke_set_layout(*layout),
            Self::Shrink => window.invoke_shrink(),
            Self::Help => window.invoke_open_panel(true),
            Self::Panel => window.invoke_open_panel(false),
            Self::ReportBug => window.invoke_report_bug(),
            Self::Quit => window.invoke_quit(),
            // The arrows set it, and lists open in [`State::enter`].
            Self::Volume | Self::Open(_) => {}
        }
    }
}

type Item = (PaletteRow, Option<Act>);

/// Makes the rows out of a snapshot and what the window knows.
struct Page<'a> {
    window: &'a MainWindow,
    view: &'a Snapshot,
    tr: &'a dyn Fn(&str) -> SharedString,
    /// The pictures drawn before, as one only equals itself.
    covers: &'a HashMap<SharedString, Image>,
    side: u32,
    typed: String,
    theme: &'a str,
    rows: Vec<Item>,
}

impl Page<'_> {
    fn note(&mut self, text: impl Into<SharedString>) {
        self.rows.push((PaletteRow { kind: PaletteKind::Note, title: text.into(), ..PaletteRow::default() }, None));
    }

    /// A section of the list, without its name if that is empty; nothing at all of one without rows.
    fn section(&mut self, title: &str, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        if !title.is_empty() {
            let title = (self.tr)(title);
            self.rows.push((PaletteRow { kind: PaletteKind::Heading, title, ..PaletteRow::default() }, None));
        }
        self.rows.extend(items);
    }

    fn has(&self, text: &str) -> bool {
        self.typed.is_empty() || text.to_lowercase().contains(&self.typed)
    }

    fn matches(&self, (row, _): &Item) -> bool {
        self.has(&format!("{} {}", row.title, row.details))
    }

    /// The same, of the items that have what was typed.
    fn narrowed(&mut self, title: &str, mut items: Vec<Item>) {
        items.retain(|item| self.matches(item));
        self.section(title, items);
    }

    fn item(&self, icon: PaletteIcon, title: &str, hint: impl Into<SharedString>, act: Act) -> Item {
        let row = PaletteRow {
            kind: PaletteKind::Item,
            icon,
            title: (self.tr)(title),
            hint: hint.into(),
            key: act.key(),
            stays: act.after() == After::Stay && !matches!(act, Act::Open(_)),
            ..PaletteRow::default()
        };
        (row, Some(act))
    }

    /// The same with a name that isn't Drift's to translate.
    fn named(&self, icon: PaletteIcon, title: &str, details: &str, act: Act) -> Item {
        let (row, act) = self.item(icon, "", "", act);
        (PaletteRow { title: title.into(), details: details.into(), ..row }, act)
    }

    fn place(&self, icon: PaletteIcon, title: &str, hint: impl Into<SharedString>, level: Level) -> Item {
        self.item(icon, title, hint, Act::Open(level))
    }

    fn switch(&self, icon: PaletteIcon, title: &str, on: bool, act: Act) -> Item {
        self.item(icon, title, (self.tr)(if on { "on" } else { "off" }), act)
    }

    fn song(&self, track: &Track, act: Act) -> Item {
        let (row, act) = self.named(PaletteIcon::Song, &track.title, &track.artist, act);
        let cover = small_cover(self.view, &track.id, self.covers, self.side);
        let row = PaletteRow {
            hint: length(track),
            picture: track.id.as_str().into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            current: !track.id.is_empty() && track.id == self.view.current.id,
            has_actions: true,
            ..row
        };
        (row, act)
    }

    fn tile(&self, tile: &Tile, icon: PaletteIcon, act: Act) -> Item {
        let (row, act) = self.named(icon, &tile.title, &tile.details, act);
        let cover = self.view.picture(&tile.picture, net::ROW_COVER);
        let cover =
            cover.map(|cover| self.covers.get(tile.id.as_str()).cloned().unwrap_or_else(|| picture(cover, self.side)));
        let row = PaletteRow {
            picture: tile.id.as_str().into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            ..row
        };
        (row, act)
    }

    fn artist_tile(&self, tile: &Tile) -> Item {
        let level = Level::Artist { id: tile.id.clone(), song: String::new(), name: tile.title.clone() };
        self.tile(tile, PaletteIcon::Artist, Act::Open(level))
    }

    /// The artists of a song, each to be opened.
    fn artists_of(&self, track: &Track) -> Vec<Item> {
        if track.id.is_empty() || link_to_share(track).is_empty() {
            return Vec::new();
        }
        let artist = |name: SharedString| {
            let level = Level::Artist { id: String::new(), song: track.id.clone(), name: name.to_string() };
            let (row, act) = self.item(PaletteIcon::Artist, "Artist", "", Act::Open(level));
            (PaletteRow { title: name, details: row.title, ..row }, act)
        };
        singers(&track.artist).iter().map(|singer| artist(singer.name)).collect()
    }

    fn queue(&self, most: usize) -> Vec<Item> {
        let times = start_times(self.view, self.window.get_started());
        let songs = self.view.upcoming.iter().zip(times).enumerate().take(most);
        songs
            .map(|(at, (track, time))| {
                let (row, act) = self.song(track, Act::Queued { id: track.id.clone(), at });
                let hint = if time.is_empty() { row.hint } else { time };
                (PaletteRow { hint, ..row }, act)
            })
            .collect()
    }

    fn liked(&self, songs: &[Track]) -> Vec<Item> {
        songs.iter().map(|track| self.song(track, Act::Liked(track.id.clone()))).collect()
    }

    fn genres(&self) -> Vec<Item> {
        let genres = self.view.genres.iter().flat_map(|section| &section.genres);
        genres
            .map(|(title, index)| {
                let (row, act) = self.named(PaletteIcon::Note, title, "", Act::Genre(at(*index)));
                (PaletteRow { current: *title == self.view.genre, ..row }, act)
            })
            .collect()
    }

    fn places(&self) -> Vec<Item> {
        let (view, count) = (self.view, |count: usize| count.to_string());
        let mut places = vec![
            self.place(PaletteIcon::Queue, "Up next", count(view.upcoming.len()), Level::UpNext),
            self.place(PaletteIcon::Heart, "Liked", count(view.likes.len()), Level::Liked),
            self.place(PaletteIcon::Home, "Your most played", "", Level::MostPlayed),
            self.place(PaletteIcon::Note, "Moods and genres", "", Level::Genres),
            self.place(PaletteIcon::Lyrics, "Lyrics", "", Level::Lyrics),
            self.place(PaletteIcon::Gear, "Settings", "", Level::Settings),
        ];
        if found(view) {
            let (row, act) = self.place(PaletteIcon::Search, "Search results", "", Level::Results);
            places.push((PaletteRow { details: view.query.as_str().into(), ..row }, act));
        }
        places
    }

    fn commands(&self) -> Vec<Item> {
        let (view, tr) = (self.view, self.tr);
        let mut all = Vec::new();
        if !view.current.id.is_empty() {
            let (icon, title) = if view.playing { (PaletteIcon::Pause, "Pause") } else { (PaletteIcon::Play, "Play") };
            all.push(self.item(icon, title, tr("Space"), Act::Pause));
            all.push(self.item(PaletteIcon::Next, "Next track", "", Act::Next));
            if view.has_previous {
                all.push(self.item(PaletteIcon::Previous, "Previous track", "", Act::Previous));
            }
            let like = if view.liked { "Remove this track from Liked" } else { "Like this track" };
            all.push(self.item(PaletteIcon::Heart, like, "", Act::Like));
            let link = link_to_share(&view.current);
            if !link.is_empty() {
                all.push(self.item(PaletteIcon::Link, "Copy a link to this track", "", Act::CopyLink(link)));
            }
            all.extend(self.artists_of(&view.current));
            all.push(self.switch(PaletteIcon::Repeat, "Repeat this track", view.repeat, Act::Repeat));
            all.push(self.item(PaletteIcon::Never, "Never play this track again", "", Act::Dislike));
        }
        if view.undo.is_some() {
            all.push(self.item(PaletteIcon::Undo, "Undo a removal or “never play again”", "", Act::Undo));
        }
        all.push(self.item(PaletteIcon::Volume, "Volume", format!("← {}% →", view.volume), Act::Volume));
        all.push(self.item(PaletteIcon::Mini, "Mini player", "Esc", Act::Shrink));
        all
    }

    fn settings(&self) -> Vec<Item> {
        let (window, tr) = (self.window, self.tr);
        let theme = window.get_themes().iter().find(|theme| theme.id == window.get_current_theme());
        let layout = NAMES.iter().find(|(_, layout)| *layout == window.get_layout()).map_or("", |(name, _)| *name);
        let browser = window.get_browser();
        let account = if browser.is_empty() { tr("Sign in") } else { browser };
        vec![
            self.place(PaletteIcon::Theme, "Theme", theme.map(|theme| theme.name).unwrap_or_default(), Level::Themes),
            self.place(PaletteIcon::Layout, "Layout", tr(layout), Level::Layouts),
            self.switch(PaletteIcon::Volume, "Level the loudness of tracks", window.get_normalize(), Act::Normalize),
            self.switch(PaletteIcon::Artist, "Show the track in Discord", window.get_discord(), Act::Discord),
            self.item(PaletteIcon::Artist, "YouTube account", account, Act::Browser),
            self.item(PaletteIcon::Gear, "All settings", "", Act::Panel),
            self.item(PaletteIcon::Note, "Keyboard shortcuts", "", Act::Help),
            self.item(PaletteIcon::Note, "Report a bug", "", Act::ReportBug),
            self.item(PaletteIcon::Never, "Quit", "", Act::Quit),
        ]
    }

    /// The first list, with nothing typed.
    fn first(&mut self) {
        let view = self.view;
        if view.current.id.is_empty() {
            self.note((self.tr)("Paste a playlist link or search for a song"));
            let mut start = Vec::new();
            if !view.playlist_url.is_empty() {
                start.push(self.item(PaletteIcon::Play, "Play my playlist", "", Act::Playlist));
            }
            start.extend(self.liked(&view.most_played).into_iter().take(NEXT));
            self.section("", start);
        }
        self.section("Up next", self.queue(NEXT));
        self.section("Open", self.places());
        self.section("Commands", self.commands());
    }

    /// What there is for what was typed: Drift's own at once, and YouTube Music on Enter.
    fn answers(&mut self, text: &str) {
        if self.window.invoke_is_link(text.into()) {
            let start = self.item(PaletteIcon::Play, "Start radio", "", Act::Submit(text.to_owned()));
            self.section("", vec![start]);
            return;
        }
        let view = self.view;
        let mut seen = HashSet::new();
        let mut songs = Vec::new();
        let queued = view.upcoming.iter().enumerate();
        let queued = queued.map(|(at, track)| (track, Act::Queued { id: track.id.clone(), at }));
        let liked = view.most_played.iter().chain(view.likes.iter());
        for (track, act) in liked.map(|track| (track, Act::Liked(track.id.clone()))).chain(queued) {
            if songs.len() == SONGS {
                break;
            }
            if self.has(&format!("{} {}", track.title, track.artist)) && seen.insert(track.id.as_str()) {
                songs.push(self.song(track, act));
            }
        }
        self.section("Songs", songs);
        let artists = view.liked_artists.iter().filter(|artist| self.has(&artist.title)).take(ARTISTS);
        let artists = artists.map(|artist| self.artist_tile(artist)).collect();
        self.section("Artists", artists);
        let mut genres = self.genres();
        genres.retain(|genre| self.matches(genre));
        genres.truncate(GENRES);
        self.section("Moods and genres", genres);
        let mut rest = self.places();
        rest.extend(self.commands());
        rest.extend(self.settings());
        self.narrowed("Commands and settings", rest);
        let (row, act) = self.item(PaletteIcon::Search, "Search YouTube Music", "", Act::Submit(text.to_owned()));
        self.section("", vec![(PaletteRow { details: format!("“{text}”").into(), ..row }, act)]);
    }

    fn themes(&self) -> Vec<Item> {
        let themes = self.window.get_themes();
        let theme = |theme: crate::ThemeCard| {
            let (row, act) = self.named(PaletteIcon::Swatch, &theme.name, "", Act::Theme(theme.id.to_string()));
            let hint = if theme.id == self.theme { (self.tr)("in use") } else { SharedString::new() };
            (PaletteRow { hint, paper: theme.background, ink: theme.accent, ..row }, act)
        };
        themes.iter().map(theme).collect()
    }

    fn layouts(&self) -> Vec<Item> {
        let layout = |(name, layout): &(&str, WindowLayout)| {
            let used = *layout == self.window.get_layout();
            let hint = if used { (self.tr)("in use") } else { SharedString::new() };
            self.item(PaletteIcon::Layout, name, hint, Act::Layout(*layout))
        };
        NAMES.iter().map(layout).collect()
    }

    /// `waits` for the search to answer, or `empty` as it found nothing.
    fn results(&mut self, waits: bool, empty: bool) {
        let view = self.view;
        if !waits && !empty && !found(view) && !view.error.is_empty() {
            // The error is over the list.
            let query = view.query.as_str();
            let (row, act) = self.item(PaletteIcon::Search, "Search YouTube Music", "", Act::Submit(query.to_owned()));
            self.section("", vec![(PaletteRow { details: format!("“{query}”").into(), ..row }, act)]);
            return;
        }
        if waits || !found(view) {
            self.note((self.tr)(if empty { "Nothing found." } else { "Searching…" }));
            return;
        }
        let songs = view.results.iter().enumerate();
        let songs = songs.map(|(at, track)| self.song(track, Act::Found { id: track.id.clone(), at })).collect();
        self.narrowed("Songs", songs);
        self.narrowed("Artists", view.artists.iter().map(|artist| self.artist_tile(artist)).collect());
        let mut playlists = Vec::new();
        if !view.playlists.is_empty() {
            playlists.push(self.item(PaletteIcon::Play, "Radio from all of them", "", Act::FoundAll));
        }
        playlists.extend(view.playlists.iter().enumerate().map(|(at, playlist)| {
            let act = Act::FoundPlaylist { id: playlist.id.clone(), at };
            self.named(PaletteIcon::Queue, &playlist.title, &playlist.details, act)
        }));
        self.narrowed("Playlists", playlists);
    }

    fn lyrics(&mut self) {
        let (view, tr) = (self.view, self.tr);
        let lyrics = match lyrics_or_note(view) {
            Ok(lyrics) => lyrics,
            // W is a letter for the field here.
            Err(_) if view.lyrics == LyricsState::Failed => {
                return self.note(tr("Couldn't load the lyrics. Go back and open them again."));
            }
            Err(note) => return self.note(tr(note)),
        };
        let all = self.typed.is_empty();
        if all && lyrics.starts.is_empty() {
            self.note(tr(UNTIMED));
        }
        let lines = lyrics.lines.iter().enumerate().filter(|(_, line)| !line.trim().is_empty());
        let lines = lines.map(|(at, line)| {
            let (row, act) = self.named(PaletteIcon::Note, line, "", Act::Line { id: view.current.id.clone(), at });
            (PaletteRow { current: view.lyrics_line == Some(at), ..row }, act)
        });
        self.narrowed("", lines.collect());
        if all && !lyrics.source.is_empty() {
            self.note(lyrics.source.as_str());
        }
    }

    fn artist(&mut self) {
        let view = self.view;
        let Some(artist) = &view.artist else { return };
        let like = if view.artist_liked { "Remove this artist from Liked" } else { "Like this artist" };
        let mut start = Vec::new();
        if !artist.playlist.is_empty() {
            start.push(self.item(PaletteIcon::Play, "Play", "", Act::PlayArtist));
        }
        start.push(self.item(PaletteIcon::Heart, like, "", Act::LikeArtist));
        self.narrowed("", start);
        let songs = artist.songs.iter().map(|track| {
            let (row, act) = self.song(track, Act::TopSong(track.id.clone()));
            // The artist is only said when others sing along.
            let details = if track.artist == artist.name { SharedString::new() } else { row.details };
            (PaletteRow { details, ..row }, act)
        });
        self.narrowed("Top songs", songs.collect());
        let releases = artist.releases.iter();
        let releases = releases.map(|tile| self.tile(tile, PaletteIcon::Song, Act::Release(tile.id.clone())));
        self.narrowed("Albums and singles", releases.collect());
        self.narrowed("Similar artists", artist.similar.iter().map(|other| self.artist_tile(other)).collect());
    }

    /// What can be done with a song, as far as the engine can where it was found.
    fn actions(&self, track: &Track, from: From, play: &Act) -> Vec<Item> {
        let view = self.view;
        let title = if from == From::UpNext { "Play" } else { "Play radio like this song" };
        let mut all = vec![self.item(PaletteIcon::Play, title, "", play.clone())];
        if from == From::UpNext
            && let Act::Queued { id, at } = play
        {
            if *at > 0 {
                all.push(self.item(PaletteIcon::Up, "Play next", "", Act::First { id: id.clone(), at: *at }));
            }
            let liked = view.likes.iter().any(|liked| liked.id == *id);
            let like = if liked { "Remove this track from Liked" } else { "Like this track" };
            all.push(self.item(PaletteIcon::Heart, like, "", Act::LikeQueued(id.clone())));
        }
        all.extend(self.artists_of(track));
        let link = link_to_share(track);
        if !link.is_empty() {
            all.push(self.item(PaletteIcon::Link, "Copy a link to this track", "", Act::CopyLink(link)));
        }
        match play {
            Act::Queued { id, at } => {
                all.push(self.item(
                    PaletteIcon::Never,
                    "Remove from Up next",
                    "",
                    Act::Remove { id: id.clone(), at: *at },
                ));
            }
            Act::Liked(id) => {
                all.push(self.item(PaletteIcon::Heart, "Remove this track from Liked", "", Act::Unlike(id.clone())));
            }
            _ => {}
        }
        all
    }
}

/// The search found something.
fn found(view: &Snapshot) -> bool {
    !(view.results.is_empty() && view.playlists.is_empty() && view.artists.is_empty())
}

/// A row by its key, and its place, as a song may be on a list twice.
type Origin = (SharedString, usize);

/// Where the cursor goes as the list is made anew.
enum Cursor {
    /// It stays on what it was on.
    Keep,
    First,
    /// By the row's key, the nearest to this place of those alike.
    On(Option<Origin>),
}

/// A list over the one before it, and the row that opened it.
struct Step {
    level: Level,
    from: Option<Origin>,
}

/// Which lists are open, and what the rows of the one on top do.
#[derive(Default)]
pub struct State {
    steps: Vec<Step>,
    acts: Vec<Option<Act>>,
    /// The cursor is on a row the user moved it to, or led there from, and not just on the first.
    moved: bool,
    /// The search was asked, and what the snapshot has is another one's.
    searching: bool,
    /// The search is over without a find.
    empty: bool,
    /// The same as `searching` for the artist's card.
    calling: bool,
    /// The theme in use, while another is only looked at.
    theme: String,
    /// That other one, and how to show it, or the one in use again.
    looked_at: Option<String>,
    show_theme: Option<Rc<dyn Fn(Option<String>)>>,
}

/// Whose rows change with these parts of the snapshot. The covers and photos come one by one, but change only theirs.
const LISTED: u32 = changed::CURRENT
    | changed::PLAYING
    | changed::DURATION
    | changed::REPEAT
    | changed::VOLUME
    | changed::NORMALIZE
    | changed::COOKIES
    | changed::STATUS
    | changed::UPCOMING
    | changed::UNDO
    | changed::RESULTS
    | changed::GENRES
    | changed::GENRE
    | changed::PLAYLIST_URL
    | changed::LIKES
    | changed::LIKED_ARTISTS
    | changed::MOST_PLAYED
    | changed::ARTIST
    | changed::LYRICS
    | changed::LYRICS_LINE
    | changed::ROW_COVERS
    | changed::PICTURES;

impl State {
    /// Back to the first list, as in a window just built.
    pub fn reset(&mut self) {
        let show_theme = self.show_theme.take();
        let looked_at = self.looked_at.take().is_some();
        *self = Self { show_theme, ..Self::default() };
        if looked_at {
            self.show(None);
        }
    }

    fn show(&self, theme: Option<String>) {
        if let Some(show) = &self.show_theme {
            show(theme);
        }
    }

    fn top(&self) -> Option<&Level> {
        self.steps.last().map(|step| &step.level)
    }

    /// Opens a list over the one there is, and asks for what it lacks.
    fn enter(&mut self, window: &MainWindow, view: &Snapshot, level: Level, mut from: Option<Origin>) {
        // The same search again, after it failed.
        if level == Level::Results && self.top() == Some(&level) {
            from = self.steps.pop().and_then(|step| step.from);
        }
        window.set_field_text(SharedString::new());
        let mut cursor = Cursor::First;
        match &level {
            Level::MostPlayed | Level::Genres => window.invoke_open_home(),
            Level::Liked => window.invoke_open_liked(),
            Level::Themes => {
                window.invoke_reload_themes();
                self.theme = window.get_current_theme().into();
                cursor = Cursor::On(Some((Act::Theme(self.theme.clone()).key(), 0)));
            }
            Level::Layouts => cursor = Cursor::On(Some((Act::Layout(window.get_layout()).key(), 0))),
            Level::Artist { .. } => self.call(window, &level),
            _ => {}
        }
        self.steps.push(Step { level, from });
        self.list(window, view, cursor);
    }

    fn call(&mut self, window: &MainWindow, level: &Level) {
        if let Level::Artist { id, song, name } = level {
            self.calling = true;
            if id.is_empty() {
                window.invoke_open_artist_of(song.into(), name.into());
            } else {
                window.invoke_open_artist(id.into(), name.into());
            }
        }
    }

    /// Goes back to the list before, on the row that led from it. False if this is the first one.
    fn leave(&mut self, window: &MainWindow, view: &Snapshot) -> bool {
        let Some(step) = self.steps.pop() else { return false };
        window.set_field_text(SharedString::new());
        // The engine has one card at a time.
        if matches!(step.level, Level::Artist { .. })
            && let Some(before) =
                self.steps.iter().rev().map(|step| &step.level).find(|l| matches!(l, Level::Artist { .. }))
        {
            let before = before.clone();
            self.call(window, &before);
        }
        self.list(window, view, Cursor::On(step.from));
        true
    }

    fn first(&mut self, window: &MainWindow, view: &Snapshot) {
        self.steps.clear();
        window.set_field_text(SharedString::new());
        self.list(window, view, Cursor::First);
    }

    /// The name of the list, which leads back.
    fn crumb(&self, view: &Snapshot, tr: &dyn Fn(&str) -> SharedString) -> SharedString {
        match self.top() {
            None => SharedString::new(),
            Some(Level::UpNext) => tr("Up next"),
            Some(Level::Liked) => tr("Liked"),
            Some(Level::MostPlayed) => tr("Your most played"),
            Some(Level::Genres) => tr("Moods and genres"),
            Some(Level::Lyrics) => tr("Lyrics"),
            Some(Level::Settings) => tr("Settings"),
            Some(Level::Themes) => tr("Theme"),
            Some(Level::Layouts) => tr("Layout"),
            Some(Level::Results) if view.query.is_empty() || self.searching => tr("Search results"),
            Some(Level::Results) => view.query.as_str().into(),
            Some(Level::Artist { name, .. }) => name.into(),
            Some(Level::Song { track, .. }) => track.title.as_str().into(),
        }
    }

    /// Lists what the step on top has for what is in the field.
    fn list(&mut self, window: &MainWindow, view: &Snapshot, cursor: Cursor) {
        // The theme's name is on the list under the themes.
        if self.top() != Some(&Level::Themes) && self.looked_at.take().is_some() {
            self.show(None);
        }
        window.set_started(started(view, window.get_started(), now()));
        // They are only asked for while they show.
        let reading = self.top() == Some(&Level::Lyrics);
        window.set_palette_lyrics(reading);
        if window.get_palette_rows().as_any().downcast_ref::<VecModel<PaletteRow>>().is_none() {
            window.set_palette_rows(model(Vec::new()));
        }
        let shown = window.get_palette_rows();
        let Some(shown) = shown.as_any().downcast_ref::<VecModel<PaletteRow>>() else { return };

        let global = window.global::<Tr>();
        let tr = |text: &str| global.invoke_tr(text.into());
        let field = window.get_field_text();
        let covers = shown.iter().filter(|row| row.has_cover).map(|row| (row.picture, row.cover)).collect();
        let mut page = Page {
            window,
            view,
            tr: &tr,
            covers: &covers,
            side: pixels(window.window(), COVER),
            typed: field.trim().to_lowercase(),
            theme: &self.theme,
            rows: Vec::new(),
        };
        match self.top() {
            None if page.typed.is_empty() => page.first(),
            None => page.answers(field.trim()),
            Some(Level::UpNext) => page.narrowed("", page.queue(usize::MAX)),
            Some(Level::Liked) => {
                if !view.likes.is_empty() {
                    page.narrowed("", vec![page.item(PaletteIcon::Play, "Play all", "", Act::AllLiked)]);
                }
                page.narrowed("Artists", view.liked_artists.iter().map(|artist| page.artist_tile(artist)).collect());
                page.narrowed(if view.liked_artists.is_empty() { "" } else { "Songs" }, page.liked(&view.likes));
            }
            Some(Level::MostPlayed) => page.narrowed("", page.liked(&view.most_played)),
            Some(Level::Genres) => {
                page.narrowed("", page.genres());
                if view.loading_genres {
                    page.note(tr("Loading moods and genres…"));
                }
            }
            Some(Level::Lyrics) => page.lyrics(),
            Some(Level::Settings) => page.narrowed("", page.settings()),
            Some(Level::Themes) => page.narrowed("", page.themes()),
            Some(Level::Layouts) => page.narrowed("", page.layouts()),
            Some(Level::Results) => page.results(self.searching, self.empty),
            Some(Level::Artist { .. }) if self.calling || view.loading_artist => page.note(tr("Loading…")),
            Some(Level::Artist { .. }) => page.artist(),
            Some(Level::Song { track, from, play }) => page.narrowed("", page.actions(track, *from, play)),
        }
        if page.rows.is_empty() {
            let songs = matches!(self.top(), Some(Level::Liked | Level::MostPlayed)) && page.typed.is_empty();
            let empty = "Press H or the heart while a track plays to keep it here";
            page.note(tr(if songs { empty } else { "Nothing found." }));
        }
        let (rows, acts): (Vec<PaletteRow>, Vec<Option<Act>>) = page.rows.into_iter().unzip();
        let crumb = self.crumb(view, &tr);

        let opened = !matches!(cursor, Cursor::Keep);
        let before = window.get_palette_cursor();
        let place = usize::try_from(before).unwrap_or(0);
        let picked = shown.row_data(place).filter(|_| before >= 0).map(|row| row.key);
        let nearest = |wanted: &SharedString, place: usize| {
            let alike = rows.iter().enumerate().filter(|(_, row)| !row.key.is_empty() && row.key == *wanted);
            alike.map(|(at, _)| at).min_by_key(|at| at.abs_diff(place))
        };
        let top = || rows.iter().position(|row| !row.key.is_empty());
        // In the lyrics the cursor goes with the song until it is moved, past the blank lines, and waits on the first one.
        let sung = (reading && field.trim().is_empty()).then(|| {
            let sung = |line| acts.iter().rposition(|act| matches!(act, Some(Act::Line { at, .. }) if *at <= line));
            view.lyrics_line.and_then(sung).or_else(top)
        });
        let sung = sung.flatten();
        let first = || sung.or_else(top);
        let led_back = match &cursor {
            Cursor::On(Some((key, place))) => nearest(key, *place),
            _ => None,
        };
        let now_on = match &cursor {
            Cursor::First => first(),
            Cursor::On(_) => led_back.or_else(first),
            Cursor::Keep if !self.moved => first(),
            // What was picked is gone: the row now in its place, or the last one.
            Cursor::Keep => picked.as_ref().and_then(|key| nearest(key, place)).or_else(|| {
                let after = rows.iter().enumerate().skip(place).find(|(_, row)| !row.key.is_empty());
                after.map(|(at, _)| at).or_else(|| rows.iter().rposition(|row| !row.key.is_empty()))
            }),
        };
        let gone = !opened && now_on.map(|at| &rows[at].key) != picked.as_ref().filter(|key| !key.is_empty());
        let moved = rows.len() < shown.row_count() || shown.iter().zip(&rows).any(|(old, new)| old.key != new.key);
        let seen = window.invoke_palette_in_sight();
        if opened {
            // On a row of its own choice the cursor stays, as on one the user moved it to.
            self.moved = led_back.is_some();
        }
        sync(shown, rows);
        self.acts = acts;
        window.set_palette_crumb(crumb);
        self.put(window, now_on);
        window.invoke_palette_listed(opened, moved, gone, seen);
        // Who scrolled away from the cursor is left there. Lyrics that have just come had no cursor.
        if sung.is_some() && !self.moved && (opened || before < 0 || (seen && now_on.map(at) != Some(before))) {
            window.invoke_center_palette_cursor();
        }
    }

    /// The cursor goes to this row, and a theme there is looked at.
    fn put(&mut self, window: &MainWindow, row: Option<usize>) {
        window.set_palette_cursor(row.map_or(-1, at));
        // The headings over it are to be in sight too.
        let act = |at: &usize| self.acts.get(*at).is_some_and(Option::is_some);
        let top = row.map(|row| (0..row).rev().find(act).map_or(0, |before| before + 1));
        window.set_palette_top(top.map_or(-1, at));
        if self.top() == Some(&Level::Themes) && self.moved {
            let theme = match row.and_then(|row| self.acts[row].clone()) {
                Some(Act::Theme(id)) => Some(id).filter(|id| *id != self.theme),
                _ => None,
            };
            if theme != self.looked_at {
                self.looked_at.clone_from(&theme);
                self.show(theme);
            }
        }
    }

    /// The next row up or down, and round from either end.
    fn step(&mut self, window: &MainWindow, up: bool) {
        let rows: Vec<usize> = (0..self.acts.len()).filter(|at| self.acts[*at].is_some()).collect();
        let Some(last) = rows.len().checked_sub(1) else { return };
        let now =
            usize::try_from(window.get_palette_cursor()).ok().and_then(|at| rows.iter().position(|row| *row == at));
        let next = match now {
            None => 0,
            Some(0) if up => last,
            Some(nth) if up => nth - 1,
            Some(nth) if nth == last => 0,
            Some(nth) => nth + 1,
        };
        self.moved = true;
        self.put(window, Some(rows[next]));
        window.invoke_show_palette_cursor();
    }

    /// The step a song's row opens on Tab.
    fn actions(&self, view: &Snapshot, row: usize) -> Option<Level> {
        let play = self.acts.get(row)?.clone()?;
        let has = |songs: &[Track], id: &str| songs.iter().find(|track| track.id == id).cloned();
        let (track, from) = match &play {
            Act::Queued { id, at } => (view.upcoming.get(*at).filter(|t| t.id == *id).cloned()?, From::UpNext),
            Act::Liked(id) => (has(&view.likes, id)?, From::Liked),
            Act::Found { id, .. } => (has(&view.results, id)?, From::Elsewhere),
            Act::TopSong(id) => (has(&view.artist.as_ref()?.songs, id)?, From::Elsewhere),
            _ => return None,
        };
        // Its own list is this one.
        if matches!(self.top(), Some(Level::Song { .. })) {
            return None;
        }
        Some(Level::Song { track: Box::new(track), from, play: Box::new(play) })
    }

    /// The songs of Up next whose actions are open, also under an artist's card, may have moved there. One that is gone
    /// has no actions; false if they were the list that shows.
    fn follow(&mut self, view: &Snapshot) -> bool {
        let shown = self.steps.len();
        let mut at = 0;
        while at < self.steps.len() {
            let gone = match &mut self.steps[at].level {
                Level::Song { play, .. } => match &mut **play {
                    Act::Queued { id, at: place } => {
                        let places = view.upcoming.iter().enumerate().filter(|(_, track)| track.id == *id);
                        match places.map(|(at, _)| at).min_by_key(|now| now.abs_diff(*place)) {
                            Some(now) => {
                                *place = now;
                                false
                            }
                            None => true,
                        }
                    }
                    _ => false,
                },
                _ => false,
            };
            if !gone {
                at += 1;
            } else if at + 1 == shown {
                return false;
            } else {
                // What is open over it leads back to where it was opened from.
                let from = self.steps.remove(at).from;
                self.steps[at].from = from;
            }
        }
        true
    }

    /// The card couldn't be loaded, and an error says so. Back past the other cards too, as asking for one of them again
    /// would take the error away.
    fn give_up_artists(&mut self, window: &MainWindow, view: &Snapshot) {
        let mut from = None;
        while matches!(self.top(), Some(Level::Artist { .. })) {
            from = self.steps.pop().and_then(|step| step.from);
        }
        window.set_field_text(SharedString::new());
        self.list(window, view, Cursor::On(from));
        window.invoke_hold_palette();
    }

    /// Brings the list up to date after a change of the snapshot.
    pub fn refresh(&mut self, window: &MainWindow, view: &Snapshot, all: bool) {
        if window.get_layout() != WindowLayout::Palette {
            return;
        }
        if all {
            // The pictures are made anew.
            window.set_palette_rows(model(Vec::new()));
            return self.list(window, view, Cursor::First);
        }
        if view.changed(changed::RESULTS) || (view.changed(changed::ERROR) && !view.error.is_empty()) {
            self.searching = false;
        }
        // The engine says so once all three searches are in, and may say something else later.
        if view.changed(changed::STATUS)
            && window.global::<Tr>().invoke_tr("Nothing found.".into()) == view.status.as_str()
        {
            self.empty = true;
        }
        if view.changed(changed::ARTIST) {
            self.calling = false;
            if view.artist.is_none() && matches!(self.top(), Some(Level::Artist { .. })) {
                self.give_up_artists(window, view);
                return;
            }
        }
        // With other lyrics the cursor goes with the song again.
        if view.changed(changed::LYRICS) && self.top() == Some(&Level::Lyrics) {
            self.moved = false;
        }
        if view.changed(changed::UPCOMING) && !self.follow(view) {
            self.leave(window, view);
            window.invoke_hold_palette();
            return;
        }
        // Each second only the position changes, and with it nothing here as long as the track plays on.
        if view.changed(LISTED | changed::ERROR) || started(view, window.get_started(), now()) != window.get_started() {
            self.list(window, view, Cursor::Keep);
        }
    }

    /// Lists the same anew, in another language or after a panel closed.
    pub fn again(&mut self, window: &MainWindow, view: &Snapshot) {
        if window.get_layout() == WindowLayout::Palette {
            self.list(window, view, Cursor::Keep);
        }
    }
}

/// What a row does, by Enter or a click. The state is let go of meanwhile, as the layout or the theme may change.
fn take(state: &RefCell<State>, window: &MainWindow, view: &Snapshot, row: i32) {
    let Some(Some(act)) = usize::try_from(row).ok().and_then(|row| state.borrow().acts.get(row).cloned()) else {
        return;
    };
    {
        let mut state = state.borrow_mut();
        state.moved = true;
        state.put(window, usize::try_from(row).ok());
        if !act.repeats() {
            window.invoke_hold_palette();
        }
        // From what was typed the way back is to the first list, where the row may not be.
        let from = usize::try_from(row).ok().map(|row| (act.key(), row));
        let level = match &act {
            Act::Open(level) => Some(level.clone()),
            Act::Submit(text) if !window.invoke_is_link(text.into()) => {
                state.searching = true;
                state.empty = false;
                Some(Level::Results)
            }
            _ => None,
        };
        if let Some(level) = level {
            state.enter(window, view, level, from);
            drop(state);
            return act.run(window);
        }
    }
    let after = act.after();
    // What opens over the list finds the first one under it.
    if after == After::First {
        state.borrow_mut().first(window, view);
    }
    act.run(window);
    let mut state = state.borrow_mut();
    match after {
        After::Back => {
            // On the first list the track's link stays where it was.
            if !state.leave(window, view) {
                state.again(window, view);
            }
        }
        // The cursor goes on with the song from that line, once it plays.
        After::Stay if matches!(act, Act::Line { .. }) => {
            state.moved = !matches!(&view.lyrics, LyricsState::Found(lyrics) if !lyrics.starts.is_empty());
        }
        After::Stay => state.again(window, view),
        After::First => {}
    }
}

/// Answers the window's keys and presses. `view` gives the snapshot there is, and `show_theme` shows a theme without
/// keeping it, or the one in use for none.
pub fn wire(
    window: &MainWindow,
    state: &Rc<RefCell<State>>,
    view: Rc<dyn Fn() -> Arc<Snapshot>>,
    show_theme: Rc<dyn Fn(Option<String>)>,
) {
    state.borrow_mut().show_theme = Some(show_theme);
    let with = |work: fn(&RefCell<State>, &MainWindow, &Snapshot, i32)| {
        let (weak, state, view) = (window.as_weak(), Rc::clone(state), Rc::clone(&view));
        move |row: i32| {
            if let Some(window) = weak.upgrade().filter(|window| window.get_layout() == WindowLayout::Palette) {
                work(&state, &window, &view(), row);
            }
        }
    };
    window.on_palette_take(with(take));
    window.on_palette_actions(with(|state, window, view, row| {
        let mut state = state.borrow_mut();
        let level = usize::try_from(row).ok().and_then(|row| state.actions(view, row));
        if let Some(level) = level {
            let at = row as usize;
            let from = window.get_palette_rows().row_data(at).map(|row| (row.key, at));
            state.enter(window, view, level, from);
        }
    }));
    let step = with(|state, window, _, up| state.borrow_mut().step(window, up != 0));
    window.on_palette_move(move |up| step(up.into()));
    let back = with(|state, window, view, _| {
        let typed = !window.get_field_text().is_empty();
        if !state.borrow_mut().leave(window, view) {
            if typed {
                state.borrow_mut().first(window, view);
            } else {
                window.invoke_shrink();
            }
        }
    });
    window.on_palette_back(move || back(0));
    let typed = with(|state, window, view, _| state.borrow_mut().list(window, view, Cursor::First));
    window.on_palette_typed(move || typed(0));
    let again = with(|state, window, view, _| state.borrow_mut().again(window, view));
    window.on_palette_again(move || again(0));
    let (weak, held, seen) = (window.as_weak(), Rc::clone(state), Rc::clone(&view));
    window.on_palette_artist(move |name| {
        if let Some(window) = weak.upgrade() {
            let view = seen();
            let level = Level::Artist { id: String::new(), song: view.current.id.clone(), name: name.into() };
            let mut state = held.borrow_mut();
            if state.top() != Some(&level) {
                state.enter(&window, &view, level, None);
            }
        }
    });
    let (weak, held) = (window.as_weak(), Rc::clone(state));
    window.on_palette_open(move |section| {
        if let Some(window) = weak.upgrade() {
            let mut state = held.borrow_mut();
            state.steps.clear();
            let level = match section {
                Section::Home => Level::MostPlayed,
                Section::Liked => Level::Liked,
                Section::Results => Level::Results,
                Section::Lyrics => Level::Lyrics,
                Section::UpNext | Section::Artist | Section::Track => return state.first(&window, &view()),
            };
            state.enter(&window, &view(), level, None);
        }
    });
}
