//! What `--tui` knows and what a key does: the Terminal layout's pages and keys (`main.slint`), without a window.
//! Nothing here reads a clock or touches the terminal: keys, snapshots and the time go in, [`Act`]s come out, and
//! `tui_draw.rs` draws what is left.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::NaiveDateTime;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use drift_core::{is_link, video_link_id};
use drift_radio::engine::{LyricsState, changed};
use drift_radio::i18n::{I18n, arg};
use drift_radio::{Command, Snapshot};
use slint::Model;

use crate::app::{latin, link_to_share, singers, undo_words};
use crate::terminal::{self, Was};
use crate::tui_draw::Scroll;
use crate::tui_field::{Field, one_line};
use crate::{Section, TermKind, TermRow};

/// How long what was just done can be undone, as in the window, and the link that was copied shows.
const SAID: Duration = Duration::from_secs(8);
/// How long Enter does nothing after the row it was meant for has gone, as in the window.
const SETTLE: Duration = Duration::from_millis(300);
/// The parts of a snapshot that never show in a terminal.
const UNSEEN: u32 = changed::COVER | changed::ROW_COVERS | changed::PICTURES;

/// What there is to do after a key.
#[derive(Debug)]
pub enum Act {
    Send(Command),
    /// Show the track in Discord, or stop.
    Discord(bool),
    /// Put this on the clipboard.
    Copy(String),
    Quit,
}

/// What the last line says for a while.
enum Said {
    /// That something can be undone.
    Undo,
    /// That this link was copied.
    Copied(String),
}

pub struct State {
    pub view: Arc<Snapshot>,
    i18n: I18n,
    /// The page that was opened; [`State::page`] is the one that shows.
    section: Section,
    /// The page the artist's card was opened from.
    artist_from: Section,
    pub rows: Vec<TermRow>,
    /// How many of them the cursor can be on.
    pub total: i32,
    pub cursor: Option<usize>,
    /// The user has moved the cursor since the page opened.
    moved: bool,
    /// How far the page, the help and the field are scrolled, which is for the drawing to say.
    pub scroll: Scroll,
    /// The search field, while it is open.
    pub field: Option<Field>,
    /// The keys show over the page.
    pub help: bool,
    /// The search the results that show are for: the snapshot's own is the next one's as soon as that is asked for.
    pub query: String,
    /// When the track began, as `terminal::started` has it.
    started: i32,
    /// The track shows in Discord.
    pub discord: bool,
    /// The volume M goes back to.
    unmuted: i64,
    /// The engine has said how things are, so what it says next is a change.
    heard: bool,
    /// What the last line says, and until when.
    said: Option<(Said, Instant)>,
    /// Enter does nothing before this.
    enter_from: Option<Instant>,
    /// The last key, when it came and when it last did something.
    last_key: Option<(KeyCode, KeyModifiers, Instant, Instant)>,
    /// The screen shows something else than this.
    stale: bool,
}

impl State {
    /// Opens on the page `section`. If that is Home, `Command::OpenHome` is for whoever asks for it.
    pub fn new(i18n: I18n, discord: bool, section: Section) -> Self {
        Self {
            view: Arc::default(),
            i18n,
            section,
            artist_from: Section::UpNext,
            rows: Vec::new(),
            total: 0,
            cursor: None,
            moved: false,
            scroll: Scroll::default(),
            field: None,
            help: false,
            query: String::new(),
            started: 0,
            discord,
            unmuted: 50,
            heard: false,
            said: None,
            enter_from: None,
            last_key: None,
            stale: false,
        }
    }

    pub fn tr(&self, text: &str) -> String {
        self.i18n.tr(text)
    }

    /// The same with `value` in the place of "%1".
    pub fn tr_with(&self, text: &str, value: &str) -> String {
        arg(&self.i18n.tr(text), &[value])
    }

    /// Whether to draw again, asked once for each time it is drawn.
    pub fn take_stale(&mut self) -> bool {
        std::mem::take(&mut self.stale)
    }

    /// The terminal has another size.
    pub fn resized(&mut self) {
        self.stale = true;
    }

    /// The page that shows.
    pub fn page(&self) -> Section {
        terminal::page(self.section, &self.view)
    }

    /// The search has found something, whether or not its page shows.
    pub fn searching(&self) -> bool {
        terminal::found(&self.view)
    }

    /// The cursor goes with the song through the lyrics.
    pub fn follows(&self) -> bool {
        self.page() == Section::Lyrics && !self.moved
    }

    /// Hears a snapshot of the engine; `time` is the time of day.
    pub fn hear(&mut self, view: Arc<Snapshot>, now: Instant, time: NaiveDateTime) -> Vec<Act> {
        // The first says how things are and not what has just been done.
        let first = !std::mem::replace(&mut self.heard, true);
        let news = |bits: u32| !first && view.changed(bits);
        self.stale |= first || view.changed(!UNSEEN);
        if news(changed::UNDO) {
            if view.undo.is_some() {
                self.said = Some((Said::Undo, now + SAID));
            } else if matches!(self.said, Some((Said::Undo, _))) {
                self.said = None;
            }
        }
        if first || view.changed(changed::RESULTS) {
            self.query.clone_from(&view.query);
        }
        let lists = first || terminal::relists(&view, self.started, time);
        let before = self.page();
        // The lyrics that came are another song's, and the cursor goes with it again.
        if news(changed::LYRICS) && before == Section::Lyrics {
            self.moved = false;
        }
        let (artist, results) = (news(changed::ARTIST), news(changed::RESULTS));
        self.view = view;
        if artist && self.view.artist.is_none() && self.section == Section::Artist {
            self.section = self.behind_artist();
        }
        if results {
            if self.searching() {
                self.section = Section::Results;
            } else if self.section == Section::Results {
                self.section = Section::UpNext;
            }
        }
        if lists {
            self.started = terminal::started(&self.view, self.started, time);
        }
        if self.page() != before {
            // An Enter on its way was meant for the page before.
            self.enter_from = Some(now + SETTLE);
            return self.turn(before, now);
        }
        if lists {
            self.list(now);
        }
        Vec::new()
    }

    /// The language changed.
    pub fn translated(&mut self, now: Instant, time: NaiveDateTime) {
        self.stale = true;
        self.started = terminal::started(&self.view, self.started, time);
        self.list(now);
    }

    /// Opens a page.
    fn open(&mut self, section: Section, now: Instant) -> Vec<Act> {
        let before = self.page();
        self.section = section;
        if self.page() == before { Vec::new() } else { self.turn(before, now) }
    }

    /// Another page shows than `before`: it starts at its top, and what it needs is asked for.
    fn turn(&mut self, before: Section, now: Instant) -> Vec<Act> {
        self.stale = true;
        self.rows.clear();
        self.cursor = None;
        self.moved = false;
        self.scroll.top = 0;
        self.list(now);
        let mut acts = Vec::new();
        // The engine asks for lyrics only while the small covers are wanted too, as a window that is closed has
        // neither. Nothing here shows covers, so they are wanted just for as long as the lyrics are open.
        if before == Section::Lyrics {
            acts.extend([Command::ShowLyrics(false), Command::RowCovers(false)].map(Act::Send));
        }
        match self.page() {
            Section::Lyrics => acts.extend([Command::RowCovers(true), Command::ShowLyrics(true)].map(Act::Send)),
            Section::Home => acts.push(Act::Send(Command::OpenHome)),
            _ => {}
        }
        acts
    }

    fn list(&mut self, now: Instant) {
        let tr = |text: &str| self.i18n.tr(text).into();
        let page = self.page();
        let (rows, total) = terminal::rows(page, &self.view, &tr, self.started, &HashMap::new());
        let place = self.cursor.unwrap_or(0);
        let was = Was { row: self.cursor.and_then(|at| self.rows.get(at)), place, moved: self.moved };
        let goes = terminal::cursor(page, &self.view, &rows, &was);
        if goes.gone {
            self.enter_from = Some(now + SETTLE);
        }
        (self.rows, self.total, self.cursor) = (rows, total, goes.to);
    }

    /// When something here changes by itself.
    pub fn next(&self) -> Option<Instant> {
        self.said.as_ref().map(|(_, until)| *until)
    }

    /// Lets go of what has had its time.
    pub fn pass(&mut self, now: Instant) {
        if self.next().is_some_and(|until| until <= now) {
            self.said = None;
            self.stale = true;
        }
    }

    /// What Z would take back, while that is offered.
    pub fn undo(&self) -> Option<String> {
        let Some((Said::Undo, _)) = &self.said else { return None };
        let (text, title) = undo_words(self.view.undo.as_ref()?);
        Some(self.tr_with(text, &title))
    }

    /// The link that was just copied. A terminal may have refused it without a word.
    pub fn copied(&self) -> Option<&str> {
        match &self.said {
            Some((Said::Copied(link), _)) => Some(link),
            _ => None,
        }
    }

    pub fn picked(&self) -> Option<&TermRow> {
        self.rows.get(self.cursor?)
    }

    /// Does what the key says. `now` is when it came.
    pub fn key(&mut self, key: KeyEvent, now: Instant) -> Vec<Act> {
        if key.kind == KeyEventKind::Release {
            return Vec::new();
        }
        self.pass(now);
        let code = match key.code {
            KeyCode::Char(c) => latin(&c.to_string()).chars().next().map_or(key.code, KeyCode::Char),
            code => code,
        };
        // Asked in the field too, though what is typed there is never held back: the Enter that ends the search may
        // still be down after it.
        let held = self.is_held(code, key, now);
        if key.modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            return vec![Act::Quit];
        }
        if key.modifiers == KeyModifiers::CONTROL && matches!(code, KeyCode::Char('f' | 'l')) {
            self.ask();
            return Vec::new();
        }
        if self.field.is_some() {
            return self.edit(key, code, now);
        }
        if held || !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return Vec::new();
        }
        let page = self.page();
        let command = match code {
            KeyCode::Char('q') => return vec![Act::Quit],
            KeyCode::Char('d') => {
                self.discord = !self.discord;
                self.stale = true;
                return vec![Act::Discord(self.discord)];
            }
            KeyCode::Char('c') => return self.copy(now),
            KeyCode::Char('?') => {
                self.help = !self.help;
                self.scroll.help = 0;
                self.stale = true;
                return Vec::new();
            }
            KeyCode::Char('/') => {
                self.ask();
                return Vec::new();
            }
            KeyCode::Char('g') => return self.switch(Section::Home, now),
            KeyCode::Char('f') => return self.switch(Section::Liked, now),
            KeyCode::Char('w') => return self.switch(Section::Lyrics, now),
            KeyCode::Char('a') => return self.switch_artist(now),
            KeyCode::Esc => return self.back(now),
            KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k') if self.help && self.scroll.help_most > 0 => {
                let up = matches!(code, KeyCode::Up | KeyCode::Char('k'));
                let to = if up { self.scroll.help.saturating_sub(1) } else { self.scroll.help + 1 };
                self.scroll.help = to.min(self.scroll.help_most);
                self.stale = true;
                return Vec::new();
            }
            KeyCode::Enter | KeyCode::Char('j' | 'k') if self.help => return Vec::new(),
            KeyCode::Char('j') => return self.go(false),
            KeyCode::Char('k') => return self.go(true),
            KeyCode::Up if page == Section::Results && !self.help => {
                // Up from the first row leads back to the field, as Down leads here from it.
                if self.picked().is_none_or(|row| row.above < 0) {
                    self.ask();
                    return Vec::new();
                }
                return self.go(true);
            }
            KeyCode::Down if page == Section::Results && !self.help => return self.go(false),
            KeyCode::Enter => return self.take(now),
            KeyCode::Char(' ') => Command::TogglePause,
            KeyCode::Char('n') => Command::Next,
            KeyCode::Char('p') => Command::Previous,
            KeyCode::Char('x') => Command::Dislike,
            KeyCode::Char('z') if matches!(self.said, Some((Said::Undo, _))) => Command::Undo,
            KeyCode::Char('h') => Command::ToggleLike,
            KeyCode::Char('m') => Command::SetVolume(self.mute()),
            KeyCode::Char('l') => Command::SetNormalize(!self.view.normalize),
            KeyCode::Char('r') => Command::SetRepeat(!self.view.repeat),
            KeyCode::Char('s') => Command::NextBrowser,
            KeyCode::Left => Command::Seek(-10),
            KeyCode::Right => Command::Seek(10),
            KeyCode::Up => Command::ChangeVolume(5),
            KeyCode::Down => Command::ChangeVolume(-5),
            _ => return Vec::new(),
        };
        vec![Act::Send(command)]
    }

    /// Whether the key is only still down since it last did something. A terminal doesn't say so: it sends the key
    /// again, and that soon after the last time only a key held down comes.
    fn is_held(&mut self, code: KeyCode, key: KeyEvent, now: Instant) -> bool {
        let last = self.last_key.filter(|(last, modifiers, ..)| (*last, *modifiers) == (code, key.modifiers));
        // How long after it did something it is still the same press.
        let gap = match code {
            // Longer than a key is down before it begins to repeat: a second dislike can't be taken back, and a second
            // Enter would pause what the first one played.
            KeyCode::Char('x') | KeyCode::Enter => 700,
            KeyCode::Char(
                'n' | 'p' | 'h' | 'z' | ' ' | 'm' | 'l' | 'r' | 'd' | 'g' | 'f' | 'a' | 'w' | 'c' | 's' | '?',
            )
            | KeyCode::Esc => 100,
            _ => 0,
        };
        let within = |ms, at| now.saturating_duration_since(at) < Duration::from_millis(ms);
        // Repeats come 25 to 90 ms apart, and nobody taps that fast.
        let again = last.is_some_and(|(.., came, did)| within(100, came) || within(gap, did));
        let held = gap > 0 && (key.kind == KeyEventKind::Repeat || again);
        let did = last.filter(|_| held).map_or(now, |(.., did)| did);
        self.last_key = Some((code, key.modifiers, now, did));
        held
    }

    /// Opens the search field, empty, or leaves the open one as it is.
    fn ask(&mut self) {
        self.help = false;
        self.field.get_or_insert_default();
        self.stale = true;
    }

    /// Writes a paste into the field, open or not. It is never taken for keys, nor sent off by a line break in it.
    pub fn paste(&mut self, text: &str) {
        let text = one_line(text);
        if self.field.is_none() && text.trim().is_empty() {
            return;
        }
        self.ask();
        if let Some(field) = &mut self.field {
            field.insert(&text);
        }
    }

    /// A key while the field is open; `code` has the letter on a US keyboard.
    fn edit(&mut self, key: KeyEvent, code: KeyCode, now: Instant) -> Vec<Act> {
        let Some(field) = &mut self.field else { return Vec::new() };
        self.stale = true;
        if key.modifiers == KeyModifiers::CONTROL {
            match code {
                KeyCode::Char('w') => field.delete_word(),
                KeyCode::Char('u') => field.clear(),
                // What Backspace sends in some terminals.
                KeyCode::Char('h') => field.backspace(),
                _ => {}
            }
            return Vec::new();
        }
        match key.code {
            KeyCode::Char(c) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => {
                field.insert(c.encode_utf8(&mut [0; 4]));
            }
            KeyCode::Backspace => field.backspace(),
            KeyCode::Delete => field.delete(),
            KeyCode::Left => field.left(),
            KeyCode::Right => field.right(),
            KeyCode::Home => field.home(),
            KeyCode::End => field.end(),
            KeyCode::Esc => self.field = None,
            KeyCode::Down if self.searching() => {
                self.field = None;
                return self.open(Section::Results, now);
            }
            KeyCode::Enter => return self.submit(now),
            _ => {}
        }
        Vec::new()
    }

    /// Plays the link in the field, or searches for what it says.
    fn submit(&mut self, now: Instant) -> Vec<Act> {
        let text = self.field.take().map(|field| field.text().trim().to_owned()).unwrap_or_default();
        if text.is_empty() {
            return Vec::new();
        }
        let link = is_link(&text) || !video_link_id(&text).is_empty();
        let mut acts = vec![Act::Send(Command::Submit(text))];
        if link {
            acts.extend(self.open(Section::UpNext, now));
        } else if self.page() == Section::Results {
            // The cursor waits on the first row for all that will be found.
            self.moved = false;
            self.list(now);
        }
        acts
    }

    /// Copies the link to the track, if it has one.
    fn copy(&mut self, now: Instant) -> Vec<Act> {
        let link = link_to_share(&self.view.current);
        if link.is_empty() {
            return Vec::new();
        }
        self.said = Some((Said::Copied(link.clone()), now + SAID));
        self.stale = true;
        vec![Act::Copy(link)]
    }

    /// Opens a page by its key, or goes back from it to Up next.
    fn switch(&mut self, section: Section, now: Instant) -> Vec<Act> {
        self.stale |= std::mem::take(&mut self.help);
        let to = if self.page() == section { Section::UpNext } else { section };
        self.open(to, now)
    }

    /// The same for the card of the track's first artist.
    fn switch_artist(&mut self, now: Instant) -> Vec<Act> {
        if self.page() == Section::Artist {
            return self.switch(Section::Artist, now);
        }
        let Some(singer) = singers(&self.view.current.artist).row_data(0) else { return Vec::new() };
        self.help = false;
        let id = self.view.current.id.clone();
        self.show_artist(Command::OpenArtistOf(id, singer.name.into()), now)
    }

    /// Asks for an artist's card and goes to it.
    fn show_artist(&mut self, command: Command, now: Instant) -> Vec<Act> {
        if self.page() != Section::Artist {
            self.artist_from = self.page();
        }
        let mut acts = vec![Act::Send(command)];
        acts.extend(self.open(Section::Artist, now));
        acts
    }

    /// Where the artist's card leads back to.
    fn behind_artist(&self) -> Section {
        if self.artist_from == Section::Results && !self.searching() { Section::UpNext } else { self.artist_from }
    }

    /// Closes what is on top, and at last goes to Up next.
    fn back(&mut self, now: Instant) -> Vec<Act> {
        if std::mem::take(&mut self.help) {
            self.stale = true;
            return Vec::new();
        }
        let (command, to) = if self.page() == Section::Artist {
            (Some(Command::CloseArtist), self.behind_artist())
        } else {
            (self.searching().then_some(Command::ClearResults), Section::UpNext)
        };
        let mut acts: Vec<_> = command.map(Act::Send).into_iter().collect();
        acts.extend(self.open(to, now));
        acts
    }

    /// The volume to set, from the one there is.
    fn mute(&mut self) -> i64 {
        if self.view.volume > 0 {
            self.unmuted = self.view.volume;
            return 0;
        }
        self.unmuted.max(5)
    }

    /// Moves the cursor to the next row up or down.
    fn go(&mut self, up: bool) -> Vec<Act> {
        self.moved = true;
        let to = self.picked().map(|row| if up { row.above } else { row.below });
        if let Some(to) = to.and_then(|to| usize::try_from(to).ok()) {
            self.cursor = Some(to);
            self.stale = true;
        }
        Vec::new()
    }

    /// Plays or opens what the cursor is on.
    fn take(&mut self, now: Instant) -> Vec<Act> {
        if self.enter_from.is_some_and(|from| now < from) {
            return Vec::new();
        }
        let Some(row) = self.picked() else { return Vec::new() };
        let (id, index) = (row.id.to_string(), usize::try_from(row.index).unwrap_or(0));
        let command = match row.kind {
            TermKind::Now => return vec![Act::Send(Command::TogglePause)],
            TermKind::LikeArtist => return vec![Act::Send(Command::ToggleArtistLike)],
            TermKind::Lyric => return self.sing_from(index),
            TermKind::Artist => Command::OpenArtist(id, row.title.to_string()),
            TermKind::FoundArtist => Command::OpenFoundArtist(index),
            TermKind::Queued => Command::PlayQueued(index),
            TermKind::Liked => Command::PlayLiked(id),
            TermKind::AllLiked => Command::PlayLikes,
            TermKind::Playlist => Command::Submit(self.view.playlist_url.clone()),
            TermKind::Genre => Command::PlayGenre(index),
            TermKind::PlayArtist => Command::PlayArtist,
            TermKind::TopSong => Command::PlayArtistSong(id),
            TermKind::Release => Command::PlayRelease(id),
            TermKind::Found => Command::PlaySimilar(index),
            TermKind::FoundPlaylist => Command::PlayPlaylist(index),
            TermKind::FoundAll => Command::PlayQuery(self.query.clone()),
            TermKind::Heading | TermKind::Note => return Vec::new(),
        };
        // A second Enter isn't for the row the cursor goes to.
        self.enter_from = Some(now + SETTLE);
        if matches!(command, Command::OpenArtist(..) | Command::OpenFoundArtist(_)) {
            return self.show_artist(command, now);
        }
        if matches!(command, Command::PlayQueued(_)) {
            // The song goes to the top.
            self.cursor = Some(0);
            self.stale = true;
        }
        let mut acts = vec![Act::Send(command)];
        acts.extend(self.open(Section::UpNext, now));
        acts
    }

    /// Plays from this line of the lyrics, with the cursor going on with the song from there. Without times there is
    /// nowhere to play from.
    fn sing_from(&mut self, line: usize) -> Vec<Act> {
        if !matches!(&self.view.lyrics, LyricsState::Found(lyrics) if !lyrics.starts.is_empty()) {
            return Vec::new();
        }
        self.moved = false;
        self.stale = true;
        vec![Act::Send(Command::PlayLine(self.view.current.id.clone(), line))]
    }
}

#[cfg(test)]
mod tests {
    use drift_core::{Artist, Lyrics, Playlist, Tile, Track};
    use drift_radio::engine::{GenreSection, Undo};

    use super::*;

    fn time() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 29).and_then(|day| day.and_hms_opt(21, 0, 0)).expect("a time")
    }

    /// Songs told apart by a letter each.
    fn named(ids: &str) -> Arc<Vec<Track>> {
        let song = |id: char| Track::new(id.to_string(), format!("Song {id}"), "Artist");
        Arc::new(ids.chars().map(song).collect())
    }

    fn playing(upcoming: &str) -> Snapshot {
        Snapshot {
            current: Track::new("a", "Northern Lights", "Somebody"),
            playing: true,
            duration: 200,
            volume: 80,
            upcoming: named(upcoming),
            changed: u32::MAX,
            ..Snapshot::default()
        }
    }

    /// A state and its clock.
    struct Desk {
        state: State,
        start: Instant,
        ms: u64,
    }

    impl Desk {
        fn new(view: Snapshot) -> Self {
            let mut desk =
                Self { state: State::new(I18n::new("en"), true, Section::UpNext), start: Instant::now(), ms: 0 };
            desk.hear(view);
            desk
        }

        fn now(&self) -> Instant {
            self.start + Duration::from_millis(self.ms)
        }

        fn hear(&mut self, view: Snapshot) {
            self.state.hear(Arc::new(view), self.now(), time());
        }

        fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) -> String {
            let acts = self.state.key(KeyEvent::new(code, modifiers), self.now());
            acts.iter().map(|act| format!("{act:?}")).collect::<Vec<_>>().join(", ")
        }

        /// A key pressed a second after the one before.
        fn tap(&mut self, code: KeyCode) -> String {
            self.ms += 1000;
            self.press(code, KeyModifiers::NONE)
        }

        fn letter(&mut self, letter: char) -> String {
            self.tap(KeyCode::Char(letter))
        }

        /// At which of these moments, in ms, the key does something.
        fn acts_at(&mut self, code: KeyCode, moments: &[u64]) -> Vec<u64> {
            let from = self.ms + 10_000;
            let acts = |ms: &&u64| {
                self.ms = from + **ms;
                !self.press(code, KeyModifiers::NONE).is_empty()
            };
            moments.iter().filter(acts).copied().collect()
        }

        fn picked(&self) -> &str {
            self.state.picked().map_or("", |row| row.title.as_str())
        }
    }

    fn undoable(title: &str) -> Snapshot {
        Snapshot { undo: Some(Undo { title: title.into(), disliked: true }), changed: changed::UNDO, ..playing("xyz") }
    }

    #[test]
    fn every_key_does_what_it_does_in_the_window() {
        let mut desk = Desk::new(playing("xyz"));
        let keys = [
            (' ', ' ', "Send(TogglePause)"),
            ('n', 'т', "Send(Next)"),
            ('p', 'з', "Send(Previous)"),
            ('x', 'ч', "Send(Dislike)"),
            ('h', 'р', "Send(ToggleLike)"),
            ('l', 'д', "Send(SetNormalize(true))"),
            ('r', 'к', "Send(SetRepeat(true))"),
            ('m', 'ь', "Send(SetVolume(0))"),
            ('q', 'й', "Quit"),
            // Nothing to undo, and no key at all.
            ('z', 'я', ""),
            ('y', 'н', ""),
        ];
        for (latin, russian, does) in keys {
            for letter in [latin, russian] {
                assert_eq!(desk.letter(letter), does, "{letter}");
                assert_eq!(desk.letter(letter.to_uppercase().next().unwrap_or(letter)), does, "{letter} with Shift");
            }
        }
        assert_eq!((desk.letter('d').as_str(), desk.letter('в').as_str()), ("Discord(false)", "Discord(true)"));
        let arrows = [KeyCode::Left, KeyCode::Right, KeyCode::Up, KeyCode::Down].map(|code| desk.tap(code));
        assert_eq!(arrows, ["Send(Seek(-10))", "Send(Seek(10))", "Send(ChangeVolume(5))", "Send(ChangeVolume(-5))"]);
        desk.letter('о');
        assert_eq!(desk.picked(), "Song x");
        desk.letter('л');
        assert_eq!(desk.picked(), "Northern Lights");
    }

    #[test]
    fn ctrl_c_quits_on_either_layout_and_other_keys_with_ctrl_do_nothing() {
        let mut desk = Desk::new(playing("xyz"));
        assert_eq!(desk.press(KeyCode::Char('c'), KeyModifiers::CONTROL), "Quit");
        assert_eq!(desk.press(KeyCode::Char('с'), KeyModifiers::CONTROL), "Quit");
        assert_eq!(desk.letter('c'), "");
        for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT, KeyModifiers::SUPER] {
            for code in [KeyCode::Char('q'), KeyCode::Char('n'), KeyCode::Enter, KeyCode::Left] {
                desk.ms += 1000;
                assert_eq!(desk.press(code, modifiers), "", "{code} with {modifiers}");
            }
        }
        let released = KeyEvent::new_with_kind(KeyCode::Char('n'), KeyModifiers::NONE, KeyEventKind::Release);
        assert!(desk.state.key(released, desk.now()).is_empty());
    }

    #[test]
    fn a_key_held_down_acts_once() {
        let mut desk = Desk::new(playing("xyz"));
        // The first repeat comes late enough to be a press of its own; those after it don't.
        assert_eq!(desk.acts_at(KeyCode::Char('n'), &[0, 500, 530, 560, 590]), [0, 500]);
        assert_eq!(desk.acts_at(KeyCode::Char('n'), &[0, 150, 300, 450]), [0, 150, 300, 450]);
        // What can't be taken back waits for longer, but only since it was last done: tapped, it goes on.
        let down: Vec<_> = [0].into_iter().chain((500..5500).step_by(30)).collect();
        for code in [KeyCode::Char('x'), KeyCode::Enter] {
            assert_eq!(desk.acts_at(code, &[0, 500, 1000]), [0, 1000], "{code} tapped");
            assert_eq!(desk.acts_at(code, &down), [0], "{code} held down");
        }
        assert_eq!(desk.acts_at(KeyCode::Char('n'), &down), [0, 500]);
        assert_eq!(desk.acts_at(KeyCode::Right, &[0, 500, 530, 560]), [0, 500, 530, 560]);
        // The same letter on either layout is the same key, and a terminal that knows of repeats says so.
        desk.letter('n');
        desk.ms += 50;
        assert_eq!(desk.press(KeyCode::Char('т'), KeyModifiers::NONE), "");
        desk.ms += 5000;
        let repeated = KeyEvent::new_with_kind(KeyCode::Char('n'), KeyModifiers::NONE, KeyEventKind::Repeat);
        assert!(desk.state.key(repeated, desk.now()).is_empty());
    }

    #[test]
    fn enter_counts_again_after_another_key() {
        let mut desk = Desk::new(playing("xyz"));
        assert_eq!(desk.tap(KeyCode::Enter), "Send(TogglePause)");
        desk.ms += 200;
        desk.press(KeyCode::Char('j'), KeyModifiers::NONE);
        desk.ms += 200;
        assert_eq!(desk.press(KeyCode::Enter, KeyModifiers::NONE), "Send(PlayQueued(0))");
    }

    #[test]
    fn m_brings_back_the_volume_it_silenced() {
        let mut desk = Desk::new(playing("xyz"));
        assert_eq!(desk.letter('m'), "Send(SetVolume(0))");
        desk.hear(Snapshot { volume: 0, ..playing("xyz") });
        assert_eq!(desk.letter('m'), "Send(SetVolume(80))");
        // Silent since before Drift started.
        let mut desk = Desk::new(Snapshot { volume: 0, ..playing("xyz") });
        assert_eq!(desk.letter('m'), "Send(SetVolume(50))");
        // So quiet that it would seem not to work.
        desk.hear(Snapshot { volume: 2, ..playing("xyz") });
        desk.letter('m');
        desk.hear(Snapshot { volume: 0, ..playing("xyz") });
        assert_eq!(desk.letter('m'), "Send(SetVolume(5))");
    }

    #[test]
    fn what_was_done_can_be_undone_for_eight_seconds() {
        let mut desk = Desk::new(playing("xyz"));
        desk.hear(undoable("Paper Boats"));
        assert_eq!(desk.state.undo().as_deref(), Some("“Paper Boats” won't play again"));
        assert_eq!(desk.state.next(), Some(desk.now() + Duration::from_secs(8)));
        desk.ms += 7000;
        assert_eq!(desk.press(KeyCode::Char('z'), KeyModifiers::NONE), "Send(Undo)");
        desk.state.take_stale();
        desk.ms += 1000;
        assert_eq!(desk.press(KeyCode::Char('z'), KeyModifiers::NONE), "");
        assert_eq!((desk.state.undo(), desk.state.next(), desk.state.take_stale()), (None, None, true));

        // Undone, there is nothing left to undo.
        desk.hear(undoable("Paper Boats"));
        desk.hear(Snapshot { undo: None, ..undoable("") });
        assert_eq!((desk.state.undo(), desk.letter('z').as_str()), (None, ""));
    }

    #[test]
    fn the_first_snapshot_is_no_change() {
        let mut desk = Desk::new(Snapshot { changed: u32::MAX, ..undoable("Paper Boats") });
        assert_eq!(desk.state.undo(), None);
        assert!(desk.state.take_stale());
        // Nor is what doesn't show in a terminal.
        desk.hear(Snapshot { changed: UNSEEN, ..playing("xyz") });
        assert!(!desk.state.take_stale());
        desk.hear(Snapshot { changed: changed::POSITION, position: 1, ..playing("xyz") });
        assert!(desk.state.take_stale());
    }

    #[test]
    fn a_seek_changes_when_songs_start_and_a_second_lists_nothing() {
        let songs: Vec<_> = named("xy").iter().map(|song| Track { duration: 100.0, ..song.clone() }).collect();
        let songs = Arc::new(songs);
        let at = |position| Snapshot { position, upcoming: Arc::clone(&songs), ..playing("") };
        let goes_on = |position| Snapshot { changed: changed::POSITION, ..at(position) };
        let times = |desk: &Desk| desk.state.rows.iter().map(|row| row.time.to_string()).collect::<Vec<_>>();
        let mut desk = Desk::new(at(0));
        assert_eq!(times(&desk), ["", "21:03", "21:05"]);

        // Rows listed again would lose the mark.
        desk.state.rows[1].title = "marked".into();
        desk.state.hear(Arc::new(goes_on(1)), desk.now(), time() + chrono::TimeDelta::seconds(1));
        assert_eq!((desk.state.rows[1].title.as_str(), desk.state.view.position), ("marked", 1));

        desk.hear(goes_on(120));
        assert_eq!(times(&desk), ["", "21:01", "21:03"]);
    }

    #[test]
    fn the_cursor_stays_on_its_song_and_enter_plays_it() {
        let mut desk = Desk::new(playing("xyz"));
        assert_eq!((desk.picked(), desk.state.total), ("Northern Lights", 4));
        assert_eq!(desk.tap(KeyCode::Enter), "Send(TogglePause)");
        desk.letter('k');
        assert_eq!(desk.picked(), "Northern Lights");
        let songs = ["j", "j", "j", "j"].map(|_| {
            desk.letter('j');
            desk.picked().to_owned()
        });
        assert_eq!(songs, ["Song x", "Song y", "Song z", "Song z"]);
        desk.letter('k');
        desk.hear(playing("yzw"));
        assert_eq!((desk.picked(), desk.state.cursor), ("Song y", Some(1)));
        // On to the track that plays from then on, which the second of a double Enter doesn't pause.
        assert_eq!(desk.tap(KeyCode::Enter), "Send(PlayQueued(0))");
        assert_eq!(desk.picked(), "Northern Lights");
        desk.press(KeyCode::Char('j'), KeyModifiers::NONE);
        desk.ms += 299;
        assert_eq!(desk.press(KeyCode::Enter, KeyModifiers::NONE), "");
        desk.press(KeyCode::Char('j'), KeyModifiers::NONE);
        desk.ms += 1;
        assert_eq!(desk.press(KeyCode::Enter, KeyModifiers::NONE), "Send(PlayQueued(1))");
    }

    #[test]
    fn enter_isnt_for_the_song_that_took_the_place_of_another() {
        let mut desk = Desk::new(playing("xyz"));
        desk.letter('j');
        desk.letter('j');
        desk.hear(playing("xz"));
        assert_eq!(desk.picked(), "Song z");
        desk.ms += 299;
        assert_eq!(desk.press(KeyCode::Enter, KeyModifiers::NONE), "");
        assert_eq!(desk.tap(KeyCode::Enter), "Send(PlayQueued(1))");
    }

    #[test]
    fn without_a_track_there_is_nothing_to_pick() {
        let mut desk = Desk::new(Snapshot::default());
        assert_eq!((desk.state.cursor, desk.state.rows.len()), (None, 1));
        assert_eq!((desk.tap(KeyCode::Enter), desk.letter('j')), (String::new(), String::new()));
        desk.hear(playing("xyz"));
        assert_eq!(desk.picked(), "Northern Lights");
    }

    /// The id of a track that has a link.
    const SHARED: &str = "dQw4w9WgXcQ";

    fn tile(id: &str) -> Tile {
        Tile { id: id.into(), title: format!("Artist {id}"), ..Tile::default() }
    }

    fn mix(id: &str) -> Playlist {
        Playlist { id: id.into(), title: format!("Mix {id}"), ..Playlist::default() }
    }

    fn lyrics(lines: usize) -> LyricsState {
        // A blank line after every other one, as between verses.
        let text = |i: usize| if i % 3 == 2 { String::new() } else { format!("Line {i}") };
        let starts = (0..lines).map(|i| 2.0 * i as f64).collect();
        LyricsState::Found(Arc::new(Lyrics { lines: (0..lines).map(text).collect(), starts, source: String::new() }))
    }

    /// Something of everything but results and a card.
    fn listened() -> Snapshot {
        let section = GenreSection { title: "Moods".into(), genres: vec![("Chill".into(), 7)] };
        Snapshot {
            likes: named("bcd"),
            liked_artists: Arc::new(vec![tile("L")]),
            most_played: named("cb"),
            plays: Arc::new(vec![4, 1]),
            genres: Arc::new(vec![section]),
            playlist_url: "https://x?list=1".into(),
            changed: 0,
            ..playing("xyz")
        }
    }

    fn found(ids: &str) -> Snapshot {
        Snapshot {
            results: named(ids),
            artists: Arc::new(vec![tile("F")]),
            playlists: Arc::new(vec![mix("M")]),
            query: "кино".into(),
            changed: changed::RESULTS,
            ..listened()
        }
    }

    fn card(name: &str) -> Snapshot {
        let artist = Artist {
            name: name.into(),
            playlist: "PL".into(),
            songs: named("s").to_vec(),
            releases: vec![tile("R")],
            similar: vec![tile("O")],
            ..Artist::default()
        };
        Snapshot { artist: Some(Arc::new(artist)), changed: changed::ARTIST, ..listened() }
    }

    fn sung(line: Option<usize>) -> Snapshot {
        Snapshot {
            lyrics: lyrics(60),
            lyrics_line: line,
            changed: changed::LYRICS | changed::LYRICS_LINE,
            ..listened()
        }
    }

    const NOTHING: &str = "";
    const LYRICS_ON: &str = "Send(RowCovers(true)), Send(ShowLyrics(true))";
    const LYRICS_OFF: &str = "Send(ShowLyrics(false)), Send(RowCovers(false))";

    impl Desk {
        fn told(&mut self, view: Snapshot) -> String {
            self.ms += 1000;
            let acts = self.state.hear(Arc::new(view), self.now(), time());
            acts.iter().map(|act| format!("{act:?}")).collect::<Vec<_>>().join(", ")
        }

        fn page(&self) -> Section {
            self.state.page()
        }

        fn typed(&mut self, text: &str) {
            for letter in text.chars() {
                self.ms += 5;
                assert_eq!(self.press(KeyCode::Char(letter), KeyModifiers::NONE), NOTHING);
            }
        }

        fn field(&self) -> Option<&str> {
            self.state.field.as_ref().map(Field::text)
        }

        /// Presses Enter on every row of the page, and returns what each did and where it led. The page is opened again
        /// by `open` in between.
        fn takes(&mut self, open: impl Fn(&mut Self)) -> Vec<(String, String, Section)> {
            open(self);
            let rows = self.state.total;
            let take = |row| {
                open(self);
                for _ in 0..row {
                    self.letter('j');
                }
                let title = self.picked().to_owned();
                (title, self.tap(KeyCode::Enter), self.page())
            };
            (0..rows).map(take).collect()
        }
    }

    fn same(taken: &[(String, String, Section)], expected: &[(&str, &str, Section)]) {
        let taken: Vec<_> = taken.iter().map(|(title, act, page)| (title.as_str(), act.as_str(), *page)).collect();
        assert_eq!(taken, expected);
    }

    #[test]
    fn enter_does_what_each_row_of_home_and_liked_says() {
        let mut desk = Desk::new(listened());
        let taken = desk.takes(|desk| {
            if desk.page() != Section::Home {
                assert_eq!(desk.letter('g'), "Send(OpenHome)");
            }
        });
        same(
            &taken,
            &[
                ("Play my playlist", "Send(Submit(\"https://x?list=1\"))", Section::UpNext),
                ("Play all", "Send(PlayLikes)", Section::UpNext),
                ("Song c", "Send(PlayLiked(\"c\"))", Section::UpNext),
                ("Song b", "Send(PlayLiked(\"b\"))", Section::UpNext),
                ("Chill", "Send(PlayGenre(7))", Section::UpNext),
            ][..],
        );
        // Its covers aren't wanted, so nobody is told that Liked opens.
        let taken = desk.takes(|desk| {
            if desk.page() != Section::Liked {
                assert_eq!(desk.letter('f'), NOTHING);
            }
            desk.state.cursor = Some(0);
        });
        same(
            &taken,
            &[
                ("Play all", "Send(PlayLikes)", Section::UpNext),
                ("Artist L", "Send(OpenArtist(\"L\", \"Artist L\"))", Section::Artist),
                ("Song b", "Send(PlayLiked(\"b\"))", Section::UpNext),
                ("Song c", "Send(PlayLiked(\"c\"))", Section::UpNext),
                ("Song d", "Send(PlayLiked(\"d\"))", Section::UpNext),
            ],
        );
    }

    #[test]
    fn enter_does_what_each_row_of_the_results_and_a_card_says() {
        let mut desk = Desk::new(listened());
        let taken = desk.takes(|desk| {
            desk.letter('g');
            assert_eq!(desk.told(found("mn")), NOTHING);
        });
        same(
            &taken,
            &[
                ("Song m", "Send(PlaySimilar(0))", Section::UpNext),
                ("Song n", "Send(PlaySimilar(1))", Section::UpNext),
                ("Artist F", "Send(OpenFoundArtist(0))", Section::Artist),
                ("Radio from all of them", "Send(PlayQuery(\"кино\"))", Section::UpNext),
                ("Mix M", "Send(PlayPlaylist(0))", Section::UpNext),
            ],
        );
        let mut desk = Desk::new(listened());
        let taken = desk.takes(|desk| {
            if desk.page() == Section::Artist {
                desk.letter('a');
            }
            assert_eq!(desk.letter('a'), "Send(OpenArtistOf(\"a\", \"Somebody\"))");
            desk.told(card("Somebody"));
        });
        same(
            &taken,
            &[
                ("Play", "Send(PlayArtist)", Section::UpNext),
                ("Like this artist", "Send(ToggleArtistLike)", Section::Artist),
                ("Song s", "Send(PlayArtistSong(\"s\"))", Section::UpNext),
                ("Artist R", "Send(PlayRelease(\"R\"))", Section::UpNext),
                ("Artist O", "Send(OpenArtist(\"O\", \"Artist O\"))", Section::Artist),
            ],
        );
    }

    #[test]
    fn the_keys_of_the_pages_lead_there_and_back() {
        let mut desk = Desk::new(listened());
        for (keys, page, opens, leaves) in [
            (['g', 'п'], Section::Home, "Send(OpenHome)", NOTHING),
            (['f', 'а'], Section::Liked, NOTHING, NOTHING),
            (['w', 'ц'], Section::Lyrics, LYRICS_ON, LYRICS_OFF),
            (['a', 'ф'], Section::Artist, "Send(OpenArtistOf(\"a\", \"Somebody\"))", NOTHING),
        ] {
            assert_eq!((desk.letter(keys[0]).as_str(), desk.page()), (opens, page));
            // Held down it does no more.
            desk.ms += 50;
            assert_eq!((desk.press(KeyCode::Char(keys[0]), KeyModifiers::NONE).as_str(), desk.page()), (NOTHING, page));
            assert_eq!((desk.letter(keys[1]).as_str(), desk.page()), (leaves, Section::UpNext));
        }
        // From one to another.
        desk.letter('w');
        assert_eq!(desk.letter('g'), format!("{LYRICS_OFF}, Send(OpenHome)"));
        assert_eq!(desk.letter('w'), LYRICS_ON);
        assert_eq!((desk.tap(KeyCode::Esc).as_str(), desk.page()), (LYRICS_OFF, Section::UpNext));
        assert_eq!(desk.letter('s'), "Send(NextBrowser)");
        // The first of several artists, and nobody's card without a track.
        desk.told(Snapshot {
            current: Track::new("a", "Song", "Кино & BTS"), changed: changed::CURRENT, ..listened()
        });
        assert_eq!(desk.letter('a'), "Send(OpenArtistOf(\"a\", \"Кино\"))");
        let mut desk = Desk::new(Snapshot::default());
        assert_eq!((desk.letter('a').as_str(), desk.page()), (NOTHING, Section::UpNext));
    }

    #[test]
    fn another_page_starts_at_its_top() {
        let mut desk = Desk::new(listened());
        desk.letter('j');
        desk.state.scroll.top = 5;
        desk.letter('f');
        assert_eq!((desk.picked(), desk.state.total, desk.state.scroll.top), ("Play all", 5, 0));
        desk.letter('f');
        assert_eq!((desk.picked(), desk.state.total), ("Northern Lights", 4));
    }

    #[test]
    fn an_artist_s_card_leads_back_to_where_it_was_opened() {
        for (from, back) in [(Section::Home, "Send(OpenHome)"), (Section::Liked, NOTHING), (Section::UpNext, NOTHING)] {
            let mut desk = Desk::new(listened());
            match from {
                Section::Home => _ = desk.letter('g'),
                Section::Liked => _ = desk.letter('f'),
                _ => {}
            }
            desk.letter('a');
            desk.told(card("Somebody"));
            // On to another one, which doesn't change where they lead back to.
            ["j", "j", "j", "j"].iter().for_each(|_| _ = desk.letter('j'));
            assert_eq!(desk.tap(KeyCode::Enter), "Send(OpenArtist(\"O\", \"Artist O\"))");
            desk.told(card("Artist O"));
            let sent = desk.tap(KeyCode::Esc);
            let expected =
                if back.is_empty() { "Send(CloseArtist)".into() } else { format!("Send(CloseArtist), {back}") };
            assert_eq!((sent, desk.page()), (expected, from));
            // The engine's answer changes nothing more.
            assert_eq!(desk.told(Snapshot { changed: changed::ARTIST, ..listened() }), NOTHING);
            assert_eq!(desk.page(), from);
        }
        // The results may have gone meanwhile.
        for (there, back) in [(true, Section::Results), (false, Section::UpNext)] {
            let mut desk = Desk::new(listened());
            desk.told(found("mn"));
            desk.letter('a');
            let opened = Snapshot { changed: changed::ARTIST, artist: card("Somebody").artist, ..found("mn") };
            desk.told(opened);
            desk.letter('a');
            assert_eq!(desk.page(), Section::UpNext);
            desk.tap(KeyCode::Char('/'));
            desk.tap(KeyCode::Down);
            desk.letter('a');
            if !there {
                desk.told(Snapshot { changed: changed::RESULTS, ..card("Somebody") });
            }
            assert_eq!(desk.page(), Section::Artist);
            assert_eq!((desk.tap(KeyCode::Esc).as_str(), desk.page()), ("Send(CloseArtist)", back));
        }
    }

    #[test]
    fn a_card_that_couldn_t_be_loaded_leads_back_too() {
        let mut desk = Desk::new(listened());
        desk.letter('g');
        desk.letter('a');
        desk.told(Snapshot { loading_artist: true, ..card("Somebody") });
        assert_eq!((desk.state.rows.len(), desk.state.cursor), (1, None));
        let failed = Snapshot { error: "No page".into(), changed: changed::ARTIST | changed::ERROR, ..listened() };
        assert_eq!((desk.told(failed.clone()).as_str(), desk.page()), ("Send(OpenHome)", Section::Home));
        // Whoever has gone elsewhere stays there.
        desk.letter('a');
        desk.told(card("Somebody"));
        desk.letter('f');
        assert_eq!((desk.told(failed).as_str(), desk.page()), (NOTHING, Section::Liked));
    }

    #[test]
    fn the_results_open_as_they_come() {
        let mut desk = Desk::new(listened());
        desk.letter('w');
        assert_eq!((desk.told(found("mn")).as_str(), desk.page()), (LYRICS_OFF, Section::Results));
        // An Enter on its way was for the page before.
        assert_eq!((desk.press(KeyCode::Enter, KeyModifiers::NONE).as_str(), desk.picked()), (NOTHING, "Song m"));
        // More of them come, and the cursor waits on the first row until it is moved.
        desk.told(found("omn"));
        assert_eq!(desk.picked(), "Song o");
        desk.letter('j');
        desk.told(found("nom"));
        assert_eq!((desk.picked(), desk.state.cursor), ("Song m", Some(3)));
        // Cleared, they leave their page, and no other.
        let none = Snapshot { changed: changed::RESULTS, ..listened() };
        assert_eq!((desk.told(none.clone()).as_str(), desk.page()), (NOTHING, Section::UpNext));
        desk.letter('g');
        assert_eq!((desk.told(none).as_str(), desk.page()), (NOTHING, Section::Home));
        // What else changes doesn't bring them back.
        desk.told(found("mn"));
        desk.letter('f');
        desk.told(Snapshot { changed: changed::LIKES, ..found("mn") });
        assert_eq!(desk.page(), Section::Liked);
    }

    #[test]
    fn the_results_leave_an_open_field_alone() {
        let mut desk = Desk::new(listened());
        desk.letter('/');
        desk.typed("ки");
        desk.told(found("mn"));
        assert_eq!((desk.page(), desk.field()), (Section::Results, Some("ки")));
        desk.typed("но");
        assert_eq!(desk.field(), Some("кино"));
        // Another search: until it is answered the old results stay, under the name they had.
        assert_eq!(desk.tap(KeyCode::Down), NOTHING);
        desk.letter('j');
        desk.letter('/');
        desk.typed("abba");
        assert_eq!(desk.tap(KeyCode::Enter), "Send(Submit(\"abba\"))");
        assert_eq!((desk.page(), desk.picked()), (Section::Results, "Song m"));
        desk.told(Snapshot { query: "abba".into(), changed: changed::STATUS, ..found("mn") });
        assert_eq!((desk.page(), desk.state.query.as_str()), (Section::Results, "кино"));
        desk.told(Snapshot { query: "abba".into(), ..found("nm") });
        assert_eq!((desk.picked(), desk.state.query.as_str()), ("Song n", "abba"));
    }

    #[test]
    fn the_demo_s_results_are_no_news() {
        let everything = Snapshot { changed: u32::MAX, artist: card("Somebody").artist, ..found("mn") };
        let mut desk = Desk::new(everything);
        assert_eq!(desk.page(), Section::UpNext);
        // But they are there, and the field leads to them.
        desk.letter('/');
        assert_eq!((desk.tap(KeyCode::Down).as_str(), desk.page(), desk.field()), (NOTHING, Section::Results, None));
    }

    #[test]
    fn esc_closes_one_thing_at_a_time() {
        let mut desk = Desk::new(Snapshot { artist: card("Somebody").artist, ..found("mn") });
        desk.letter('f');
        desk.letter('a');
        desk.letter('/');
        assert!(desk.state.field.is_some());
        assert_eq!((desk.tap(KeyCode::Esc).as_str(), desk.field(), desk.page()), (NOTHING, None, Section::Artist));
        desk.letter('?');
        assert_eq!((desk.tap(KeyCode::Esc).as_str(), desk.state.help, desk.page()), (NOTHING, false, Section::Artist));
        assert_eq!((desk.tap(KeyCode::Esc).as_str(), desk.page()), ("Send(CloseArtist)", Section::Liked));
        assert_eq!((desk.tap(KeyCode::Esc).as_str(), desk.page()), ("Send(ClearResults)", Section::UpNext));
        desk.told(Snapshot { changed: changed::RESULTS, ..listened() });
        assert_eq!((desk.tap(KeyCode::Esc).as_str(), desk.page()), (NOTHING, Section::UpNext));
        // Held down it closes one.
        desk.letter('g');
        desk.letter('?');
        assert_eq!(desk.acts_at(KeyCode::Esc, &[0, 40, 80]), [0; 0]);
        assert_eq!((desk.state.help, desk.page()), (false, Section::Home));
    }

    #[test]
    fn the_arrows_pick_among_the_results_and_lead_to_the_field_and_back() {
        let mut desk = Desk::new(listened());
        desk.told(found("mn"));
        let mut down = || {
            assert_eq!(desk.tap(KeyCode::Down), NOTHING);
            desk.picked().to_owned()
        };
        let rows = [down(), down(), down(), down(), down()];
        assert_eq!(rows, ["Song n", "Artist F", "Radio from all of them", "Mix M", "Mix M"]);
        for _ in 0..4 {
            desk.tap(KeyCode::Up);
        }
        assert_eq!((desk.picked(), desk.field()), ("Song m", None));
        assert_eq!((desk.tap(KeyCode::Up).as_str(), desk.field()), (NOTHING, Some("")));
        desk.tap(KeyCode::Up);
        assert_eq!((desk.tap(KeyCode::Down).as_str(), desk.field(), desk.page()), (NOTHING, None, Section::Results));
        // Elsewhere they are the volume, and without results the field stays.
        desk.letter('g');
        assert_eq!(desk.tap(KeyCode::Up), "Send(ChangeVolume(5))");
        desk.told(Snapshot { changed: changed::RESULTS, ..listened() });
        desk.letter('/');
        assert_eq!((desk.tap(KeyCode::Down).as_str(), desk.field()), (NOTHING, Some("")));
    }

    #[test]
    fn what_is_typed_in_the_field_is_text() {
        let mut desk = Desk::new(listened());
        for open in [KeyCode::Char('f'), KeyCode::Char('l'), KeyCode::Char('а'), KeyCode::Char('д')] {
            assert_eq!(desk.press(open, KeyModifiers::CONTROL), NOTHING);
            assert_eq!(desk.field(), Some(""), "{open}");
            desk.tap(KeyCode::Esc);
        }
        desk.letter('/');
        // Letters that are keys elsewhere, on both layouts, some of them twice and fast.
        desk.typed("inn xx?/ йцк ДД 夜に");
        assert_eq!(desk.field(), Some("inn xx?/ йцк ДД 夜に"));
        desk.press(KeyCode::Char('W'), KeyModifiers::SHIFT);
        // Asked for again, it keeps what it has.
        desk.press(KeyCode::Char('f'), KeyModifiers::CONTROL);
        assert_eq!(desk.field(), Some("inn xx?/ йцк ДД 夜にW"));
        for (code, left) in [('ц', "inn xx?/ йцк ДД "), ('w', "inn xx?/ йцк "), ('г', "")] {
            desk.press(KeyCode::Char(code), KeyModifiers::CONTROL);
            assert_eq!(desk.field(), Some(left));
        }
        desk.typed("Кно");
        for code in [KeyCode::Home, KeyCode::Right] {
            desk.press(code, KeyModifiers::NONE);
        }
        desk.typed("и");
        desk.tap(KeyCode::Delete);
        desk.tap(KeyCode::End);
        desk.tap(KeyCode::Left);
        desk.tap(KeyCode::Backspace);
        assert_eq!(desk.field(), Some("Ко"));
        for modifiers in [KeyModifiers::ALT, KeyModifiers::CONTROL] {
            desk.press(KeyCode::Char('q'), modifiers);
        }
        assert_eq!(desk.field(), Some("Ко"));
        assert_eq!(desk.press(KeyCode::Char('с'), KeyModifiers::CONTROL), "Quit");
    }

    #[test]
    fn enter_sends_what_is_in_the_field() {
        let mut desk = Desk::new(listened());
        desk.letter('g');
        desk.letter('/');
        desk.typed("  ");
        assert_eq!((desk.tap(KeyCode::Enter).as_str(), desk.field(), desk.page()), (NOTHING, None, Section::Home));
        desk.letter('/');
        desk.typed(" Кино ");
        assert_eq!(desk.tap(KeyCode::Enter), "Send(Submit(\"Кино\"))");
        assert_eq!((desk.field(), desk.page()), (None, Section::Home));
        // The same Enter, still down, plays nothing.
        assert_eq!(desk.acts_at(KeyCode::Enter, &[0]), [0]);
        desk.letter('g');
        desk.letter('/');
        desk.typed("a");
        desk.tap(KeyCode::Enter);
        desk.ms += 500;
        assert_eq!(desk.press(KeyCode::Enter, KeyModifiers::NONE), NOTHING);
        for link in
            ["https://music.youtube.com/playlist?list=PL1", "https://youtu.be/dQw4w9WgXcQ", "drift://play/dQw4w9WgXcQ"]
        {
            desk.letter('g');
            desk.letter('/');
            desk.typed(link);
            assert_eq!(desk.tap(KeyCode::Enter), format!("Send(Submit(\"{link}\"))"));
            assert_eq!((desk.field(), desk.page()), (None, Section::UpNext));
        }
    }

    #[test]
    fn a_paste_is_never_taken_for_keys() {
        let mut desk = Desk::new(listened());
        desk.letter('?');
        desk.state.paste("q\r\nx\n\u{1b}");
        assert_eq!((desk.field(), desk.state.help), (Some("q x "), false));
        desk.press(KeyCode::Home, KeyModifiers::NONE);
        desk.state.paste("https://x?list=1\r");
        assert_eq!(desk.field(), Some("https://x?list=1 q x "));
        desk.press(KeyCode::Char('u'), KeyModifiers::CONTROL);
        desk.state.paste("https://x?list=1\r\n");
        assert_eq!(desk.tap(KeyCode::Enter), "Send(Submit(\"https://x?list=1\"))");
        // Nothing to search for opens nothing.
        desk.state.paste("\r\n\u{7}");
        assert_eq!(desk.field(), None);
    }

    #[test]
    fn the_cursor_follows_the_lyrics_until_it_is_moved() {
        let mut desk = Desk::new(sung(Some(1)));
        desk.letter('w');
        assert_eq!((desk.picked(), desk.state.follows()), ("Line 1", true));
        let sing = |desk: &mut Desk, line| {
            desk.told(Snapshot { changed: changed::LYRICS_LINE, ..sung(line) });
            desk.picked().to_owned()
        };
        // Past the blank line, and far on.
        assert_eq!([sing(&mut desk, Some(2)), sing(&mut desk, Some(40))], ["Line 1", "Line 40"]);
        desk.letter('j');
        assert_eq!((desk.picked(), desk.state.follows()), ("Line 42", false));
        assert_eq!(sing(&mut desk, Some(45)), "Line 42");
        // From its line on it follows again.
        assert_eq!(desk.tap(KeyCode::Enter), "Send(PlayLine(\"a\", 42))");
        assert_eq!((desk.page(), desk.state.follows()), (Section::Lyrics, true));
        assert_eq!([sing(&mut desk, Some(43)), sing(&mut desk, None)], ["Line 43", "Line 0"]);
        // So it does with the next track.
        desk.letter('j');
        desk.told(Snapshot { lyrics: LyricsState::Loading, ..sung(None) });
        assert_eq!(desk.state.cursor, None);
        desk.told(sung(Some(30)));
        assert_eq!((desk.picked(), desk.state.follows()), ("Line 30", true));
        // Without times there is nowhere to play from, nor without lyrics.
        let mut untimed = sung(None);
        if let LyricsState::Found(lyrics) = &mut untimed.lyrics {
            Arc::make_mut(lyrics).starts.clear();
        }
        desk.told(untimed);
        assert_eq!((desk.tap(KeyCode::Enter).as_str(), desk.picked()), (NOTHING, "Line 0"));
        desk.told(Snapshot { lyrics: LyricsState::Missing, ..sung(None) });
        assert_eq!(desk.tap(KeyCode::Enter), NOTHING);
        assert_eq!(desk.letter('w'), LYRICS_OFF);
    }

    #[test]
    fn the_link_and_the_undo_offer_take_each_other_s_place() {
        let shared = |view: Snapshot| Snapshot { current: Track::new(SHARED, "Song", "Artist"), ..view };
        let mut desk = Desk::new(shared(listened()));
        let link = "https://audio-drift.github.io/drift/?v=dQw4w9WgXcQ";
        desk.told(shared(undoable("Paper Boats")));
        assert_eq!(desk.letter('с'), format!("Copy({link:?})"));
        assert_eq!((desk.state.copied(), desk.state.undo()), (Some(link), None));
        assert_eq!(desk.letter('z'), NOTHING);
        // What else the engine says of undoing doesn't take the link away.
        desk.told(Snapshot { undo: None, ..shared(undoable("")) });
        assert_eq!(desk.state.copied(), Some(link));
        desk.told(shared(undoable("Paper Boats")));
        assert!(desk.state.copied().is_none() && desk.state.undo().is_some());
        assert_eq!(desk.letter('z'), "Send(Undo)");
        desk.letter('c');
        assert_eq!(desk.state.next(), Some(desk.now() + Duration::from_secs(8)));
        desk.state.pass(desk.now() + Duration::from_secs(8));
        assert_eq!((desk.state.copied(), desk.state.next()), (None, None));
        // A file has no link.
        desk.told(listened());
        desk.told(Snapshot { changed: changed::CURRENT, ..listened() });
        assert_eq!((desk.letter('c').as_str(), desk.state.copied()), (NOTHING, None));
    }

    #[test]
    fn the_player_s_keys_work_under_the_help() {
        let mut desk = Desk::new(listened());
        desk.letter('?');
        assert!(desk.state.help);
        assert_eq!((desk.letter(' ').as_str(), desk.letter('n').as_str()), ("Send(TogglePause)", "Send(Next)"));
        assert_eq!((desk.tap(KeyCode::Enter).as_str(), desk.letter('j').as_str()), (NOTHING, NOTHING));
        assert_eq!((desk.tap(KeyCode::Up).as_str(), desk.picked()), ("Send(ChangeVolume(5))", "Northern Lights"));
        // Where not all of it is in sight, they scroll it, as far as it goes.
        desk.state.scroll.help_most = 2;
        for (key, at) in [(KeyCode::Down, 1), (KeyCode::Char('j'), 2), (KeyCode::Down, 2), (KeyCode::Char('k'), 1)] {
            assert_eq!((desk.tap(key).as_str(), desk.state.scroll.help), (NOTHING, at));
        }
        desk.letter('?');
        assert!(!desk.state.help);
        for (key, page) in [('g', Section::Home), ('f', Section::Liked), ('w', Section::Lyrics), ('a', Section::Artist)]
        {
            desk.letter('?');
            assert_eq!(desk.state.scroll.help, 0);
            desk.letter(key);
            assert_eq!((desk.state.help, desk.page()), (false, page));
        }
        desk.letter('?');
        desk.letter('/');
        assert_eq!((desk.state.help, desk.field()), (false, Some("")));
    }
}
