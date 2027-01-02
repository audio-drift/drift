//! The app around the window, as `main.cpp` holds it together for the C++
//! one: the engine, Discord, the updater, the language, the theme and the
//! background,
//! and the window itself, which is built when shown and dropped when closed
//! while a track plays, so a radio in the background keeps only the engine.
//! The mini player is a second window: the full one is only hidden while it
//! shows, and both are dropped when either is closed.
//!
//! Everything here runs on Slint's thread. Other threads (the engine's
//! observer, the watchers, a second launch) reach it with [`with_app`]
//! through Slint's event loop.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::Duration;

use drift_core::{Artist, Tile, Track, is_link, is_video_id, share_link, video_link_id};
use drift_radio::backdrop::{self, Frost, Picture};
use drift_radio::discord::Discord;
use drift_radio::engine::{GenreSection as EngineSection, LyricsState, PHOTO, Undo, changed};
use drift_radio::i18n::{self, I18n, arg};
use drift_radio::net::{self, scaled};
use drift_radio::report::{self, Report, redact};
use drift_radio::settings::{Settings, Shared};
use drift_radio::theme::{self, Look};
use drift_radio::themes::{self, Backdrop, Palette, Rgba};
use drift_radio::updater::{self, Offer, Updater};
use drift_radio::{Command, CommandSender, Cover, Handle, Snapshot};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{
    CloseRequestResponse, ComponentHandle, LogicalPosition, LogicalSize, Model, ModelRc, PhysicalPosition,
    SharedString, VecModel, WindowPosition,
};
use winit::dpi::{PhysicalPosition as PixelPosition, PhysicalSize as PixelSize};
use winit::event::WindowEvent as SystemEvent;

use crate::{
    GenreButton, GenreSection, Glass, GlassPlace, HomeSong, LikedRow, LyricsAlign, LyricsLook, LyricsNote, MainWindow,
    MiniWindow, Mute, PosterLine, Section, Shortcuts, Singer, SongRow, Suggestion, Theme, ThemeCard, Tr, UpRow,
    WindowLayout, asked, glass, palette, terminal,
};

/// The sides of the covers' places in `main.slint` that all layouts share: in the player, in the lists and in the
/// mini player.
const PLAYER_COVER: f32 = 52.0;
const ROW_COVER: f32 = 36.0;
const MINI_COVER: f32 = 56.0;

/// The sides of those that differ by layout.
struct Sides {
    /// The track's cover: beside the controls, or on Up next.
    track: f32,
    /// The liked songs' on Home, and an artist's releases'.
    home: f32,
    /// The artists' tiles'.
    artist: f32,
    /// The photo on an artist's card.
    photo: f32,
}

impl Sides {
    fn of(window: &MainWindow) -> Self {
        match window.get_layout() {
            WindowLayout::Classic => Self { track: 144.0, home: ROW_COVER, artist: ROW_COVER, photo: 88.0 },
            // So few pixels that each is seen.
            WindowLayout::Terminal => Self { track: 30.0, home: ROW_COVER, artist: ROW_COVER, photo: 88.0 },
            _ => Self { track: 220.0, home: 48.0, artist: 40.0, photo: 96.0 },
        }
    }
}

/// The window's layout: one of [`LAYOUTS`], or the classic one for anything else.
const LAYOUT: &str = "layout";
const LAYOUTS: [(&str, WindowLayout); 8] = [
    ("classic", WindowLayout::Classic),
    ("spotify-like", WindowLayout::Menu),
    ("quiet", WindowLayout::Quiet),
    ("poster", WindowLayout::Poster),
    ("one-line", WindowLayout::OneLine),
    ("terminal", WindowLayout::Terminal),
    ("palette", WindowLayout::Palette),
    ("glass", WindowLayout::Glass),
];

fn layout(settings: &Settings) -> WindowLayout {
    let name = settings.string(LAYOUT);
    LAYOUTS.iter().find(|(known, _)| *known == name).map_or(WindowLayout::Classic, |(_, layout)| *layout)
}

/// Gives the window its layout, with the font the terminal is written in.
fn put_layout(window: &MainWindow, layout: WindowLayout) {
    if layout == WindowLayout::Terminal && window.get_monospace().is_empty() {
        window.set_monospace(terminal::font());
    }
    window.set_layout(layout);
}

/// The layout shows the track alone, its pages a step away.
fn staged(layout: WindowLayout) -> bool {
    matches!(layout, WindowLayout::Quiet | WindowLayout::Poster | WindowLayout::OneLine)
}

/// How the lyrics look: one of [`LYRICS_LOOKS`], or the list for anything else.
const LYRICS_LOOK: &str = "lyrics";
const LYRICS_LOOKS: [(&str, LyricsLook); 6] = [
    ("list", LyricsLook::List),
    ("focus", LyricsLook::Focus),
    ("cover", LyricsLook::Cover),
    ("poster", LyricsLook::Poster),
    ("calm", LyricsLook::Calm),
    ("wall", LyricsLook::Wall),
];

/// The side of the cover beside the lyrics, and of the one under a line of them, which has the whole page.
const LYRICS_COVER: f32 = 260.0;
const LYRICS_POSTER: u32 = 960;

fn lyrics_look(settings: &Settings) -> LyricsLook {
    let name = settings.string(LYRICS_LOOK);
    LYRICS_LOOKS.iter().find(|(known, _)| *known == name).map_or(LyricsLook::List, |(_, look)| *look)
}

/// The most lines the poster has.
const POSTER_LINES: usize = 4;
/// How much the one line offers.
const SUGGESTIONS: usize = 5;

/// The theme's id.
const THEME: &str = "theme";
/// "theme" (the theme's own background), "none", "cover" or "image".
const BACKGROUND: &str = "background";
const BACKGROUND_IMAGE: &str = "background/image";
/// Set once the user moves the slider; until then the theme's.
const BACKGROUND_BLUR: &str = "background/blur";
const BACKGROUND_DIM: &str = "background/dim";
const MACOS: bool = cfg!(target_os = "macos");
/// Where the mini player was last, in physical pixels, or in points on macOS ([`side_by_side`]).
const MINI_X: &str = "mini/x";
const MINI_Y: &str = "mini/y";
/// The mini player's size in `main.slint`, and how far from the bottom right corner it first opens: clear of a taskbar.
const MINI_SIZE: (f64, f64) = (360.0, 100.0);
const MINI_MARGIN: (f64, f64) = (24.0, 72.0);
/// The full window's smallest size in `main.slint`.
const FULL_MIN_SIZE: (f64, f64) = (600.0, 440.0);
/// A longer title is cut to this many letters in the undo bar, so what happened to the song still fits.
const TITLE_IN_UNDO: usize = 40;

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Runs `work` with the app, if it is still there.
pub fn with_app(work: impl FnOnce(&Rc<App>)) {
    if let Some(app) = APP.with_borrow(Clone::clone) {
        work(&app);
    }
}

/// Runs `work` with the app on Slint's thread, from any thread.
pub fn post(work: impl FnOnce(&Rc<App>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(work));
}

/// Makes `app` the one [`with_app`] finds.
pub fn install(app: Rc<App>) {
    APP.set(Some(app));
}

/// Takes the app back out, to drop it at exit.
pub fn uninstall() -> Option<Rc<App>> {
    APP.take()
}

/// Something else that follows the radio on Slint's thread, the tray.
pub type Follower = Box<dyn Fn(&App, &Snapshot)>;

/// Answers the callbacks the full window and the mini player both have; Slint gives the two no common type.
macro_rules! wire_player {
    ($app:expr, $window:expr) => {{
        let (app, window) = ($app, $window);
        app.wire_tr(&window.global::<Tr>());
        window.on_latin(|text| latin(&text));

        let send = |make: fn() -> Command| {
            let engine = app.sender();
            move || engine.send(make())
        };
        window.on_toggle_pause(send(|| Command::TogglePause));
        window.on_next(send(|| Command::Next));
        window.on_previous(send(|| Command::Previous));
        window.on_dislike(send(|| Command::Dislike));
        window.on_undo(send(|| Command::Undo));
        window.on_toggle_like(send(|| Command::ToggleLike));

        let send_with = |make: fn(i64) -> Command| {
            let engine = app.sender();
            move |value: i32| engine.send(make(value.into()))
        };
        window.on_seek(send_with(Command::Seek));
        window.on_seek_to(send_with(Command::SeekTo));
        window.on_change_volume(send_with(Command::ChangeVolume));
        window.on_set_volume(send_with(Command::SetVolume));

        let send_on = |make: fn(bool) -> Command| {
            let engine = app.sender();
            move |on: bool| engine.send(make(on))
        };
        window.on_set_normalize(send_on(Command::SetNormalize));
        window.on_set_repeat(send_on(Command::SetRepeat));

        window.on_quit(|| {
            let _ = slint::quit_event_loop();
        });
        let app = Rc::downgrade(app);
        window.window().on_close_requested(move || match app.upgrade() {
            Some(app) => app.closed(),
            None => CloseRequestResponse::HideWindow,
        });
    }};
}

/// Shows what can be taken back, as `$text` says it, for eight seconds from now, or that nothing can.
macro_rules! show_undo {
    ($window:expr, $view:expr, $text:expr) => {
        if let Some(undo) = &$view.undo {
            $window.set_undo_text($text(&$window.global::<Tr>(), undo));
            $window.invoke_show_undo();
        } else {
            $window.invoke_hide_undo();
        }
    };
}

/// The app.
pub struct App {
    // Fields drop in this order: the window before the engine, which saves the position and ends mpv.
    window: RefCell<Option<MainWindow>>,
    mini: RefCell<Option<MiniWindow>>,
    /// The mini player is the one to show.
    small: Cell<bool>,
    /// Where the mini player is, or was last; [`App::keep_place`] puts it in the settings.
    spot: Cell<Option<(i32, i32)>>,
    /// The tab the full window showed as it was dropped, and which of the search's two, for the next one.
    tab: Cell<(Section, i32)>,
    /// How the full window was as it was hidden, until that is put back.
    full_was: Cell<Option<FullWas>>,
    pub engine: Handle,
    pub i18n: I18n,
    discord: Discord,
    updater: Updater,
    revision: Cell<i32>,
    look: Cell<Look>,
    settings: Shared,
    /// Drift's themes and the user's.
    themes: RefCell<Vec<themes::Theme>>,
    /// The background the window shows or is getting ready, and a count that
    /// leaves a picture finished after another was asked for unshown.
    backdrop: RefCell<Option<(Backdrop, u32)>>,
    backdrop_generation: Cell<u64>,
    /// The background picture as the Glass layout's panels show it.
    frost: Rc<RefCell<Option<Frost>>>,
    /// The palette's lists, and the theme it shows instead of the one in use while the cursor is on it there.
    palette: Rc<RefCell<palette::State>>,
    looked_at: RefCell<Option<String>>,
    offer: RefCell<Offer>,
    followers: RefCell<Vec<Follower>>,
    /// What the last run's panic left, until it is reported or dismissed.
    crash: RefCell<Option<String>>,
    /// A report is being put together, so a second press doesn't open a second tab.
    reporting: Arc<AtomicBool>,
    /// How often Home opened: the demo's engine does nothing for it that a test could see.
    #[cfg(test)]
    homes: Cell<u32>,
}

impl App {
    pub fn new(engine: Handle, i18n: I18n, discord: Discord, updater: Updater, settings: Shared) -> Self {
        // The first window of a run opens on Home, or on the track alone where the layout has that.
        let first = if staged(layout(&settings.lock())) { Section::Track } else { Section::Home };
        Self {
            window: RefCell::default(),
            mini: RefCell::default(),
            small: Cell::new(false),
            spot: Cell::default(),
            tab: Cell::new((first, 0)),
            full_was: Cell::default(),
            engine,
            i18n,
            discord,
            updater,
            revision: Cell::new(0),
            look: Cell::new(Look { accent: theme::accent(), radius: theme::default_radius() }),
            settings,
            themes: RefCell::new(themes::list(themes::themes_dir().as_deref())),
            backdrop: RefCell::default(),
            backdrop_generation: Cell::new(0),
            frost: Rc::default(),
            palette: Rc::default(),
            looked_at: RefCell::default(),
            offer: RefCell::default(),
            followers: RefCell::default(),
            crash: RefCell::default(),
            reporting: Arc::default(),
            #[cfg(test)]
            homes: Cell::default(),
        }
    }

    pub fn sender(&self) -> CommandSender {
        self.engine.sender()
    }

    /// Adds something that hears each snapshot after the windows.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn follow(&self, follower: Follower) {
        follower(self, &self.engine.snapshot());
        self.followers.borrow_mut().push(follower);
    }

    /// The full window, if it is built; hidden while the mini player shows.
    pub fn window(&self) -> Option<MainWindow> {
        self.window.borrow().as_ref().map(ComponentHandle::clone_strong)
    }

    /// The mini player, if it is built.
    fn mini(&self) -> Option<MiniWindow> {
        self.mini.borrow().as_ref().map(ComponentHandle::clone_strong)
    }

    /// Hears a snapshot of the engine.
    pub fn apply(&self, view: &Snapshot) {
        if let Some(window) = self.window() {
            self.copy(&window, view, false);
            if view.changed(changed::COVER) && self.backdrop().0 == Backdrop::Cover {
                self.refresh_backdrop(true);
            }
        }
        if let Some(mini) = self.mini() {
            copy_mini(&mini, view, false);
        }
        self.tell_followers(view);
    }

    /// Copies what changed in a snapshot into the full window, `all` for everything.
    fn copy(&self, window: &MainWindow, view: &Snapshot, all: bool) {
        copy(window, view, all);
        self.palette.borrow_mut().refresh(window, view, all);
    }

    fn tell_followers(&self, view: &Snapshot) {
        for follower in self.followers.borrow().iter() {
            follower(self, view);
        }
    }

    /// Shows the window, or the mini player if that had its place, building it if it was closed.
    pub fn show(self: &Rc<Self>) {
        if self.small.get() {
            self.show_mini();
        } else {
            let was_there = self.window().is_some();
            self.show_full();
            if !was_there {
                self.ask_for_home();
            }
        }
    }

    fn show_full(self: &Rc<Self>) {
        if let Some(window) = self.window() {
            let _ = window.show();
            raise(&window);
            return;
        }
        let window = match MainWindow::new() {
            Ok(window) => window,
            Err(e) => return no_window(&e),
        };
        self.wire(&window);
        self.engine.send(Command::RowCovers(true));
        // The window before may have closed with the lyrics open. This one says so if it opens on them.
        self.engine.send(Command::ShowLyrics(false));
        let view = self.engine.snapshot();
        put_layout(&window, self.layout());
        window.set_lyrics_look(lyrics_look(&self.settings.lock()));
        // The classic layout has no button for the playlist played last, but its link.
        if self.classic() {
            window.set_field_text(view.playlist_url.as_str().into());
        }
        window.set_windows(cfg!(windows));
        window.set_version(crate::VERSION.into());
        window.set_drops(!cfg!(target_os = "linux"));
        window.set_discord(self.discord.enabled());
        window.set_crashed(self.crash.borrow().is_some());
        set_offer(&window, &self.offer.borrow());
        self.palette.borrow_mut().reset();
        self.paint(&window);
        self.copy(&window, &view, true);
        let last = self.tab.get();
        let (mut section, tab) = tab_to_reopen(last, &view);
        // Its page is gone, and the track alone is where the layout rests.
        if section != last.0 && section == Section::UpNext && staged(self.layout()) {
            section = Section::Track;
        }
        window.set_section(section);
        window.set_tab(tab);
        terminal::list(&window, &view);
        let _ = window.show();
        window.invoke_focus_content();
        *self.window.borrow_mut() = Some(window);
        self.refresh_backdrop(true);
    }

    fn show_mini(self: &Rc<Self>) {
        if let Some(mini) = self.mini() {
            let _ = mini.show();
            raise(&mini);
            return;
        }
        let mini = match MiniWindow::new() {
            Ok(mini) => mini,
            Err(e) => return no_window(&e),
        };
        self.wire_mini(&mini);
        self.fill_theme(&mini.global::<Theme>());
        let view = self.engine.snapshot();
        copy_mini(&mini, &view, true);
        // What M brings back, and what can be taken back, go on from the full window.
        if let Some(full) = self.window() {
            mini.global::<Mute>().set_unmuted_volume(full.global::<Mute>().get_unmuted_volume());
            if full.get_undoing() {
                show_undo!(mini, view, undo_text_in_mini);
            }
        }
        // The system makes the mini player's own window later, so until then only the full one knows the screens.
        let screens = self.window().and_then(|full| full.window().with_winit_window(monitors)).unwrap_or_default();
        self.put_in_place(&mini, &screens);
        let _ = mini.show();
        mini.invoke_focus_content();
        *self.mini.borrow_mut() = Some(mini.clone_strong());
        self.once_made(&mini, Self::mini_made);
    }

    /// The system has made the mini player's window, so the full one can go. Sooner, Drift would have no window
    /// for a moment, and another app would get the keyboard. Nothing if the swap was taken back meanwhile.
    fn mini_made(self: &Rc<Self>, mini: &MiniWindow) {
        if !self.small.get() {
            return;
        }
        self.put_in_place(mini, &mini.window().with_winit_window(monitors).unwrap_or_default());
        if let Some(full) = self.window() {
            // Swapped there and back too quickly to be put back, it is still to be as it was before that.
            let was = self.full_was.get().or_else(|| FullWas::of(full.window()));
            self.full_was.set(was);
            let _ = full.hide();
            self.engine.send(Command::RowCovers(false));
            mini.global::<Shortcuts>().invoke_window_came_up();
        }
        raise(mini);
    }

    /// Moves the mini player to where [`place`] wants it, unless it is there. X11's window manager may place it only
    /// after that is asked, so there it is always told.
    fn put_in_place(&self, mini: &MiniWindow, monitors: &[Monitor]) {
        let window = mini.window();
        let wanted = place(saved_place(&self.settings.lock()), monitors);
        if let Some(at) = wanted
            && (cfg!(target_os = "linux") || wanted != window.with_winit_window(spot).flatten())
        {
            window.set_position(window_position(at, MACOS));
        }
    }

    /// Saves where the mini player is for the next time, if it moved. Not on each move, as it writes the whole file.
    pub fn keep_place(&self) {
        let Some((x, y)) = self.spot.get() else { return };
        let mut settings = self.settings.lock();
        if saved_place(&settings) != Some((x, y)) {
            settings.update(vec![(MINI_X, x.into()), (MINI_Y, y.into())], &[]);
        }
    }

    /// Runs `then` once the system has made its window for `window`, which it does as the event loop comes round,
    /// or on Wayland each time it is shown; at once if it is there. Not if it was hidden or dropped meanwhile.
    fn once_made<W: ComponentHandle + 'static>(self: &Rc<Self>, window: &W, then: fn(&Rc<Self>, &W)) {
        if window.window().has_winit_window() {
            return then(self, window);
        }
        let weak = window.as_weak();
        // Only a weak handle waits: the window keeps this wait, so a strong one would keep them both for good.
        // The system's window is let go of at once too, or hiding wouldn't end it on Wayland.
        let made = std::future::poll_fn(move |context| {
            let Some(window) = weak.upgrade() else { return Poll::Ready(None) };
            let made = pin!(window.window().winit_window()).poll(context).is_ready();
            if made { Poll::Ready(Some(window)) } else { Poll::Pending }
        });
        let waits = slint::spawn_local(async move {
            if let Some(window) = made.await
                && window.window().is_visible()
            {
                with_app(|app| then(app, &window));
            }
        });
        // No event loop to wait for, in the tests.
        if waits.is_err() {
            then(self, window);
        }
    }

    /// The full window shows again, in a window of the system's: what changed while it was hidden is put back, and
    /// the mini player can go. Nothing if the swap was taken back meanwhile.
    fn full_made(self: &Rc<Self>, full: &MainWindow) {
        if self.small.get() {
            return;
        }
        let was = self.full_was.take();
        let window = full.window();
        if cfg!(target_os = "linux") {
            // Wayland ends the system's window as it is hidden, and Slint gives the new one its first size
            // and no smallest one.
            let (width, height) = FULL_MIN_SIZE;
            let smallest = winit::dpi::LogicalSize::new(width, height);
            window.with_winit_window(|w| w.set_min_inner_size(Some(smallest)));
            if let Some(was) = was
                && !was.maximized
                && was.size != logical_size(window)
            {
                window.set_size(was.size);
            }
        }
        if let Some(was) = was {
            was.put_back(window);
        }
        raise(full);
        // A window that shows keeps itself.
        if let Some(mini) = self.mini.take() {
            let _ = mini.hide();
        }
        full.global::<Shortcuts>().invoke_window_came_up();
    }

    /// The mini player takes the full window's place, which keeps its tab, search and scroll while hidden.
    fn shrink(self: &Rc<Self>) {
        if self.window().is_none() || self.small.replace(true) {
            return;
        }
        // Still there if the full window was on its way.
        let kept = self.mini();
        self.show_mini();
        if let Some(mini) = kept {
            self.once_made(&mini, Self::mini_made);
        } else if self.mini().is_none() {
            self.small.set(false);
        }
    }

    /// The full window comes back, and opens what `key` does there (see `open-from-mini`).
    fn expand(self: &Rc<Self>, key: &str) {
        if !self.small.replace(false) {
            return;
        }
        // Hidden, or still there as the mini player was on its way.
        let was_kept = self.window().is_some();
        self.show_full();
        let Some(full) = self.window() else {
            self.small.set(true);
            return;
        };
        full.invoke_open_from_mini(key.into());
        if let Some(mini) = self.mini() {
            full.global::<Mute>().set_unmuted_volume(mini.global::<Mute>().get_unmuted_volume());
            // Its own offer ran on while it was hidden, and may have run out.
            if mini.get_undoing() && !full.get_undoing() {
                show_undo!(full, self.engine.snapshot(), undo_text);
            }
        }
        self.keep_place();
        self.once_made(&full, Self::full_made);
        // One just built has asked for both.
        if was_kept {
            self.engine.send(Command::RowCovers(true));
            self.refresh_backdrop(true);
        }
        // G has just opened Home, which asks by itself.
        if key != "g" {
            self.ask_for_home();
        }
    }

    /// The full window has come up: if that is on Home, Home opens.
    fn ask_for_home(&self) {
        // The palette offers the moods and genres from its first list.
        let palette = self.layout() == WindowLayout::Palette;
        if self.window().is_some_and(|window| palette || window.get_section() == Section::Home) {
            self.open_home();
        }
    }

    /// Home shows: what it lacks is fetched.
    fn open_home(&self) {
        self.engine.send(Command::OpenHome);
        #[cfg(test)]
        self.homes.set(self.homes.get() + 1);
    }

    /// Closes the window that shows, as its button does.
    pub fn close(&self) {
        self.with_shown(|window| window.dispatch_event(slint::platform::WindowEvent::CloseRequested));
    }

    /// Runs `work` with the window that shows, the full one or the mini player.
    fn with_shown(&self, work: impl FnOnce(&slint::Window)) {
        if self.small.get() {
            if let Some(mini) = self.mini() {
                work(mini.window());
            }
        } else if let Some(window) = self.window() {
            work(window.window());
        }
    }

    /// The window was closed, whichever shows: with a track the radio goes on without it.
    fn closed(self: &Rc<Self>) -> CloseRequestResponse {
        self.keep_place();
        if self.engine.snapshot().current.id.is_empty() {
            let _ = slint::quit_event_loop();
            return CloseRequestResponse::HideWindow;
        }
        if cfg!(target_os = "macos") {
            // A click on the Dock icon brings a minimized window back; a closed one it can't.
            self.with_shown(|window| window.set_minimized(true));
            return CloseRequestResponse::KeepWindowShown;
        }
        // Not from inside the window's own callback.
        slint::Timer::single_shot(Duration::ZERO, || {
            with_app(|app| {
                // A window that shows keeps itself, so each is hidden first.
                if let Some(window) = app.window.take() {
                    app.tab.set((window.get_section(), window.get_tab()));
                    let _ = window.hide();
                }
                if let Some(mini) = app.mini.take() {
                    let _ = mini.hide();
                }
                app.full_was.take();
                app.engine.send(Command::RowCovers(false));
                app.backdrop.take();
                app.frost.take();
            });
            trim();
        });
        CloseRequestResponse::HideWindow
    }

    /// Omarchy's language changed, or may have.
    pub fn language_changed(&self) {
        if self.i18n.set_language(&i18n::current_language()) {
            self.revision.set(self.revision.get() + 1);
            if let Some(window) = self.window() {
                window.global::<Tr>().set_revision(self.revision.get());
                terminal::list(&window, &self.engine.snapshot());
                self.palette.borrow_mut().again(&window, &self.engine.snapshot());
            }
            if let Some(mini) = self.mini() {
                mini.global::<Tr>().set_revision(self.revision.get());
            }
            self.engine.send(Command::SetLanguage(self.i18n.language()));
            self.tell_followers(&self.engine.snapshot());
        }
    }

    /// The system's accent or rounding changed, or may have.
    pub fn set_look(&self, look: Look) {
        if look != self.look.replace(look) {
            self.paint_windows();
        }
    }

    /// The theme in use.
    fn theme(&self) -> (String, Palette) {
        let id = self.looked_at.borrow().clone().unwrap_or_else(|| self.settings.lock().string(THEME));
        let themes = self.themes.borrow();
        themes::find(&themes, &id)
            .map_or_else(|| (themes::DEFAULT.to_owned(), Palette::default()), |t| (t.id.clone(), t.palette.clone()))
    }

    /// The background in use, its blur and its dimming in percent: the theme's unless the user chose.
    fn backdrop(&self) -> (Backdrop, u32, u32) {
        let (_, palette) = self.theme();
        let glass = self.layout() == WindowLayout::Glass;
        let settings = self.settings.lock();
        let backdrop = match settings.string(BACKGROUND).as_str() {
            "none" => Backdrop::None,
            "cover" => Backdrop::Cover,
            "image" => match settings.string(BACKGROUND_IMAGE) {
                path if path.is_empty() => Backdrop::None,
                path => Backdrop::Image(PathBuf::from(path)),
            },
            // Glass needs something behind it.
            _ if palette.backdrop == Backdrop::None && glass => Backdrop::Cover,
            _ => palette.backdrop,
        };
        let percent = |key: &str, max: i64, theirs: u32| {
            if settings.contains(key) { u32::try_from(settings.int(key, 0).clamp(0, max)).unwrap_or(0) } else { theirs }
        };
        (backdrop, percent(BACKGROUND_BLUR, 100, palette.blur), percent(BACKGROUND_DIM, 100, palette.dim))
    }

    /// The theme's accent, or the system's; a light system accent darkened in a light theme, to read as text.
    fn accent(&self, palette: &Palette) -> Rgba {
        let [r, g, b] = self.look.get().accent;
        let darker = |v: u8| (f32::from(v) * 0.7) as u8;
        palette.accent.unwrap_or(if palette.light && theme::is_light([r, g, b]) {
            [darker(r), darker(g), darker(b), 0xff]
        } else {
            [r, g, b, 0xff]
        })
    }

    /// Puts the theme in the windows there are.
    fn paint_windows(&self) {
        if let Some(window) = self.window() {
            self.paint(&window);
        }
        if let Some(mini) = self.mini() {
            self.fill_theme(&mini.global::<Theme>());
        }
    }

    /// Puts the theme's colours and the system's look in a window.
    fn fill_theme(&self, theme: &Theme<'_>) {
        let (_, palette) = self.theme();
        let look = self.look.get();
        theme.set_background(color(palette.background));
        theme.set_card(color(palette.surface));
        theme.set_control(color(palette.control));
        theme.set_tip(color(palette.control));
        theme.set_control_hover(color(palette.control_hover));
        theme.set_text(color(palette.text));
        theme.set_text_muted(color(palette.text_muted.unwrap_or(themes::fade(palette.text, 0.65))));
        theme.set_text_faint(color(palette.text_faint.unwrap_or(themes::fade(palette.text, 0.5))));
        theme.set_input(color(palette.input.unwrap_or(themes::fade(palette.text, 0.06))));
        theme.set_border(color(palette.border.unwrap_or(themes::fade(palette.text, 0.08))));
        theme.set_track(color(palette.track.unwrap_or(themes::fade(palette.text, 0.12))));
        theme.set_error(color(palette.error));
        let accent = self.accent(&palette);
        theme.set_accent(color(accent));
        let [r, g, b, _] = accent;
        let foreground = if theme::is_light([r, g, b]) { [0, 0, 0, 0xff] } else { [0xff; 4] };
        let accent_text = palette.accent_text.unwrap_or(foreground);
        theme.set_accent_foreground(color(accent_text));
        theme.set_selection(color(palette.selection.unwrap_or(accent)));
        theme.set_selection_text(color(palette.selection_text.unwrap_or(accent_text)));
        theme.set_progress(color(palette.progress.unwrap_or(accent)));
        theme.set_volume_fill(color(palette.progress.unwrap_or(themes::fade(palette.text, 0.8))));
        theme.set_volume_knob(color(palette.progress.unwrap_or(palette.text)));
        theme.set_like(color(palette.like.unwrap_or(accent)));
        let lyrics = &palette.lyrics;
        theme.set_lyrics_current(color(lyrics.current.unwrap_or(palette.text)));
        theme.set_lyrics_lit(color(lyrics.current.unwrap_or(accent)));
        theme.set_lyrics_past(lyrics.past.map_or_else(|| theme.get_text_faint(), color));
        theme.set_lyrics_next(lyrics.next.map_or_else(|| theme.get_text_muted(), color));
        theme.set_lyrics_size(lyrics.size.unwrap_or(0) as f32);
        theme.set_lyrics_weight(lyrics.weight.and_then(|weight| i32::try_from(weight).ok()).unwrap_or(0));
        theme.set_lyrics_gap(lyrics.gap.map_or(-1.0, |gap| gap as f32));
        theme.set_lyrics_align(match lyrics.centered {
            None => LyricsAlign::Auto,
            Some(false) => LyricsAlign::Left,
            Some(true) => LyricsAlign::Center,
        });
        // The corners of the classic layout and the terminal are only rounded where the system says so.
        let square = matches!(self.layout(), WindowLayout::Classic | WindowLayout::Terminal);
        let radius = if square && !theme::has_rounding() { 0 } else { look.radius };
        theme.set_radius(palette.radius.unwrap_or(radius) as f32);
        theme.set_light(palette.light);
    }

    /// Puts the theme, the system's look and the background's settings in the full window.
    fn paint(&self, window: &MainWindow) {
        let theme = window.global::<Theme>();
        self.fill_theme(&theme);
        if self.layout() == WindowLayout::Glass {
            // The picture shows through what lies on the page too.
            let palette = self.theme().1;
            let text = palette.text;
            theme.set_card(color(themes::fade(text, 0.07)));
            theme.set_control(color(themes::fade(text, 0.12)));
            theme.set_control_hover(color(themes::fade(text, 0.18)));
            // Round as its panels are, unless the theme or the system says otherwise.
            if palette.radius.is_none() && self.look.get().radius > 0 {
                theme.set_radius(self.look.get().radius.max(12) as f32);
            }
        }

        let cards: Vec<ThemeCard> = self
            .themes
            .borrow()
            .iter()
            .map(|t| ThemeCard {
                id: t.id.as_str().into(),
                name: t.name.as_str().into(),
                background: color(t.palette.background),
                surface: color(t.palette.surface),
                accent: color(self.accent(&t.palette)),
                text: color(t.palette.text),
                text_muted: color(t.palette.text_muted.unwrap_or(themes::fade(t.palette.text, 0.65))),
            })
            .collect();
        window.set_themes(model(cards));
        window.set_current_theme(self.theme().0.into());

        let (backdrop, blur, dim) = self.backdrop();
        let mode = self.settings.lock().string(BACKGROUND);
        let mode = if matches!(mode.as_str(), "none" | "cover" | "image") { mode } else { "theme".to_owned() };
        window.set_background_mode(mode.into());
        let file = match &backdrop {
            Backdrop::Image(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            _ => String::new(),
        };
        window.set_background_file(file.into());
        window.set_background_blur(i32::try_from(blur).unwrap_or(0));
        window.set_background_dim(i32::try_from(dim).unwrap_or(0));
        theme.set_backdrop_dim(dim as f32 / 100.0);
    }

    /// Gets the background picture ready, on a thread, if it changed or `again`; not while the full window is hidden.
    fn refresh_backdrop(&self, again: bool) {
        if self.small.get() {
            return;
        }
        let Some(window) = self.window() else { return };
        let (backdrop, blur, _) = self.backdrop();
        let wanted = Some((backdrop.clone(), blur));
        if !again && *self.backdrop.borrow() == wanted {
            return;
        }
        *self.backdrop.borrow_mut() = wanted;
        let generation = self.backdrop_generation.get() + 1;
        self.backdrop_generation.set(generation);
        window.set_background_error(SharedString::new());
        let work: Box<dyn FnOnce() -> Result<Picture, String> + Send> = match backdrop {
            Backdrop::None => {
                self.clear_backdrop(&window);
                return;
            }
            Backdrop::Cover => match self.engine.snapshot().cover.clone() {
                Some((_, cover)) => {
                    Box::new(move || backdrop::from_cover(&cover, blur).ok_or_else(|| "a broken cover".to_owned()))
                }
                None => {
                    self.clear_backdrop(&window);
                    return;
                }
            },
            Backdrop::Image(path) => Box::new(move || {
                backdrop::load(&path, blur).map_err(|e| {
                    drift_radio::log::note("theme", &format!("{}: {e}", path.display()));
                    e
                })
            }),
        };
        std::thread::spawn(move || {
            let picture = work().map(|picture| (backdrop::frost(&picture), picture));
            post(move |app| app.show_backdrop(generation, picture));
        });
    }

    fn show_backdrop(&self, generation: u64, picture: Result<(Option<Frost>, Picture), String>) {
        if generation != self.backdrop_generation.get() {
            return;
        }
        let Some(window) = self.window() else { return };
        match picture {
            Ok((frost, picture)) => {
                self.set_frost(&window, frost);
                let theme = window.global::<Theme>();
                theme.set_backdrop(image(&picture.rgba, picture.width, picture.height));
                theme.set_has_backdrop(true);
            }
            Err(e) => {
                self.clear_backdrop(&window);
                window.set_background_error(arg(&self.i18n.tr("Can't open the picture: %1"), &[&e]).into());
            }
        }
    }

    fn clear_backdrop(&self, window: &MainWindow) {
        self.set_frost(window, None);
        let theme = window.global::<Theme>();
        theme.set_has_backdrop(false);
        theme.set_backdrop(slint::Image::default());
    }

    /// What the panels of glass are made of from now on.
    fn set_frost(&self, window: &MainWindow, frost: Option<Frost>) {
        *self.frost.borrow_mut() = frost;
        let glass = window.global::<Glass>();
        glass.set_revision(glass.get_revision().wrapping_add(1));
    }

    fn layout(&self) -> WindowLayout {
        layout(&self.settings.lock())
    }

    fn classic(&self) -> bool {
        self.layout() == WindowLayout::Classic
    }

    /// The layout picked in Settings: the window changes at once, on the page it shows, or on the track alone.
    fn set_layout(&self, layout: WindowLayout) {
        if layout == self.layout() {
            return;
        }
        let palette = self.layout() == WindowLayout::Palette;
        self.palette.borrow_mut().reset();
        let name = LAYOUTS.iter().find(|(_, known)| *known == layout).map_or("classic", |(name, _)| *name);
        self.settings.lock().set(LAYOUT, name);
        if let Some(window) = self.window() {
            put_layout(&window, layout);
            if staged(layout) {
                window.set_section(Section::Track);
            } else if window.get_section() == Section::Track {
                window.set_section(Section::UpNext);
            }
            let view = self.engine.snapshot();
            let (field, link) = (window.get_field_text(), view.playlist_url.as_str());
            // The card may have gone while the palette, which has no pages, was there.
            if window.get_section() == Section::Artist && view.artist.is_none() {
                window.set_section(Section::UpNext);
            }
            // The last playlist's link is in the classic layout's field, and behind a button on the others' Home.
            let classic = layout == WindowLayout::Classic;
            if classic && field.is_empty() {
                window.set_field_text(link.into());
            } else if !classic && field == link {
                window.set_field_text(SharedString::new());
            }
            // What was typed was for the palette's list, and the palette starts with nothing.
            if palette || layout == WindowLayout::Palette {
                window.set_field_text(if classic { link.into() } else { SharedString::new() });
            }
            // The covers have other sizes there.
            self.copy(&window, &view, true);
            if layout == WindowLayout::Palette {
                self.open_home();
            }
        }
        // The theme's background is another one in the Glass layout.
        self.repaint();
    }

    /// The lyrics' look picked in Settings.
    fn set_lyrics_look(&self, look: LyricsLook) {
        let name = LYRICS_LOOKS.iter().find(|(_, known)| *known == look).map_or("list", |(name, _)| *name);
        self.settings.lock().set(LYRICS_LOOK, name);
        if let Some(window) = self.window() {
            window.set_lyrics_look(look);
            let view = self.engine.snapshot();
            copy_lyrics_cover(&window, &view);
            copy_verse(&window, &view);
        }
    }

    /// The theme picked in Settings.
    fn pick_theme(&self, id: &str) {
        self.settings.lock().set(THEME, id);
        self.repaint();
    }

    /// "theme", "none", "cover" or "image" (the picture chosen last).
    fn set_background(&self, mode: &str) {
        let has_image = !self.settings.lock().string(BACKGROUND_IMAGE).is_empty();
        if mode == "image" && !has_image {
            self.choose_image();
            return;
        }
        self.settings.lock().set(BACKGROUND, mode);
        self.repaint();
    }

    /// A picture from disk becomes the background.
    fn set_image(&self, path: &Path) {
        self.settings.lock().update(
            vec![(BACKGROUND, "image".into()), (BACKGROUND_IMAGE, path.to_string_lossy().into_owned().into())],
            &[],
        );
        self.repaint();
        self.refresh_backdrop(true);
    }

    /// The system's file dialog, for a picture.
    fn choose_image(&self) {
        let start = {
            let settings = self.settings.lock();
            let last = PathBuf::from(settings.string(BACKGROUND_IMAGE));
            last.parent().filter(|dir| dir.is_dir()).map(Path::to_path_buf)
        };
        let title = self.i18n.tr("Pick a background picture");
        let mut dialog =
            rfd::AsyncFileDialog::new().set_title(title).add_filter(self.i18n.tr("Pictures"), backdrop::EXTENSIONS);
        if let Some(start) = start {
            dialog = dialog.set_directory(start);
        }
        let picked = dialog.pick_file();
        let _ = slint::spawn_local(async move {
            if let Some(file) = picked.await {
                let path = file.path().to_path_buf();
                with_app(|app| app.set_image(&path));
            }
        });
    }

    fn set_blur(&self, blur: i32) {
        self.settings.lock().set(BACKGROUND_BLUR, blur.clamp(0, 100));
        self.repaint();
    }

    fn set_dim(&self, dim: i32) {
        self.settings.lock().set(BACKGROUND_DIM, dim.clamp(0, 100));
        self.repaint();
    }

    /// The themes folder in the file manager, with an example theme in it the first time.
    fn open_themes_folder(&self) {
        let Some(dir) = themes::themes_dir() else { return };
        if let Err(e) = themes::ensure_dir(&dir) {
            drift_radio::log::note("theme", &format!("{}: {e}", dir.display()));
        }
        themes::open_folder(&dir);
        self.reload_themes();
    }

    /// The themes folder changed, or may have.
    pub fn reload_themes(&self) {
        let themes = themes::list(themes::themes_dir().as_deref());
        if *self.themes.borrow() != themes {
            *self.themes.borrow_mut() = themes;
            self.repaint();
        }
    }

    /// The theme or the background changed: the window shows it.
    fn repaint(&self) {
        self.paint_windows();
        self.refresh_backdrop(false);
    }

    /// The accent now, keeping the rounding.
    pub fn accent_changed(&self) {
        let look = Look { accent: theme::accent(), ..self.look.get() };
        self.set_look(look);
    }

    /// The updater has something new to say.
    pub fn set_offer(&self, offer: Offer) {
        if let Some(window) = self.window() {
            set_offer(&window, &offer);
        }
        *self.offer.borrow_mut() = offer;
        self.tell_followers(&self.engine.snapshot());
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn offer(&self) -> Offer {
        self.offer.borrow().clone()
    }

    /// The update button, in the window or the tray.
    pub fn install_update(&self) {
        if self.updater.install() {
            let _ = slint::quit_event_loop();
        }
    }

    /// The crash the last run left, for the window to offer reporting.
    pub fn set_crash(&self, crash: Option<String>) {
        if let Some(window) = self.window() {
            window.set_crashed(crash.is_some());
        }
        *self.crash.borrow_mut() = crash;
    }

    /// "Report a bug", from the window or the tray: a GitHub issue, filled in,
    /// opened in the browser for the user to read and send. A crash goes into
    /// one report only.
    pub fn report_bug(&self) {
        if self.reporting.swap(true, Ordering::Relaxed) {
            return;
        }
        let view = self.engine.snapshot();
        let home = report::home();
        let crash = self.crash.take().map(|crash| redact(&crash, home.as_deref()));
        self.set_crash(None);
        let mut report = Report {
            version: crate::VERSION.to_owned(),
            language: self.i18n.language(),
            track: report::track(&view),
            mode: report::mode(&view),
            error: view.error.clone(),
            crash,
            log_path: drift_radio::log::path()
                .map(|p| redact(&p.display().to_string(), home.as_deref()))
                .unwrap_or_default(),
            ..Report::default()
        };
        let intro = self.i18n.tr("Describe what happened and what you expected instead:");
        let reporting = Arc::clone(&self.reporting);
        // The tools' versions take a moment; the window goes on meanwhile.
        std::thread::spawn(move || {
            let environment = report::environment();
            report.os = environment.os;
            report.mpv = environment.mpv;
            report.ytdlp = environment.ytdlp;
            report.log = drift_radio::log::tail(200).iter().map(|line| redact(line, home.as_deref())).collect();
            updater::open_url(&report::issue_url(&report, &intro));
            reporting.store(false, Ordering::Relaxed);
        });
    }

    /// Another launch's line: show the window, and play its link if it had one.
    pub fn launched(self: &Rc<Self>, line: &str) {
        if let Some(command) = asked(line) {
            self.engine.send(command);
        }
        self.show();
    }

    /// Has a window's texts translated.
    fn wire_tr(&self, tr: &Tr<'_>) {
        let i18n = self.i18n.clone();
        tr.on_translate(move |text, _| i18n.tr(&text).into());
        let i18n = self.i18n.clone();
        tr.on_translate_arg(move |text, value, _| arg(&i18n.tr(&text), &[&value]).into());
        tr.set_revision(self.revision.get());
    }

    fn wire_mini(self: &Rc<Self>, window: &MiniWindow) {
        wire_player!(self, window);
        // Not from inside the window's own callback.
        window.on_expand(|key| {
            slint::Timer::single_shot(Duration::ZERO, move || with_app(|app| app.expand(&key)));
        });
        let app = Rc::downgrade(self);
        window.window().on_winit_window_event(move |window, event| {
            if let SystemEvent::Moved(_) = event
                && let Some(app) = app.upgrade()
                && let Some(spot) = window.with_winit_window(spot).flatten()
            {
                app.spot.set(Some(spot));
            }
            EventResult::Propagate
        });
    }

    fn wire(self: &Rc<Self>, window: &MainWindow) {
        wire_player!(self, window);
        wire_glass(window, self.frost.clone());
        // Not from inside the window's own callback.
        window.on_shrink(|| slint::Timer::single_shot(Duration::ZERO, || with_app(App::shrink)));
        window.on_is_link(|text| is_link(&text) || !video_link_id(&text).is_empty());
        window.on_is_blank(|text| text.trim().is_empty());

        let send = |make: fn() -> Command| {
            let engine = self.sender();
            move || engine.send(make())
        };
        window.on_clear_results(send(|| Command::ClearResults));
        window.on_play_likes(send(|| Command::PlayLikes));
        window.on_close_artist(send(|| Command::CloseArtist));
        window.on_toggle_artist_like(send(|| Command::ToggleArtistLike));
        window.on_play_artist(send(|| Command::PlayArtist));
        window.on_next_browser(send(|| Command::NextBrowser));

        let send_with = |make: fn(i32) -> Command| {
            let engine = self.sender();
            move |value: i32| engine.send(make(value))
        };
        window.on_play_similar(send_with(|i| Command::PlaySimilar(index(i))));
        window.on_play_playlist(send_with(|i| Command::PlayPlaylist(index(i))));
        window.on_open_found_artist(send_with(|i| Command::OpenFoundArtist(index(i))));
        window.on_play_genre(send_with(|i| Command::PlayGenre(index(i))));
        window.on_play_queued(send_with(|i| Command::PlayQueued(index(i))));

        let send_text = |make: fn(String) -> Command| {
            let engine = self.sender();
            move |text: SharedString| engine.send(make(text.into()))
        };
        window.on_submit(send_text(Command::Submit));
        window.on_play_query(send_text(Command::PlayQuery));
        window.on_unlike(send_text(Command::Unlike));
        window.on_play_liked(send_text(Command::PlayLiked));
        window.on_like_queued(send_text(Command::LikeQueued));
        window.on_play_artist_song(send_text(Command::PlayArtistSong));
        window.on_play_release(send_text(Command::PlayRelease));

        let send_named = |make: fn(String, String) -> Command| {
            let engine = self.sender();
            move |id: SharedString, name: SharedString| engine.send(make(id.into(), name.into()))
        };
        window.on_open_artist_of(send_named(Command::OpenArtistOf));
        window.on_open_artist(send_named(Command::OpenArtist));

        let send_row = |make: fn(String, usize) -> Command| {
            let engine = self.sender();
            move |id: SharedString, row: i32| engine.send(make(id.into(), index(row)))
        };
        window.on_play_next(send_row(Command::PlayNext));
        window.on_remove_queued(send_row(Command::RemoveQueued));
        window.on_play_line(send_row(Command::PlayLine));

        window.on_set_discord(|on| {
            with_app(|app| {
                app.discord.set_enabled(on);
                if let Some(window) = app.window() {
                    window.set_discord(on);
                }
            });
        });
        window.on_set_layout(|layout| with_app(|app| app.set_layout(layout)));
        window.on_set_lyrics_look(|look| with_app(|app| app.set_lyrics_look(look)));
        window.on_pick_theme(|id| with_app(|app| app.pick_theme(&id)));
        window.on_set_background(|mode| with_app(|app| app.set_background(&mode)));
        window.on_set_blur(|blur| with_app(|app| app.set_blur(blur)));
        window.on_set_dim(|dim| with_app(|app| app.set_dim(dim)));
        let call = |work: fn(&App)| move || with_app(|app| work(app));
        window.on_open_home(call(App::open_home));
        window.on_suggest(call(|app| {
            if let Some(window) = app.window() {
                suggest(&window, &app.engine.snapshot());
            }
        }));
        window.on_list_rows(call(|app| {
            if let Some(window) = app.window() {
                terminal::list(&window, &app.engine.snapshot());
            }
        }));
        let app = Rc::downgrade(self);
        let seen = move || app.upgrade().map(|app| app.engine.snapshot()).unwrap_or_default();
        let weak = Rc::downgrade(self);
        let show_theme = move |theme| {
            if let Some(app) = weak.upgrade() {
                app.looked_at.replace(theme);
                app.repaint();
            }
        };
        palette::wire(window, &self.palette, Rc::new(seen), Rc::new(show_theme));
        window.on_open_liked(send(|| Command::OpenLiked));
        let engine = self.sender();
        let weak = window.as_weak();
        window.on_show_lyrics(move |on| {
            engine.send(Command::ShowLyrics(on));
            if let Some(window) = weak.upgrade() {
                copy_lyrics_cover(&window, &engine.snapshot());
            }
        });
        // On a screen of another scale the pictures are made anew, to its pixels.
        window.on_rescaled(call(|app| {
            if let Some(window) = app.window() {
                app.copy(&window, &app.engine.snapshot(), true);
            }
        }));
        window.on_choose_image(call(App::choose_image));
        window.on_open_themes_folder(call(App::open_themes_folder));
        window.on_reload_themes(call(App::reload_themes));
        window.on_install_update(call(App::install_update));
        window.on_report_bug(call(App::report_bug));
        window.on_dismiss_crash(call(|app| app.set_crash(None)));
        // A picture dropped onto the window becomes its background (X11, Windows and macOS: winit has no drops on Wayland).
        let app = Rc::downgrade(self);
        window.window().on_winit_window_event(move |_, event| {
            if let SystemEvent::DroppedFile(path) = event
                && is_picture(path)
                && let Some(app) = app.upgrade()
            {
                app.set_image(path);
                return EventResult::PreventDefault;
            }
            EventResult::Propagate
        });
    }
}

/// A model row's index; a negative one matches no row.
fn index(value: i32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// The tab a full window built anew opens on: the `last` one's, unless the artist or the search that was on it is
/// gone, or another search has come that found nothing for it.
fn tab_to_reopen(last: (Section, i32), view: &Snapshot) -> (Section, i32) {
    match last.0 {
        Section::Artist if view.artist.is_none() => return (Section::UpNext, 0),
        Section::Results => {}
        _ => return last,
    }
    let found = [!view.results.is_empty(), !view.playlists.is_empty(), !view.artists.is_empty()];
    if found.get(index(last.1)) == Some(&true) {
        return last;
    }
    match (0..).zip(found).find(|(_, found)| *found) {
        Some((tab, _)) => (Section::Results, tab),
        None => (Section::UpNext, 0),
    }
}

/// Notes why a window couldn't be made.
fn no_window(e: &slint::PlatformError) {
    crate::complain(&e.to_string());
    drift_radio::log::note("window", &e.to_string());
}

/// A place or a size as winit gives it, in the units all screens lie side by side in: physical pixels, but points
/// on macOS, where winit multiplies those by the scale of the window or screen it is asked about.
fn side_by_side(at: PixelPosition<i32>, scale: f64, macos: bool) -> (i32, i32) {
    let shared = |pixels: i32| if macos { (f64::from(pixels) / scale).round() as i32 } else { pixels };
    (shared(at.x), shared(at.y))
}

/// The way back, for Slint: winit takes points as they are.
fn window_position((x, y): (i32, i32), macos: bool) -> WindowPosition {
    if macos { LogicalPosition::new(x as f32, y as f32).into() } else { PhysicalPosition::new(x, y).into() }
}

/// A screen, in the units of [`side_by_side`], `scale` of which are a logical pixel.
#[derive(Clone, Copy)]
struct Monitor {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale: f64,
}

impl Monitor {
    /// From what winit says of it.
    fn new(at: PixelPosition<i32>, size: PixelSize<u32>, scale: f64, macos: bool) -> Self {
        let (x, y) = side_by_side(at, scale, macos);
        let (width, height) = side_by_side(corner(size), scale, macos);
        Self { x, y, width, height, scale: if macos { 1.0 } else { scale } }
    }

    fn holds(&self, x: f64, y: f64) -> bool {
        let (left, top) = (f64::from(self.x), f64::from(self.y));
        (left..left + f64::from(self.width)).contains(&x) && (top..top + f64::from(self.height)).contains(&y)
    }
}

/// The bottom right of something this large, from its top left.
fn corner(size: PixelSize<u32>) -> PixelPosition<i32> {
    let pixels = |size: u32| i32::try_from(size).unwrap_or(i32::MAX);
    PixelPosition::new(pixels(size.width), pixels(size.height))
}

/// Where the mini player opens: at the `saved` spot if its middle is on a screen there, else at the bottom right
/// of the main one, the first of `monitors`.
fn place(saved: Option<(i32, i32)>, monitors: &[Monitor]) -> Option<(i32, i32)> {
    let Some(main) = monitors.first() else { return saved };
    let (width, height) = MINI_SIZE;
    let seen = |&(x, y): &(i32, i32)| {
        let on = |m: &Monitor| m.holds(f64::from(x) + width / 2.0 * m.scale, f64::from(y) + height / 2.0 * m.scale);
        monitors.iter().any(on)
    };
    saved.filter(seen).or_else(|| {
        let (right, bottom) = MINI_MARGIN;
        let physical = |logical: f64| (logical * main.scale).round() as i32;
        Some((main.x + main.width - physical(width + right), main.y + main.height - physical(height + bottom)))
    })
}

/// The mini player's spot in the settings.
fn saved_place(settings: &Settings) -> Option<(i32, i32)> {
    let whole = |key| if settings.contains(key) { i32::try_from(settings.int(key, 0)).ok() } else { None };
    Some((whole(MINI_X)?, whole(MINI_Y)?))
}

/// The screens there are, the main one first; where the system names none, the one the window is on.
fn monitors(window: &winit::window::Window) -> Vec<Monitor> {
    let main = window.primary_monitor().or_else(|| window.current_monitor());
    let others = window.available_monitors().filter(|monitor| Some(monitor) != main.as_ref());
    main.iter()
        .cloned()
        .chain(others)
        .map(|monitor| Monitor::new(monitor.position(), monitor.size(), monitor.scale_factor(), MACOS))
        .collect()
}

/// Where a window is: nowhere on Wayland, which doesn't say, or while minimized, as Windows says -32000 then.
fn spot(window: &winit::window::Window) -> Option<(i32, i32)> {
    if window.is_minimized() == Some(true) {
        return None;
    }
    window.outer_position().ok().map(|at| side_by_side(at, window.scale_factor(), MACOS))
}

fn logical_size(window: &slint::Window) -> LogicalSize {
    window.size().to_logical(window.scale_factor())
}

/// How the full window was before it was hidden.
#[derive(Clone, Copy)]
struct FullWas {
    maximized: bool,
    spot: Option<(i32, i32)>,
    size: LogicalSize,
}

impl FullWas {
    fn of(window: &slint::Window) -> Option<Self> {
        let size = logical_size(window);
        window.with_winit_window(|w| Self { maximized: w.is_maximized(), spot: spot(w), size })
    }

    /// Maximizes the window again, or moves it back if that is still on a screen.
    fn put_back(self, window: &slint::Window) {
        if self.maximized {
            window.with_winit_window(|w| w.set_maximized(true));
            return;
        }
        let Some((x, y)) = self.spot else { return };
        let moves = |w: &winit::window::Window| {
            let (width, height) = side_by_side(corner(w.outer_size()), w.scale_factor(), MACOS);
            let (middle_x, middle_y) = (f64::from(x) + f64::from(width) / 2.0, f64::from(y) + f64::from(height) / 2.0);
            // X11's window manager places a window shown again, maybe only after this, so there it is always told.
            (cfg!(target_os = "linux") || spot(w) != self.spot)
                && monitors(w).iter().any(|monitor| monitor.holds(middle_x, middle_y))
        };
        if window.with_winit_window(moves) == Some(true) {
            window.set_position(window_position((x, y), MACOS));
        }
    }
}

/// Brings a shown window to the front.
fn raise(window: &impl ComponentHandle) {
    window.window().set_minimized(false);
    window.window().with_winit_window(|w| w.focus_window());
}

/// glibc keeps freed memory for reuse; hand the window's back to the system.
fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[allow(unsafe_code)]
    // SAFETY: malloc_trim only returns free heap pages to the system; it takes no pointers.
    unsafe {
        libc::malloc_trim(0);
    }
}

fn color([r, g, b, a]: Rgba) -> slint::Color {
    slint::Color::from_argb_u8(a, r, g, b)
}

fn image(rgba: &[u8], width: u32, height: u32) -> slint::Image {
    slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(rgba, width, height))
}

/// Draws the panels of the Glass layout, over what `frost` has then.
fn wire_glass(window: &MainWindow, frost: Rc<RefCell<Option<Frost>>>) {
    // The last ones, as Slint asks again whenever something a panel's place is made of was set, though to the same.
    type Drawn = ((GlassPlace, slint::Color, f32, bool, i32), slint::Image);
    let drawn: RefCell<Vec<Drawn>> = RefCell::default();
    window.global::<Glass>().on_pane(move |place, background, dim, light, revision| {
        let asked = (place.clone(), background, dim, light, revision);
        let mut drawn = drawn.borrow_mut();
        if let Some((_, picture)) = drawn.iter().find(|(known, _)| *known == asked) {
            return picture.clone();
        }
        let pane = glass::Pane {
            x: place.x,
            y: place.y,
            width: place.width,
            height: place.height,
            window: (place.window_width, place.window_height),
            radius: place.radius,
            margin: place.margin,
            scale: place.scale,
        };
        let background = [background.red(), background.green(), background.blue()].map(f32::from);
        let tint = glass::Tint { background, dim, light };
        let picture = slint::Image::from_rgba8_premultiplied(glass::picture(frost.borrow().as_ref(), pane, tint));
        // None made of the picture before, and no more than show at once.
        drawn.retain(|(known, _)| known.4 == revision);
        if drawn.len() >= 5 {
            drawn.remove(0);
        }
        drawn.push((asked, picture.clone()));
        picture
    });
}

/// A file a background can be made of, by its extension.
fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| backdrop::EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn set_offer(window: &MainWindow, offer: &Offer) {
    window.set_update_version(offer.version.as_str().into());
    window.set_update_ready(offer.ready);
}

/// A key's letter where it sits on a US keyboard, for the Russian layout's
/// letters, so the single-key shortcuts work on either; lowercase.
pub fn latin(text: &str) -> SharedString {
    const RUSSIAN: &str = "йцукенгшщзфывапролдячсмитьхъжэбю";
    const LATIN: &str = "qwertyuiopasdfghjklzxcvbnm[];',.";
    let lower = text.to_lowercase();
    let mut chars = lower.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && let Some(i) = RUSSIAN.chars().position(|r| r == c)
    {
        return LATIN.chars().nth(i).map(String::from).unwrap_or(lower).into();
    }
    lower.into()
}

pub fn clock(seconds: f64) -> SharedString {
    let s = seconds.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60).into()
}

pub fn length(track: &Track) -> SharedString {
    if track.duration > 0.0 { clock(track.duration) } else { SharedString::new() }
}

pub fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

/// Makes `model` hold `rows`, touching only those that differ, so the elements drawn for them stay.
pub fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    for (i, row) in rows.into_iter().enumerate() {
        match model.row_data(i) {
            Some(old) if old == row => {}
            Some(_) => model.set_row_data(i, row),
            None => model.push(row),
        }
    }
}

/// The same for a list the window has, whose new rows `rows` makes from those drawn.
fn resync<T: Clone + PartialEq + 'static>(list: &ModelRc<T>, rows: impl FnOnce(&VecModel<T>) -> Vec<T>) {
    if let Some(shown) = list.as_any().downcast_ref::<VecModel<T>>() {
        sync(shown, rows(shown));
    }
}

/// The cover as a picture this many pixels a side.
pub fn picture(cover: &Cover, side: u32) -> slint::Image {
    let cover = scaled(cover, side);
    image(&cover.rgba, cover.side, cover.side)
}

/// How many of the screen's pixels a `side` of the window's is.
pub fn pixels(window: &slint::Window, side: f32) -> u32 {
    (side * window.scale_factor()).round() as u32
}

/// The song's small cover, if there is one: the picture `drawn` for it before, as a picture only equals itself,
/// or a new one of this many pixels a side.
pub fn small_cover(
    view: &Snapshot,
    id: &str,
    drawn: &HashMap<SharedString, slint::Image>,
    side: u32,
) -> Option<slint::Image> {
    let cover = view.row_covers.get(id)?;
    Some(drawn.get(id).cloned().unwrap_or_else(|| picture(cover, side)))
}

/// Up next's rows, their covers this many pixels a side. Those `drawn` before lend their pictures.
fn up_rows(view: &Snapshot, drawn: &VecModel<UpRow>, side: u32) -> Vec<UpRow> {
    let liked: HashSet<&str> = view.likes.iter().map(|t| t.id.as_str()).collect();
    let covers = drawn.iter().filter(|row| row.has_cover).map(|row| (row.id, row.cover)).collect();
    let row = |t: &Track| {
        let cover = small_cover(view, &t.id, &covers, side);
        UpRow {
            id: t.id.as_str().into(),
            title: t.title.as_str().into(),
            artist: t.artist.as_str().into(),
            from_playlist: t.from_playlist,
            length: length(t),
            liked: liked.contains(t.id.as_str()),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
        }
    };
    view.upcoming.iter().map(row).collect()
}

/// The search's songs, in the same way.
fn song_rows(songs: &[Track], view: &Snapshot, drawn: &VecModel<SongRow>, side: u32) -> Vec<SongRow> {
    let covers = drawn.iter().filter(|row| row.has_cover).map(|row| (row.id, row.cover)).collect();
    let row = |t: &Track| {
        let cover = small_cover(view, &t.id, &covers, side);
        SongRow {
            id: t.id.as_str().into(),
            title: t.title.as_str().into(),
            details: t.artist.as_str().into(),
            length: length(t),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
        }
    };
    songs.iter().map(row).collect()
}

/// The liked songs, in the same way.
fn liked_rows(view: &Snapshot, drawn: &VecModel<LikedRow>, across: usize, side: u32) -> Vec<LikedRow> {
    let covers = drawn.iter().filter(|row| row.has_cover).map(|row| (row.id, row.cover)).collect();
    // The names stay the ones drawn too, or each cover that comes would build all of them again.
    let names: HashMap<_, _> = drawn.iter().map(|row| (row.id, (row.artist, row.singers))).collect();
    let across = across.max(1);
    let artists = view.liked_artists.chunks(across).enumerate().map(|(row, artists)| LikedRow {
        artists: artists.len() as i32,
        first_artist: (row * across) as i32,
        ..LikedRow::default()
    });
    let song = |t: &Track| {
        let cover = small_cover(view, &t.id, &covers, side);
        let drawn = names.get(t.id.as_str()).filter(|(artist, _)| *artist == t.artist.as_str());
        LikedRow {
            id: t.id.as_str().into(),
            title: t.title.as_str().into(),
            artist: t.artist.as_str().into(),
            singers: drawn.map_or_else(|| singers(&t.artist), |(_, singers)| singers.clone()),
            length: length(t),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            ..LikedRow::default()
        }
    };
    artists.chain(view.likes.iter().map(song)).collect()
}

/// Home's songs, in the same way.
fn home_songs(view: &Snapshot, drawn: &VecModel<HomeSong>, side: u32) -> Vec<HomeSong> {
    let covers = drawn.iter().filter(|song| song.has_cover).map(|song| (song.id, song.cover)).collect();
    let song = |t: &Track| {
        let cover = small_cover(view, &t.id, &covers, side);
        HomeSong {
            id: t.id.as_str().into(),
            title: t.title.as_str().into(),
            artist: t.artist.as_str().into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
        }
    };
    view.most_played.iter().map(song).collect()
}

/// What the one line offers for what is in the field: the liked songs played most, or those liked, then the moods and
/// genres, that have it in their name. The pictures `drawn` before are kept.
fn suggestions(view: &Snapshot, typed: &str, drawn: &VecModel<Suggestion>, side: u32) -> Vec<Suggestion> {
    let typed = typed.trim().to_lowercase();
    let covers = drawn.iter().filter(|row| row.has_cover).map(|row| (row.id, row.cover)).collect();
    let mut seen = HashSet::new();
    let songs = view.most_played.iter().chain(view.likes.iter()).filter(|t| seen.insert(t.id.as_str()));
    let songs = songs.filter(|t| format!("{} {}", t.title, t.artist).to_lowercase().contains(&typed)).map(|t| {
        let cover = small_cover(view, &t.id, &covers, side);
        Suggestion {
            id: t.id.as_str().into(),
            title: t.title.as_str().into(),
            details: t.artist.as_str().into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            ..Suggestion::default()
        }
    });
    let genres = view.genres.iter().flat_map(|section| &section.genres);
    let genres = genres.filter(|(title, _)| title.to_lowercase().contains(&typed)).map(|(title, index)| Suggestion {
        title: title.as_str().into(),
        genre: i32::try_from(*index).unwrap_or(i32::MAX),
        ..Suggestion::default()
    });
    songs.chain(genres).take(SUGGESTIONS).collect()
}

/// Puts them in the window.
fn suggest(window: &MainWindow, view: &Snapshot) {
    if window.get_suggestions().as_any().downcast_ref::<VecModel<Suggestion>>().is_none() {
        window.set_suggestions(model(Vec::new()));
    }
    resync(&window.get_suggestions(), |shown| {
        suggestions(view, &window.get_field_text(), shown, pixels(window.window(), ROW_COVER))
    });
}

/// The same as something in the snapshot changed: what was picked stays picked, the search for what was typed too.
/// Enter never plays another song than the picked one: with that gone it searches, or does nothing.
fn suggest_again(window: &MainWindow, view: &Snapshot) {
    let pick = window.get_offer_pick();
    let typed = !window.get_field_text().trim().is_empty();
    let picked = window.get_suggestions().row_data(index(pick)).filter(|_| pick < window.get_offered());
    suggest(window, view);
    let same = |row: Suggestion| picked.as_ref().is_some_and(|p| (&p.id, p.genre) == (&row.id, row.genre));
    let now = window.get_suggestions().iter().position(same).and_then(|at| i32::try_from(at).ok());
    // Before anything is picked it is the first, whichever that is.
    let gone = if pick <= 0 && !typed { 0 } else { -1 };
    window.set_suggested(now.unwrap_or(gone));
    window.set_search_picked(typed && now.is_none());
}

/// The title as the poster has it: a word a line, or more where there are more words than lines, in capitals. Each
/// line is filled for as much of the track as it has of the letters.
fn poster_lines(title: &str) -> Vec<PosterLine> {
    let words: Vec<String> = title.split_whitespace().map(str::to_uppercase).collect();
    let length = |line: &str| line.chars().count();
    let wrap = |widest: usize| {
        let mut lines: Vec<String> = Vec::new();
        for word in &words {
            match lines.last_mut() {
                Some(line) if length(line) + 1 + length(word) <= widest => {
                    line.push(' ');
                    line.push_str(word);
                }
                _ => lines.push(word.clone()),
            }
        }
        lines
    };
    // The narrowest that fits, as the widest line says how large the letters are.
    let lines = if words.len() <= POSTER_LINES {
        words.clone()
    } else {
        (1..).map(wrap).find(|lines| lines.len() <= POSTER_LINES).unwrap_or_default()
    };
    let all = lines.iter().map(|line| length(line)).sum::<usize>().max(1) as f32;
    let mut before = 0;
    let line = |text: String| {
        let from = before as f32 / all;
        before += length(&text);
        PosterLine { text: text.into(), from, to: before as f32 / all }
    };
    lines.into_iter().map(line).collect()
}

/// The liked artists, or the releases or artists on an artist's card, in the same way.
fn tiles(tiles: &[Tile], view: &Snapshot, drawn: &VecModel<HomeSong>, side: u32) -> Vec<HomeSong> {
    let covers: HashMap<_, _> = drawn.iter().filter(|tile| tile.has_cover).map(|tile| (tile.id, tile.cover)).collect();
    let tile = |t: &Tile| {
        let cover = view.picture(&t.picture, net::ROW_COVER);
        let cover = cover.map(|cover| covers.get(t.id.as_str()).cloned().unwrap_or_else(|| picture(cover, side)));
        HomeSong {
            id: t.id.as_str().into(),
            title: t.title.as_str().into(),
            artist: t.details.as_str().into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
        }
    };
    tiles.iter().map(tile).collect()
}

/// Copies the lyrics, or why there are none.
fn copy_lyrics(window: &MainWindow, lyrics: &LyricsState) {
    let (note, found) = match lyrics {
        LyricsState::Unasked => (LyricsNote::None, None),
        LyricsState::Loading => (LyricsNote::Loading, None),
        LyricsState::Missing => (LyricsNote::Missing, None),
        LyricsState::Failed => (LyricsNote::Failed, None),
        LyricsState::Found(lyrics) => (LyricsNote::None, Some(lyrics)),
    };
    let lines = found.into_iter().flat_map(|lyrics| &lyrics.lines).map(|line| line.as_str().into());
    // Those of the song before were read to somewhere else.
    window.set_lyrics_line(-1);
    window.set_lyrics(model(lines.collect()));
    window.set_lyrics_note(note);
    window.set_lyrics_timed(found.is_some_and(|lyrics| !lyrics.starts.is_empty()));
    window.set_lyrics_source(found.map(|lyrics| lyrics.source.as_str()).unwrap_or_default().into());
}

/// The cover for the looks of the lyrics that have it, while they show: a large one takes a while to make.
fn copy_lyrics_cover(window: &MainWindow, view: &Snapshot) {
    let side = match window.get_lyrics_look() {
        _ if window.get_section() != Section::Lyrics => None,
        // They have the lyrics as rows.
        _ if matches!(window.get_layout(), WindowLayout::Terminal | WindowLayout::Palette) => None,
        LyricsLook::Cover => Some(pixels(window.window(), LYRICS_COVER)),
        LyricsLook::Poster => Some(LYRICS_POSTER),
        _ => None,
    };
    let cover = side.and_then(|side| view.cover.as_ref().map(|(_, cover)| picture(cover, side)));
    window.set_lyrics_cover(cover.unwrap_or_default());
}

/// The line being sung as the poster has it, and a note where nobody sings.
fn copy_verse(window: &MainWindow, view: &Snapshot) {
    let line = match (&view.lyrics, view.lyrics_line) {
        _ if window.get_lyrics_look() != LyricsLook::Poster => return window.set_verse(ModelRc::default()),
        (LyricsState::Found(lyrics), Some(line)) => lyrics.lines.get(line).map(String::as_str),
        _ => None,
    };
    window.set_verse(model(poster_lines(line.filter(|line| !line.trim().is_empty()).unwrap_or("♪"))));
}

/// Copies the artist's card, its pictures too. The rows and tiles stay in place as those come.
fn copy_artist(window: &MainWindow, view: &Snapshot, all: bool) {
    let none = Artist::default();
    let artist = view.artist.as_deref().unwrap_or(&none);
    let sides = Sides::of(window);
    window.set_card_open(view.artist.is_some());
    window.set_card_loading(view.loading_artist);
    window.set_card_name(artist.name.as_str().into());
    window.set_card_details(artist.details.as_str().into());
    window.set_card_plays(!artist.playlist.is_empty());
    let photo = view.picture(&artist.photo, PHOTO);
    window.set_card_has_photo(photo.is_some());
    let photo = photo.map(|photo| picture(photo, pixels(window.window(), sides.photo)));
    window.set_card_photo(photo.unwrap_or_default());
    if all {
        window.set_card_songs(model(Vec::new()));
        window.set_card_releases(model(Vec::new()));
        window.set_card_similar(model(Vec::new()));
    }
    resync(&window.get_card_songs(), |shown| {
        let mut songs = song_rows(&artist.songs, view, shown, pixels(window.window(), ROW_COVER));
        // The artist is only said when others sing along.
        for song in songs.iter_mut().filter(|song| song.details == artist.name.as_str()) {
            song.details = SharedString::new();
        }
        songs
    });
    let side = pixels(window.window(), sides.home);
    resync(&window.get_card_releases(), |shown| tiles(&artist.releases, view, shown, side));
    let side = pixels(window.window(), sides.artist);
    resync(&window.get_card_similar(), |shown| tiles(&artist.similar, view, shown, side));
}

/// The artists of a song, "9mice, Егор Крид & madk1d". A name with "&" or a comma of its own comes in parts, each of
/// which leads to that artist.
pub fn singers(artist: &str) -> ModelRc<Singer> {
    const SEPARATORS: [&str; 2] = [", ", " & "];
    let (mut singers, mut rest, mut before) = (Vec::new(), artist, "");
    while !rest.is_empty() {
        let next = SEPARATORS.iter().filter_map(|s| rest.find(s).map(|at| (at, *s))).min();
        let (name, after) = next.map_or((rest, ""), |(at, separator)| (&rest[..at], &rest[at + separator.len()..]));
        if !name.is_empty() {
            singers.push(Singer { before: before.into(), name: name.into() });
        }
        (rest, before) = (after, next.map_or("", |(_, separator)| separator));
    }
    model(singers)
}

/// Whether a song gives its row, or its place on Home, to another; songs added at the end move none.
fn moves<T: Clone + 'static>(drawn: &VecModel<T>, rows: &[T], id: fn(&T) -> &SharedString) -> bool {
    rows.len() < drawn.row_count() || drawn.iter().zip(rows).any(|(old, new)| id(&old) != id(new))
}

/// Whether a status says what Drift waits for, so that it goes by itself: only those end in dots, in any language.
fn waits(status: &str) -> bool {
    status.ends_with('…')
}

/// The link C copies, or nothing for a file, which has none.
pub fn link_to_share(track: &Track) -> String {
    if is_video_id(&track.id) { share_link(&track.id) } else { String::new() }
}

/// What is said of something that can be undone, to be translated, and the title that goes into it, empty for a song
/// known only by its id.
pub fn undo_words(undo: &Undo) -> (&'static str, String) {
    if undo.title.is_empty() {
        let text = if undo.disliked { "This track won't play again" } else { "Removed from Up next" };
        return (text, String::new());
    }
    let mut title: String = undo.title.chars().take(TITLE_IN_UNDO).collect();
    if title.len() < undo.title.len() {
        title.truncate(title.trim_end().len());
        title.push('…');
    }
    (if undo.disliked { "“%1” won't play again" } else { "“%1” removed from Up next" }, title)
}

/// What the undo bar says was done.
fn undo_text(tr: &Tr, undo: &Undo) -> SharedString {
    let (text, title) = undo_words(undo);
    if title.is_empty() { tr.invoke_tr(text.into()) } else { tr.invoke_arg(text.into(), title.into()) }
}

/// The same for the mini player's one line, which has no room for the title.
fn undo_text_in_mini(tr: &Tr, undo: &Undo) -> SharedString {
    tr.invoke_tr(if undo.disliked { "Last track won't play again" } else { "Removed from Up next" }.into())
}

fn sections(genres: &[EngineSection]) -> ModelRc<GenreSection> {
    model(
        genres
            .iter()
            .map(|section| GenreSection {
                title: section.title.as_str().into(),
                genres: model(
                    section
                        .genres
                        .iter()
                        .map(|(title, index)| GenreButton {
                            title: title.as_str().into(),
                            index: i32::try_from(*index).unwrap_or(i32::MAX),
                        })
                        .collect(),
                ),
            })
            .collect(),
    )
}

/// Copies what the full window and the mini player both show, `$changed` saying what of it changed. The cover's
/// place is `$side` wide.
macro_rules! copy_player {
    ($window:expr, $view:expr, $changed:expr, $side:expr) => {{
        let (window, view, changed) = ($window, $view, $changed);
        if changed(changed::CURRENT) {
            window.set_has_track(!view.current.id.is_empty());
            window.set_track_title(view.current.title.as_str().into());
            window.set_artist(view.current.artist.as_str().into());
            window.set_share_link(link_to_share(&view.current).into());
        }
        if changed(changed::CURRENT | changed::PLAYING) {
            window.set_playing(view.playing);
        }
        if changed(changed::CURRENT | changed::LIKES) {
            window.set_liked(view.liked);
        }
        if changed(changed::STATUS) {
            window.set_status(view.status.as_str().into());
        }
        if changed(changed::ERROR) {
            window.set_error(view.error.as_str().into());
        }
        if changed(changed::POSITION) {
            window.set_position(view.position as f32);
        }
        if changed(changed::DURATION) {
            window.set_duration(view.duration as f32);
        }
        if changed(changed::VOLUME) {
            window.set_volume(i32::try_from(view.volume).unwrap_or(0));
        }
        if changed(changed::NORMALIZE) {
            window.set_normalize(view.normalize);
        }
        if changed(changed::REPEAT) {
            window.set_repeat(view.repeat);
        }
        if changed(changed::COVER) {
            match &view.cover {
                Some((_, cover)) => {
                    window.set_cover(picture(cover, pixels(window.window(), $side)));
                    window.set_has_cover(true);
                }
                None => {
                    window.set_has_cover(false);
                    window.set_cover(slint::Image::default());
                }
            }
        }
    }};
}

/// Copies what changed in a snapshot into the full window; `all` for a window just built.
fn copy(window: &MainWindow, view: &Snapshot, all: bool) {
    let changed = |bits: u32| all || view.changed(bits);
    let sides = Sides::of(window);
    copy_player!(window, view, changed, sides.track);
    let row_side = pixels(window.window(), ROW_COVER);
    if changed(changed::COVER) {
        let small = view.cover.as_ref().map(|(_, cover)| picture(cover, pixels(window.window(), PLAYER_COVER)));
        window.set_small_cover(small.unwrap_or_default());
        copy_lyrics_cover(window, view);
    }
    if changed(changed::CURRENT) {
        window.set_track_id(view.current.id.as_str().into());
        window.set_singers(singers(&view.current.artist));
        window.set_poster_lines(model(poster_lines(&view.current.title)));
        window.set_from_playlist(view.current.from_playlist);
        window.set_has_previous(view.has_previous);
    }
    if changed(changed::GENRE) {
        window.set_genre(view.genre.as_str().into());
        window.set_likes_radio(view.likes_radio);
    }
    if changed(changed::PLAYLIST_URL) {
        window.set_playlist_url(view.playlist_url.as_str().into());
    }
    if all {
        window.set_liked_artists(model(Vec::new()));
        window.set_likes(model(Vec::new()));
    }
    // In place, so a photo or a cover that comes takes no press from what is under the mouse.
    if changed(changed::LIKED_ARTISTS | changed::PICTURES) {
        let side = pixels(window.window(), sides.artist);
        resync(&window.get_liked_artists(), |shown| tiles(&view.liked_artists, view, shown, side));
    }
    if changed(changed::LIKES | changed::LIKED_ARTISTS | changed::ROW_COVERS) {
        resync(&window.get_likes(), |shown| liked_rows(view, shown, index(window.get_tiles_across()), row_side));
        window.set_has_likes(!view.likes.is_empty());
    }
    if changed(changed::QUALITY) {
        window.set_quality(view.quality.as_str().into());
    }
    if changed(changed::COOKIES) {
        window.set_browser(view.cookies.as_str().into());
    }
    if all {
        window.set_upcoming(model(Vec::new()));
    }
    if changed(changed::UPCOMING | changed::LIKES | changed::ROW_COVERS)
        && let Some(shown) = window.get_upcoming().as_any().downcast_ref::<VecModel<UpRow>>()
    {
        // The rows stay in place as covers and likes come, so the buttons under the mouse do too.
        let rows = up_rows(view, shown, row_side);
        let moves = moves(shown, &rows, |row| &row.id);
        sync(shown, rows);
        if moves {
            window.invoke_queue_moved();
        }
    }
    if all {
        window.set_most_played(model(Vec::new()));
    }
    if changed(changed::MOST_PLAYED | changed::ROW_COVERS)
        && let Some(shown) = window.get_most_played().as_any().downcast_ref::<VecModel<HomeSong>>()
    {
        let songs = home_songs(view, shown, pixels(window.window(), sides.home));
        let moves = moves(shown, &songs, |song| &song.id);
        sync(shown, songs);
        if moves {
            window.invoke_home_moved();
        }
    }
    // The moods and the covers come while the one line is asking.
    if window.get_layout() == WindowLayout::OneLine
        && changed(changed::MOST_PLAYED | changed::LIKES | changed::GENRES | changed::ROW_COVERS)
    {
        suggest_again(window, view);
    }
    // A window just built doesn't offer what the user did before it.
    if !all && view.changed(changed::UNDO) {
        show_undo!(window, view, undo_text);
    }
    if changed(changed::GENRES) {
        window.set_genres(sections(&view.genres));
        window.set_loading_genres(view.loading_genres);
        if !all {
            window.invoke_genres_changed();
        }
    }
    if changed(changed::ARTIST | changed::LIKED_ARTISTS) {
        window.set_card_liked(view.artist_liked);
    }
    if changed(changed::ARTIST | changed::PICTURES | changed::ROW_COVERS) {
        copy_artist(window, view, all);
        if !all && view.changed(changed::ARTIST) {
            window.invoke_artist_changed();
        }
    }
    if changed(changed::LYRICS) {
        copy_lyrics(window, &view.lyrics);
        if !all {
            window.invoke_lyrics_changed();
        }
    }
    if changed(changed::LYRICS | changed::LYRICS_LINE) {
        window.set_lyrics_line(view.lyrics_line.and_then(|line| i32::try_from(line).ok()).unwrap_or(-1));
        copy_verse(window, view);
    }
    if changed(changed::RESULTS) {
        window.set_query(view.query.as_str().into());
        // Another search starts at the top of a list of its own.
        window.set_results(model(song_rows(&view.results, view, &VecModel::default(), row_side)));
        let playlists = view.playlists.iter().map(|p| SongRow {
            title: p.title.as_str().into(),
            details: p.details.as_str().into(),
            ..SongRow::default()
        });
        window.set_playlists(model(playlists.collect()));
        let artists = view.artists.iter().map(|a| SongRow {
            title: a.title.as_str().into(),
            details: a.details.as_str().into(),
            ..SongRow::default()
        });
        window.set_artists(model(artists.collect()));
        if !all {
            window.invoke_results_arrived();
        }
    } else if changed(changed::ROW_COVERS) {
        resync(&window.get_results(), |shown| song_rows(&view.results, view, shown, row_side));
    }
    terminal::refresh(window, view, all);
}

/// The same for the mini player.
fn copy_mini(window: &MiniWindow, view: &Snapshot, all: bool) {
    let changed = |bits: u32| all || view.changed(bits);
    copy_player!(window, view, changed, MINI_COVER);
    if changed(changed::STATUS) {
        window.set_waiting(waits(&view.status));
        window.invoke_show_status();
    }
    if !all && view.changed(changed::UNDO) {
        show_undo!(window, view, undo_text_in_mini);
    }
}

/// Observers on the engine's thread besides Discord.
pub type Others = Arc<std::sync::Mutex<Vec<drift_radio::engine::Observer>>>;

/// The engine's observer: Discord on the engine's thread, then `shows`, which takes the snapshot to the thread that
/// draws. `others` (MPRIS, the system's media controls) can be added once the engine runs.
pub fn observer(
    discord: Discord,
    others: Others,
    shows: impl Fn(Arc<Snapshot>) + Send + Sync + 'static,
) -> drift_radio::engine::Observer {
    Arc::new(move |view: &Arc<Snapshot>| {
        discord.notify(view);
        for other in others.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter() {
            other(view);
        }
        shows(Arc::clone(view));
    })
}

#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;

    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{
        Clipboard, EventLoopProxy, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
        update_timers_and_animations,
    };
    use slint::private_unstable_api::re_exports::{AccessibleStringProperty, ItemRc, LogicalRect, WindowInner};
    use slint::{EventLoopError, LogicalPosition, PhysicalSize, PlatformError};

    use drift_core::Lyrics;

    use super::*;

    type Event = Box<dyn FnOnce() + Send>;

    /// An event loop that does nothing until the test runs what it was given.
    #[derive(Clone, Default)]
    struct Events(Arc<std::sync::Mutex<Vec<Event>>>);

    thread_local! {
        /// The thread's event loop, for a test that has one.
        static EVENTS: RefCell<Option<Events>> = const { RefCell::new(None) };
    }

    impl Events {
        /// Gives the thread an event loop. After the platform has started, or it would be every test's.
        fn start() -> Self {
            let events = Self::default();
            EVENTS.set(Some(events.clone()));
            events
        }

        /// Runs what waits, and what that leaves waiting.
        fn run(&self) {
            loop {
                let waiting = std::mem::take(&mut *self.0.lock().expect("the events"));
                if waiting.is_empty() {
                    return;
                }
                waiting.into_iter().for_each(|event| event());
            }
        }
    }

    impl EventLoopProxy for Events {
        fn quit_event_loop(&self) -> Result<(), EventLoopError> {
            Ok(())
        }

        fn invoke_from_event_loop(&self, event: Event) -> Result<(), EventLoopError> {
            self.0.lock().expect("the events").push(event);
            Ok(())
        }
    }

    thread_local! {
        /// What the test's windows put into the clipboard.
        static COPIED: RefCell<String> = const { RefCell::new(String::new()) };
    }

    /// Windows that are never on a screen, and a clock the test moves.
    struct OffScreen {
        clock: Rc<Cell<Duration>>,
    }

    impl OffScreen {
        /// The thread's platform, and its clock. One for each test: Slint keeps a platform per thread.
        fn start() -> Rc<Cell<Duration>> {
            let clock = Rc::new(Cell::new(Duration::ZERO));
            let platform = Self { clock: Rc::clone(&clock) };
            slint::platform::set_platform(Box::new(platform)).expect("the thread's only platform");
            clock
        }
    }

    impl Platform for OffScreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }

        fn duration_since_start(&self) -> Duration {
            self.clock.get()
        }

        fn set_clipboard_text(&self, text: &str, clipboard: Clipboard) {
            if clipboard == Clipboard::DefaultClipboard {
                COPIED.set(text.to_owned());
            }
        }

        fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
            EVENTS.with_borrow(|events| events.clone().map(|events| Box::new(events) as Box<dyn EventLoopProxy>))
        }
    }

    /// Songs by their ids, a letter each.
    fn songs(ids: &str) -> Arc<Vec<Track>> {
        Arc::new(ids.chars().map(|id| Track::new(id.to_string(), "Song", "Artist")).collect())
    }

    #[test]
    fn one_model_follows_the_rows() {
        let model = VecModel::from(vec![1, 2, 3]);
        for rows in [vec![1, 4], vec![1, 4, 5], vec![]] {
            sync(&model, rows.clone());
            assert_eq!(model.iter().collect::<Vec<_>>(), rows);
        }
    }

    #[test]
    fn rows_that_did_not_change_are_left_alone() {
        let kept = Rc::new(1);
        let model = VecModel::from(vec![Rc::clone(&kept), Rc::new(2)]);
        sync(&model, vec![Rc::new(1), Rc::new(3)]);
        assert!(model.row_data(0).is_some_and(|row| Rc::ptr_eq(&row, &kept)));
        assert_eq!(model.row_data(1), Some(Rc::new(3)));
    }

    #[test]
    fn a_row_keeps_its_picture_as_others_come() {
        let cover = |id: &str| (id.to_owned(), Arc::new(Cover { side: 1, rgba: vec![255; 4] }));
        let mut view = Snapshot {
            upcoming: songs("ab"),
            likes: songs("b"),
            row_covers: Arc::new([cover("a")].into()),
            ..Snapshot::default()
        };
        let drawn = VecModel::from(up_rows(&view, &VecModel::default(), 1));
        view.row_covers = Arc::new([cover("a"), cover("b")].into());
        let rows = up_rows(&view, &drawn, 1);
        assert!(drawn.row_data(0).is_some_and(|row| row.has_cover && row == rows[0]));
        assert!(drawn.row_data(1).is_some_and(|row| !row.has_cover));
        assert!(rows[1].has_cover);
        assert_eq!((rows[0].liked, rows[1].liked), (false, true));
    }

    /// Liked songs on Home, a letter each.
    fn home(ids: &str) -> Snapshot {
        let song = |id: char| Track::new(id.to_string(), format!("Song {id}"), "Artist");
        let most_played = Arc::new(ids.chars().map(song).collect());
        Snapshot { most_played, changed: changed::MOST_PLAYED, ..Snapshot::default() }
    }

    #[test]
    fn home_plays_the_song_pressed() {
        let screen = Screen::new();
        let window = &screen.window;
        window.on_play_liked(tells(&screen.heard, "liked"));
        let back_home = || screen.show(Section::Home);
        back_home();
        copy(window, &home("abcdefgh"), true);
        assert_eq!((screen.click_on("Song b, Artist").as_str(), window.get_section()), ("liked b", Section::UpNext));

        // A play was counted just before the press. Moving again starts the wait afresh.
        back_home();
        screen.hear(&home("bacdefgh"));
        assert_eq!((screen.click_on("Song a, Artist").as_str(), window.get_section()), ("", Section::Home));
        screen.wait(200);
        screen.hear(&home("bcadefgh"));
        screen.wait(200);
        assert_eq!(screen.click_on("Song c, Artist"), "");
        screen.wait(101);
        assert_eq!((screen.click_on("Song c, Artist").as_str(), window.get_section()), ("liked c", Section::UpNext));

        // Covers move nothing, and neither does a song that comes at the end.
        back_home();
        screen.hear(&home("bca"));
        screen.wait(301);
        screen.hear(&Snapshot { changed: changed::ROW_COVERS, ..home("bca") });
        screen.hear(&home("bcad"));
        assert_eq!(screen.click_on("Song b, Artist"), "liked b");

        // Counted while the button was down, whether it goes up at once or later.
        for held in [0, 1000] {
            back_home();
            screen.hear(&home("abcd"));
            screen.wait(301);
            let (x, y) = screen.spot("Song a, Artist");
            screen.press(x, y);
            screen.hear(&home("bacd"));
            screen.wait(held);
            assert_eq!((screen.release(x, y).as_str(), window.get_section()), ("", Section::Home), "{held} ms");
        }
    }

    #[test]
    fn the_classic_layout_has_tabs_and_the_track_on_top() {
        let screen = Screen::classic();
        let view = Snapshot {
            current: Track::new("a", "Song", "Artist"),
            upcoming: vec![Track::new("b", "Next", "Other")].into(),
            likes: vec![Track::new("c", "Loved", "Third")].into(),
            ..Snapshot::default()
        };
        copy(&screen.window, &view, true);
        screen.settle();
        // The track's controls are over the tabs, and the tabs over the page.
        let top = |name: &str| screen.find(name).unwrap_or_else(|| panic!("no {name}")).min_y();
        assert!(top("Song") < top("Never play this track again"));
        assert!(top("Never play this track again") < top("Liked"));
        assert!(top("Liked") < top("Next"));

        screen.click_on("Liked");
        assert_eq!(screen.window.get_section(), Section::Liked);
        screen.settle();
        assert!(screen.find("Loved").is_some());
        screen.click_on("Mini player");
        // The search's results are tabs too, and the keyboard goes through them.
        let found = vec![Track::new("d", "Found", "Fourth"), Track::new("e", "Second", "Fifth")];
        screen.hear(&Snapshot { results: found.into(), changed: changed::RESULTS, ..view });
        screen.settle();
        assert_eq!(screen.window.get_section(), Section::Results);
        assert!(screen.find("Found  ·  Fourth").is_some());
        screen.key(Key::DownArrow);
        assert_eq!(screen.window.get_picked(), 1);
    }

    #[test]
    fn the_layout_changes_in_settings_and_is_kept() {
        OffScreen::start();
        let app = demo();
        app.show();
        let window = app.window().expect("the full window");
        assert_eq!(window.get_layout(), WindowLayout::Classic, "the classic layout comes first");
        assert_eq!(window.get_cover().size().width, 144);

        window.set_section(Section::Liked);
        window.set_field_text("kept".into());
        window.invoke_set_layout(WindowLayout::Menu);
        assert_eq!(window.get_layout(), WindowLayout::Menu);
        assert_eq!(window.get_cover().size().width, 220);
        assert_eq!((window.get_section(), window.get_field_text().as_str()), (Section::Liked, "kept"));
        assert_eq!(app.settings.lock().string(LAYOUT), "spotify-like");

        // The next window opens in it.
        app.window.take();
        app.show();
        let window = app.window().expect("another window");
        assert_eq!(window.get_layout(), WindowLayout::Menu);
        // The track is alone in the others, and Up next stands for that elsewhere.
        window.invoke_set_layout(WindowLayout::Poster);
        assert_eq!((window.get_section(), app.layout()), (Section::Track, WindowLayout::Poster));
        window.invoke_set_layout(WindowLayout::Terminal);
        assert_eq!((window.get_section(), app.layout()), (Section::UpNext, WindowLayout::Terminal));
        assert!(window.get_rows().row_count() > 1);
        window.invoke_set_layout(WindowLayout::Classic);
        assert_eq!((window.get_section(), app.layout()), (Section::UpNext, WindowLayout::Classic));
        uninstall();
    }

    /// A layout with the track alone, a track of 200 seconds in it.
    fn alone(layout: WindowLayout) -> Screen<MainWindow> {
        let screen = Screen::laid_out(layout);
        let window = &screen.window;
        window.on_open_home(says(&screen.heard, "home"));
        window.on_toggle_pause(says(&screen.heard, "pause"));
        window.on_seek_to(tells(&screen.heard, "seek-to"));
        window.on_submit(tells(&screen.heard, "submit"));
        window.on_play_liked(tells(&screen.heard, "liked"));
        window.on_play_genre(tells(&screen.heard, "genre"));
        window.on_is_blank(|text| text.trim().is_empty());
        window.on_is_link(|text| is_link(&text));
        let genres = vec![EngineSection { title: "Moods".into(), genres: vec![("Chill".into(), 7)] }];
        let view = Snapshot {
            current: Track::new("a", "Northern Lights", "Somebody"),
            playing: true,
            duration: 200,
            position: 50,
            likes: songs("bcdefgh"),
            most_played: songs("cb"),
            upcoming: songs("xyz"),
            genres: genres.into(),
            ..Snapshot::default()
        };
        let weak = window.as_weak();
        let seen = view.clone();
        window.on_suggest(move || suggest(&weak.upgrade().expect("the window"), &seen));
        copy(window, &view, true);
        screen.show(Section::Track);
        screen
    }

    /// Runs each on a thread of its own, as Slint keeps a platform per thread.
    fn in_each_alone(run: fn(WindowLayout)) {
        for layout in [WindowLayout::Quiet, WindowLayout::Poster, WindowLayout::OneLine] {
            std::thread::spawn(move || run(layout)).join().unwrap_or_else(|_| panic!("in {layout:?}"));
        }
    }

    #[test]
    fn the_track_alone_leads_to_the_pages_and_back() {
        in_each_alone(|layout| {
            let screen = alone(layout);
            let window = &screen.window;
            for (key, section) in [("f", Section::Liked), ("g", Section::Home)] {
                screen.key(key);
                assert_eq!(window.get_section(), section);
                screen.key(key);
                assert_eq!(window.get_section(), Section::Track);
            }
            screen.key(Key::Escape);
            assert_eq!(window.get_section(), Section::UpNext);
            screen.key(Key::Escape);
            assert_eq!(window.get_section(), Section::Track);
            // The same with the mouse, and Esc closes the menu first.
            screen.click_on("Menu");
            screen.key(Key::Escape);
            assert_eq!((screen.find("Liked"), window.get_section()), (None, Section::Track));
            screen.click_on("Menu");
            screen.click_on("Liked");
            assert_eq!(window.get_section(), Section::Liked);
            screen.settle();
            // The player is there, and a song that plays brings the track back.
            assert!(screen.find("Never play this track again").is_some());
            assert_eq!(screen.click(200.0, 200.0).split(' ').next(), Some("liked"));
            assert_eq!(window.get_section(), Section::Track);
            // The second press of a double click does nothing there.
            assert_eq!(screen.click(200.0, 200.0), "");
            // The search field takes the letters wherever it is.
            screen.key("/");
            screen.key("h");
            assert_eq!(window.get_field_text(), "h");
            // The results open over the track, and leave it as they close.
            screen.hear(&Snapshot { results: songs("r"), changed: changed::RESULTS, ..Snapshot::default() });
            assert_eq!(window.get_section(), Section::Results);
            screen.key(Key::Escape);
            assert_eq!((window.get_section(), window.get_field_text().as_str()), (Section::Track, ""));
        });
    }

    #[test]
    fn the_track_alone_fits_in_the_window() {
        in_each_alone(|layout| {
            let screen = alone(layout);
            let window = &screen.window;
            let title = "A very long name of a song that goes on and on (feat. Somebody Else) [Remastered]";
            let artist = "Somebody, Another & A third one with a long name";
            screen.hear(&Snapshot { playing: true, ..plays("a", title, artist) });
            for (width, height) in [(600, 440), (1000, 680), (1920, 1080)] {
                window.window().set_size(PhysicalSize::new(width, height));
                window
                    .window()
                    .dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(300.0, 5.0) });
                screen.settle();
                screen.settle();
                let outside = |(_, place): &(String, LogicalRect)| {
                    place.max_x() > width as f32 + 0.5 || place.max_y() > height as f32 + 0.5 || place.min_y() < 0.0
                };
                assert_eq!(screen.read().into_iter().find(outside), None, "{width}x{height}");
                assert_eq!(screen.click_on("Pause"), "pause", "{width}x{height}");
            }
        });
    }

    #[test]
    fn the_track_alone_has_every_button_and_the_volume() {
        in_each_alone(|layout| {
            let screen = alone(layout);
            let window = &screen.window;
            window.on_next(says(&screen.heard, "next"));
            window.on_previous(says(&screen.heard, "previous"));
            window.on_dislike(says(&screen.heard, "dislike"));
            window.on_toggle_like(says(&screen.heard, "like"));
            window.on_set_repeat(tells(&screen.heard, "repeat"));
            window.on_set_volume(tells(&screen.heard, "volume"));
            let playing = |title| Snapshot {
                playing: true,
                has_previous: true,
                volume: 40,
                duration: 200,
                ..plays("pRpeEdMmmQ0", title, "Somebody")
            };
            let mut next = None;
            for (width, height) in [(600, 440), (959, 560), (960, 560), (1600, 900)] {
                window.window().set_size(PhysicalSize::new(width, height));
                window
                    .window()
                    .dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(300.0, 5.0) });
                for title in ["Go on to it", "A very long name of a song that goes on and on (feat. Somebody Else)"] {
                    copy(window, &playing(title), true);
                    screen.settle();
                    screen.settle();
                    let case = format!("{title} at {width}x{height}");
                    let buttons = [
                        ("Previous track", "previous"),
                        ("Pause", "pause"),
                        ("Next track", "next"),
                        ("Repeat this track", "repeat true"),
                        ("Like this track", "like"),
                        ("Never play this track again", "dislike"),
                        ("Copy a link to this track", ""),
                        ("Mute", "volume 0"),
                        ("Volume", "volume 50"),
                    ];
                    let mut right = 0.0;
                    for (name, says) in buttons {
                        let place = screen.find(name).unwrap_or_else(|| panic!("{name}: {case}"));
                        assert!(place.min_x() >= right && place.max_x() <= width as f32 - 16.0, "{name}: {case}");
                        right = place.max_x();
                        assert_eq!(screen.click_on(name), says, "{name}: {case}");
                    }
                    assert_eq!(COPIED.take(), LINK, "{case}");
                    // The wheel turns it, on the speaker too.
                    let (x, y) = screen.spot("Mute");
                    let position = LogicalPosition::new(x, y);
                    window.window().dispatch_event(WindowEvent::PointerScrolled {
                        position,
                        delta_x: 0.0,
                        delta_y: 60.0,
                    });
                    assert_eq!(screen.heard.take(), ["volume 45"], "{case}");
                    // The artist is beside them, or over them in a narrow window, and in Quiet at any width.
                    let artist = screen.find("Open the artist Somebody").expect("the artist");
                    let first = screen.find("Previous track").expect("the first button");
                    if width >= 960 && layout != WindowLayout::Quiet {
                        assert!(artist.max_y() > first.min_y() && artist.max_x() < first.min_x(), "{case}");
                    } else {
                        assert!(artist.max_y() < first.min_y(), "{case}");
                    }
                    // The poster's letters end well above both. A line's text is taller than the line, by as much as
                    // the system's font has above and below its letters, so where it ends comes from the lines' step.
                    if let (Some(above), Some(line)) = (screen.find("TO"), screen.find("IT")) {
                        let end = line.center().y + (line.center().y - above.center().y) / 2.0;
                        assert!(end + 40.0 <= artist.min_y(), "{end} {artist:?}: {case}");
                    }
                    // Next is in the same place whatever plays.
                    let place = screen.spot("Next track");
                    assert_eq!(*next.get_or_insert(place), place, "{case}");
                }
                next = None;
            }
            // It goes on past the window's edge while the button is held.
            let bar = screen.spot("Volume");
            assert_eq!(screen.drag(bar, (bar.0, 2000.0)), "volume 50, volume 50");
            assert_eq!(screen.drag(bar, (3000.0, 2000.0)), "volume 50, volume 100");
        });
    }

    #[test]
    fn a_double_click_that_leaves_the_field_presses_no_button() {
        for title in ["Song", "Search YouTube Music", ""] {
            let run = move || {
                let screen = alone(WindowLayout::OneLine);
                let window = &screen.window;
                // What is in the field is a link.
                window.on_is_link(|_| true);
                window.on_dislike(says(&screen.heard, "dislike"));
                window.on_next(says(&screen.heard, "next"));
                window.window().set_size(PhysicalSize::new(600, 440));
                screen.settle();
                let (next, dislike) = (screen.spot("Next track"), screen.spot("Never play this track again"));
                screen.key("/");
                if title.starts_with("Search") {
                    window.set_field_text("s".into());
                }
                screen.settle();
                assert_eq!(screen.find("Next track"), None);
                for (x, y) in [next, dislike] {
                    // A song over where the buttons come back, or what is beside it.
                    let first = if title.is_empty() { screen.click(590.0, y) } else { screen.click(x, y) };
                    assert_eq!(first.is_empty(), title.is_empty(), "{first}");
                    screen.wait(100);
                    assert_eq!(screen.click(x, y), "", "after {first:?}");
                    screen.settle();
                    assert!(!screen.click(x, y).is_empty(), "the button works again");
                    screen.key("/");
                    if title.starts_with("Search") {
                        window.set_field_text("s".into());
                    }
                    screen.settle();
                }
            };
            std::thread::spawn(run).join().unwrap_or_else(|_| panic!("on {title:?}"));
        }
    }

    #[test]
    fn the_one_lines_status_stays_clear_of_the_track() {
        let screen = alone(WindowLayout::OneLine);
        let window = &screen.window;
        window.set_crashed(true);
        window.set_update_version("9".into());
        for height in [440, 680] {
            window.window().set_size(PhysicalSize::new(600, height));
            for lines in 1..=4 {
                let error = "Something is wrong and it takes a whole line to say what it is, or so. ".repeat(lines);
                let changed = changed::ERROR | changed::STATUS;
                screen.hear(&Snapshot { error, status: "Loading…".into(), changed, ..Snapshot::default() });
                screen.settle();
                let end = screen.find("Loading…").expect("the status").max_y();
                let title = screen.find("Northern Lights").map(|place| place.min_y());
                assert!(title.is_none_or(|top| top >= end), "{title:?} {end}: {lines} at {height}");
                assert!(title.is_some() || height == 440, "{lines}");
                assert!(screen.spot("Pause").1 > end, "{lines} at {height}");
            }
        }
    }

    #[test]
    fn what_the_one_line_offers_never_covers_the_track() {
        let screen = alone(WindowLayout::OneLine);
        let window = &screen.window;
        window.on_suggest(|| {});
        let row = Suggestion { id: "a".into(), title: "A song".into(), ..Suggestion::default() };
        window.set_suggestions(model(vec![row; SUGGESTIONS]));
        window.set_update_version("9".into());
        screen.key("/");
        screen.key("s");
        let mut seen = [0, 0];
        for width in [600, 1000] {
            for crashed in [false, true] {
                window.set_crashed(crashed);
                for height in (440..=900).step_by(20) {
                    window.window().set_size(PhysicalSize::new(width, height));
                    screen.settle();
                    let end = screen.find("Search YouTube Music").expect("the search").max_y();
                    let tops = ["Northern Lights", "Pause"].map(|name| screen.find(name).map(|place| place.min_y()));
                    assert!(tops.iter().flatten().all(|top| *top >= end), "{tops:?}, {end}: {width}x{height}");
                    seen[usize::from(tops[1].is_some())] += 1;
                }
            }
        }
        assert!(seen[0] > 0 && seen[1] > 0, "{seen:?}");
    }

    #[test]
    fn typing_goes_on_after_another_app() {
        in_each_alone(|layout| {
            let screen = alone(layout);
            let active = |on| {
                screen.window.window().dispatch_event(WindowEvent::WindowActiveChanged(on));
                screen.settle();
            };
            active(true);
            screen.window.window().dispatch_event(WindowEvent::PointerExited);
            screen.key("/");
            screen.key("a");
            screen.settle();
            active(false);
            active(true);
            screen.key("b");
            assert_eq!(screen.window.get_field_text(), "ab");
            screen.key(Key::Escape);
            assert_eq!(screen.key(" "), "pause");
        });
    }

    #[test]
    fn a_double_click_in_the_corners_menu_picks_once() {
        in_each_alone(|layout| {
            let screen = alone(layout);
            screen.window.on_set_normalize(tells(&screen.heard, "normalize"));
            for name in ["Search", "Settings"] {
                screen.click_on("Menu");
                let (x, y) = screen.spot(name);
                screen.click(x, y);
                update_timers_and_animations();
                assert!(!screen.click(x, y).contains("normalize"), "{name}");
                screen.wait(301);
                if name == "Search" {
                    screen.key("k");
                    assert_eq!(screen.window.get_field_text(), "k");
                    screen.key(Key::Escape);
                }
            }
            assert!(screen.window.get_settings());
        });
    }

    #[test]
    fn errors_stay_clear_of_the_track_alone() {
        in_each_alone(|layout| {
            let screen = alone(layout);
            let window = &screen.window;
            window.set_crashed(true);
            window.set_update_version("9".into());
            let title = "A very long name of a song that goes on and on and on, with Somebody Else";
            let error = "Something is wrong".to_owned();
            let changed = changed::CURRENT | changed::ERROR | changed::UNDO;
            screen.hear(&Snapshot {
                error,
                changed,
                ..Snapshot { undo: undoable("Song", false).undo, ..plays("a", title, "Somebody") }
            });
            for height in [440, 680] {
                window.window().set_size(PhysicalSize::new(600, height));
                screen.settle();
                let end = screen.find("Drift 9 is out").expect("the update").max_y();
                let first = poster_lines(title)[0].text.to_string();
                let under = match layout {
                    WindowLayout::Quiet => title,
                    WindowLayout::Poster => first.as_str(),
                    _ => "",
                };
                for name in [under, "Undo"].into_iter().filter(|name| !name.is_empty()) {
                    let top = screen.find(name).unwrap_or_else(|| panic!("no {name}")).min_y();
                    assert!(top >= end - 1.0, "{name} at {top}, not under {end}, {height}");
                }
            }
        });
    }

    #[test]
    fn the_one_line_keeps_its_search_in_a_low_window() {
        let screen = alone(WindowLayout::OneLine);
        screen.window.window().set_size(PhysicalSize::new(600, 440));
        screen.key("/");
        screen.key("s");
        screen.settle();
        let place = screen.find("Search YouTube Music").expect("the search");
        assert!(place.max_y() <= 440.0, "{place:?}");
        assert_eq!(screen.click_on("Search YouTube Music"), "submit s");
    }

    #[test]
    fn the_one_line_shows_its_status_with_the_keyboard_in_it_too() {
        let screen = alone(WindowLayout::OneLine);
        let window = &screen.window;
        let says = |status: &str| {
            screen.hear(&Snapshot { status: status.into(), changed: changed::STATUS, ..Snapshot::default() });
            screen.settle();
            screen.read()
        };
        let sizes = [(600, 440), (600, 500), (1100, 700)];
        for (width, height, above) in sizes.into_iter().flat_map(|(w, h)| ["", "undo", "lines"].map(|a| (w, h, a))) {
            let case = format!("{width}x{height} {above}");
            let lines = above == "lines";
            window.window().set_size(PhysicalSize::new(width, height));
            window.set_crashed(lines);
            window.set_update_version(if lines { "9" } else { "" }.into());
            let error = if lines { "Something is wrong" } else { "" }.to_owned();
            let undo = undoable("Song", false).undo.filter(|_| above == "undo");
            screen.hear(&Snapshot { error, undo, changed: changed::ERROR | changed::UNDO, ..Snapshot::default() });
            screen.key("/");
            screen.key("s");
            let without = says("");
            for status in ["Searching…", "Nothing found."] {
                let mut shown = says(status);
                let at = shown.iter().position(|(name, _)| name == status);
                let (_, place) = shown.remove(at.unwrap_or_else(|| panic!("no {status} in {case}")));
                assert!(place.min_y() >= 0.0 && place.max_x() <= width as f32, "{place:?}, {case}");
                // It moves nothing, and lies over nothing.
                assert_eq!(shown, without, "{case}");
                assert_eq!(shown.into_iter().find(|(_, other)| other.intersects(&place)), None, "{place:?}, {case}");
            }
            // Under the line, once the keyboard has left it.
            screen.key(Key::Escape);
            let shown = says("Searching…");
            let places: Vec<_> = shown.iter().filter(|(name, _)| name == "Searching…").map(|(_, at)| at).collect();
            assert_eq!(places.len(), 1, "{case}");
            let under = height as f32 * 0.27 + 80.0;
            assert!(lines || (places[0].min_y() - under).abs() < 1.0, "{places:?}, {case}");
        }
    }

    #[test]
    fn what_comes_late_leaves_the_pick() {
        let screen = alone(WindowLayout::OneLine);
        let weak = screen.window.as_weak();
        screen.window.on_suggest(move || suggest(&weak.upgrade().expect("the window"), &Snapshot::default()));
        screen.key("/");
        for key in ["c", "h", "i"] {
            screen.key(key);
        }
        let genres = vec![EngineSection { title: "Moods".into(), genres: vec![("Chill".into(), 7)] }];
        screen.hear(&Snapshot { genres: genres.into(), changed: changed::GENRES, ..Snapshot::default() });
        assert!(screen.find("Chill").is_some());
        assert_eq!(screen.key(Key::Return), "submit chi");
    }

    #[test]
    fn a_song_from_outside_leaves_no_field_over_the_track() {
        in_each_alone(|layout| {
            let screen = alone(layout);
            let window = &screen.window;
            screen.key("/");
            screen.key("q");
            screen.hear(&Snapshot { results: songs("r"), changed: changed::RESULTS, ..Snapshot::default() });
            screen.settle();
            window.window().dispatch_event(WindowEvent::PointerExited);
            // As a drift:// link does.
            screen.hear(&Snapshot { changed: changed::RESULTS, ..Snapshot::default() });
            screen.settle();
            assert_eq!((window.get_section(), screen.key(" ").as_str()), (Section::Track, "pause"));
            if layout == WindowLayout::Poster {
                assert!(screen.find("LIGHTS").is_some());
            }
            screen.key(Key::Escape);
            assert_eq!(window.get_section(), Section::UpNext);
        });
    }

    #[test]
    fn a_long_title_stays_in_its_place_in_quiet() {
        let screen = alone(WindowLayout::Quiet);
        let window = &screen.window;
        window.window().set_size(PhysicalSize::new(600, 440));
        window.set_crashed(true);
        window.set_update_version("9".into());
        let title = "A very long name of a song that goes on and on and on, with Somebody Else and more, live from a very large hall";
        let error = "Something is wrong".to_owned();
        let changed = changed::CURRENT | changed::ERROR;
        screen.hear(&Snapshot { error, changed, ..plays("a", title, "Somebody") });
        window.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(300.0, 5.0) });
        screen.settle();
        screen.settle();
        let end = screen.find("Drift 9 is out").expect("the update").max_y() as usize;
        let place = screen.find(title).expect("the title");
        assert!(place.min_y() as usize >= end && place.max_y() < 440.0, "{place:?}");
        // No letter is drawn between the line and the title's place, and some are in it.
        let shot = window.window().take_snapshot().expect("a picture");
        let row = |y: usize| &shot.as_slice()[y * 600 + 40..y * 600 + 560];
        let plain = |y: usize| row(y).iter().all(|pixel| *pixel == row(end + 1)[0]);
        assert!((end + 1..place.min_y() as usize).all(plain));
        assert!(!(place.min_y() as usize..place.max_y() as usize).all(plain));
    }

    #[test]
    fn the_one_lines_pick_is_kept_as_the_room_changes() {
        let error = |text: &str| Snapshot { error: text.into(), changed: changed::ERROR, ..Snapshot::default() };
        let screen = alone(WindowLayout::OneLine);
        let window = &screen.window;
        window.window().set_size(PhysicalSize::new(600, 440));
        screen.hear(&error("Something is wrong"));
        screen.key("/");
        screen.key("s");
        screen.settle();
        let offered = window.get_offered();
        assert!(offered < 5, "{offered}");
        assert!(screen.find("Search YouTube Music").expect("the search").max_y() <= 440.0);
        for _ in 0..5 {
            screen.key(Key::DownArrow);
        }
        // The error goes by itself, and there is room for more.
        screen.hear(&error(""));
        screen.settle();
        // Slint takes the line away as it next goes through the window, to draw it.
        screen.read();
        assert!(window.get_offered() > offered);
        assert_eq!(window.get_offer_pick(), window.get_offered());
        screen.hear(&error("Something is wrong"));
        screen.settle();
        screen.read();
        assert_eq!(window.get_offer_pick(), window.get_offered());
        assert_eq!(screen.key(Key::Return), "submit s");
    }

    #[test]
    fn a_picked_song_that_goes_gives_its_place_to_no_other() {
        let screen = alone(WindowLayout::OneLine);
        let window = &screen.window;
        let late = Snapshot {
            likes: songs("bcdefgh"),
            most_played: songs("cbh"),
            changed: changed::MOST_PLAYED,
            ..Snapshot::default()
        };
        // The fifth is pushed out: nothing is picked, and with something typed the search is.
        screen.key("/");
        update_timers_and_animations();
        for _ in 0..4 {
            screen.key(Key::DownArrow);
        }
        screen.hear(&late);
        assert_eq!((window.get_offer_pick(), screen.key(Key::Return).as_str()), (-1, ""));
        screen.key(Key::DownArrow);
        assert_eq!(screen.key(Key::Return), "liked c");
        screen.key("/");
        screen.key("s");
        for _ in 0..4 {
            screen.key(Key::DownArrow);
        }
        screen.hear(&late);
        assert_eq!(screen.key(Key::Return), "submit s");
        // Before anything is picked, the first is, also when it is another one.
        window.set_field_text("".into());
        screen.key(Key::Escape);
        screen.key("/");
        update_timers_and_animations();
        screen.hear(&Snapshot { most_played: songs("h"), likes: songs("h"), ..late });
        assert_eq!(screen.key(Key::Return), "liked h");
    }

    #[test]
    fn escape_on_the_track_goes_to_up_next_at_once() {
        in_each_alone(|layout| {
            let screen = alone(layout);
            let window = &screen.window;
            screen.hear(&Snapshot { results: songs("r"), changed: changed::RESULTS, ..Snapshot::default() });
            screen.show(Section::Track);
            window.invoke_focus_content();
            screen.key(Key::Escape);
            assert_eq!(window.get_section(), Section::UpNext);
        });
    }

    #[test]
    fn the_poster_leaves_room_for_the_menus_button() {
        let screen = alone(WindowLayout::Poster);
        screen.hear(&plays("a", "Supercalifragilistic", "Somebody"));
        for width in [600, 1000] {
            screen.window.window().set_size(PhysicalSize::new(width, 680));
            screen.settle();
            let (word, menu) =
                (screen.find("SUPERCALIFRAGILISTIC").expect("it"), screen.find("Menu").expect("the menu"));
            assert!(word.max_x() <= menu.min_x(), "{word:?} {menu:?}");
        }
    }

    #[test]
    fn a_window_opens_again_on_the_track_when_its_page_is_gone() {
        OffScreen::start();
        let app = demo();
        app.settings.lock().set(LAYOUT, "quiet");
        for (last, opens) in
            [(Section::Artist, Section::Track), (Section::UpNext, Section::UpNext), (Section::Liked, Section::Liked)]
        {
            app.tab.set((last, 0));
            app.show();
            assert_eq!(app.window().expect("the window").get_section(), opens, "{last:?}");
            app.window.take();
        }
        uninstall();
    }

    #[test]
    fn quiet_shows_its_buttons_under_the_mouse() {
        let screen = alone(WindowLayout::Quiet);
        let window = screen.window.window();
        window.dispatch_event(WindowEvent::PointerExited);
        screen.settle();
        screen.settle();
        assert_eq!(screen.find("Pause"), None);
        window.dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(300.0, 200.0) });
        screen.settle();
        screen.settle();
        assert_eq!(screen.click_on("Pause"), "pause");
        // The bar along the bottom seeks.
        assert_eq!(screen.click(300.0, 556.0), "seek-to 100");
    }

    #[test]
    fn the_posters_letters_seek() {
        let screen = alone(WindowLayout::Poster);
        let place = screen.find("LIGHTS").expect("the second word");
        // Eight letters come before these six.
        let heard = screen.click(place.min_x() + 1.0, place.center().y);
        let at: i32 = heard.strip_prefix("seek-to ").and_then(|at| at.parse().ok()).expect("a seek");
        assert!((114..=116).contains(&at), "{at}");
    }

    #[test]
    fn the_posters_letters_fill_between_the_seconds() {
        let screen = alone(WindowLayout::Poster);
        let window = &screen.window;
        // A letter a second.
        let changed = changed::POSITION | changed::DURATION | changed::PLAYING;
        let at = |position, playing| Snapshot { position, duration: 14, playing, changed, ..Snapshot::default() };
        let place = screen.find("NORTHERN").expect("the first word");
        let fill = window.global::<Theme>().get_progress().to_argb_u8();
        // How far the colour has got, in pixels.
        let filled = || {
            let shot = window.window().take_snapshot().expect("a picture");
            let width = shot.width() as usize;
            let rows = shot.as_slice().chunks(width).take(place.max_y() as usize).skip(place.min_y() as usize);
            let is_filled =
                |pixel: &slint::Rgba8Pixel| (pixel.r, pixel.g, pixel.b) == (fill.red, fill.green, fill.blue);
            rows.filter_map(|row| row.iter().rposition(is_filled)).max().unwrap_or(0)
        };
        let after = |ms: u64| {
            (0..ms / 50).for_each(|_| screen.wait(50));
            filled()
        };
        screen.hear(&at(2, true));
        let start = filled();
        let (half, most) = (after(500), after(400));
        assert!(start < half && half < most, "{start} {half} {most}");
        // It waits for the next second, and goes on from there without a step back.
        let (end, stalled) = (after(200), after(3000));
        assert_eq!(end, stalled);
        screen.hear(&at(3, true));
        assert!(filled().abs_diff(end) <= 1);
        // A pause holds it within the second, and it goes on from there.
        let paused = after(500);
        screen.hear(&at(3, false));
        assert_eq!(after(2000), paused);
        screen.hear(&at(3, true));
        assert!(after(100).abs_diff(paused) < 15 && after(300) > paused);
        // A seek shows at once, back too.
        screen.hear(&at(1, true));
        assert!(filled() < start);
    }

    #[test]
    fn a_long_title_has_four_lines_on_the_poster() {
        let text = |title: &str| poster_lines(title).iter().map(|line| line.text.to_string()).collect::<Vec<_>>();
        assert_eq!(text("Second  Sunrise"), ["SECOND", "SUNRISE"]);
        assert_eq!(text("a b c d e f g h"), ["A B", "C D", "E F", "G H"]);
        assert_eq!(text("Тихая ночь"), ["ТИХАЯ", "НОЧЬ"]);
        assert!(text(" ").is_empty());
        let lines = poster_lines("one two three four five six");
        assert!(lines.len() <= POSTER_LINES && lines[0].from == 0.0 && lines[lines.len() - 1].to == 1.0);
        assert!(lines.windows(2).all(|two| two[0].to == two[1].from));
    }

    #[test]
    fn the_one_line_plays_what_it_offers() {
        let screen = alone(WindowLayout::OneLine);
        let window = &screen.window;
        let titles = || window.get_suggestions().iter().map(|row| row.id.to_string()).collect::<Vec<_>>();
        screen.key("/");
        update_timers_and_animations();
        // Those played most come first, then the others liked.
        assert_eq!(titles(), ["c", "b", "d", "e", "f"]);
        screen.key(Key::DownArrow);
        assert_eq!(screen.key(Key::Return), "liked b");
        assert_eq!(window.get_section(), Section::Track);
        // A mood, the first that fits; then nothing does, and it is searched for.
        screen.key("/");
        screen.key("h");
        screen.key("i");
        screen.key("l");
        assert_eq!(screen.key(Key::Return), "genre 7");
        screen.key("/");
        screen.key("q");
        screen.key("q");
        assert_eq!((titles().len(), screen.key(Key::Return).as_str()), (0, "submit qq"));
        // With something typed, the search comes last.
        window.set_field_text("".into());
        screen.key("c");
        assert_eq!(screen.click_on("Search YouTube Music"), "submit c");
    }

    #[test]
    fn slash_and_ctrl_f_go_to_the_search_field() {
        let screen = Screen::new();
        let window = &screen.window;
        window.on_toggle_like(says(&screen.heard, "like"));
        for (held, key) in [(None, "/"), (Some(Key::Control), "f"), (Some(Key::Control), "l")] {
            // Outside the field H likes the track; in it, it is a letter.
            assert_eq!(screen.key("h"), "like", "before {key}");
            if let Some(held) = held {
                window.window().dispatch_event(WindowEvent::KeyPressed { text: held.into() });
            }
            assert_eq!(screen.key(key), "");
            if let Some(held) = held {
                window.window().dispatch_event(WindowEvent::KeyReleased { text: held.into() });
            }
            // The key itself isn't typed.
            assert_eq!((screen.key("h").as_str(), window.get_field_text().as_str()), ("", "h"), "{key}");
            window.set_field_text("".into());
            screen.key(Key::Escape);
        }
        assert_eq!(window.get_section(), Section::UpNext);
    }

    #[test]
    fn my_playlist_plays_again_from_home() {
        let screen = Screen::new();
        let window = &screen.window;
        window.on_submit(tells(&screen.heard, "submit"));
        screen.show(Section::Home);
        assert_eq!(screen.find("Play my playlist"), None);
        let playlist_url = "https://music.youtube.com/playlist?list=PLx".to_owned();
        screen.hear(&Snapshot { playlist_url, changed: changed::PLAYLIST_URL, ..Snapshot::default() });
        let heard = screen.click_on("Play my playlist");
        assert_eq!(heard, "submit https://music.youtube.com/playlist?list=PLx");
        assert_eq!(window.get_section(), Section::UpNext);
        // It isn't in the way of a search.
        assert_eq!(window.get_field_text(), "");
    }

    #[test]
    fn the_settings_have_what_the_keys_do() {
        let screen = Screen::new();
        let window = &screen.window;
        window.on_set_normalize(tells(&screen.heard, "normalize"));
        window.on_set_discord(tells(&screen.heard, "discord"));
        window.on_next_browser(says(&screen.heard, "browser"));
        window.on_report_bug(says(&screen.heard, "report"));
        window.on_reload_themes(says(&screen.heard, "themes"));
        window.on_quit(says(&screen.heard, "quit"));
        // High enough for all of them.
        window.window().set_size(PhysicalSize::new(600, 1200));
        assert_eq!(screen.click_on("Settings"), "themes");
        assert!(window.get_settings());
        assert_eq!(screen.click_on("Level the loudness of tracks"), "normalize true");
        assert_eq!(screen.click_on("Show the track in Discord"), "discord false");
        assert_eq!(screen.click_on("Sign in"), "browser");
        screen.hear(&Snapshot { cookies: "Firefox".to_owned(), changed: changed::COOKIES, ..Snapshot::default() });
        assert!(screen.find("Signed in through Firefox").is_some());
        assert_eq!(screen.click_on("Another browser or none"), "browser");
        assert_eq!(
            (screen.click_on("Report a bug"), screen.click_on("Quit")),
            ("report".to_owned(), "quit".to_owned())
        );
        assert_eq!(screen.click_on("Keyboard shortcuts"), "");
        assert_eq!((window.get_settings(), window.get_help()), (false, true));
    }

    #[test]
    fn the_player_is_there_on_every_page() {
        let screen = Screen::new();
        let window = &screen.window;
        window.on_toggle_pause(says(&screen.heard, "pause"));
        window.on_next(says(&screen.heard, "next"));
        window.on_previous(says(&screen.heard, "previous"));
        window.on_dislike(says(&screen.heard, "dislike"));
        window.on_toggle_like(says(&screen.heard, "like"));
        window.on_set_repeat(tells(&screen.heard, "repeat"));
        window.on_open_liked(says(&screen.heard, "covers"));
        let current = Track::new("x", "A song", "Somebody");
        copy(window, &Snapshot { current, has_previous: true, likes: songs("a"), ..Snapshot::default() }, true);
        for (width, height) in [(600, 440), (859, 560), (860, 560), (1600, 900)] {
            window.window().set_size(PhysicalSize::new(width, height));
            for section in [Section::Home, Section::UpNext, Section::Liked] {
                window.set_section(section);
                screen.settle();
                let case = format!("{section:?} at {width}x{height}");
                // The liked songs' covers are asked for as they show, whatever opened them.
                assert_eq!(screen.heard.take().len(), usize::from(section == Section::Liked), "{case}");
                let buttons =
                    ["Never play this track again", "Previous track", "Play", "Next track", "Like this track"];
                let heard = buttons.map(|name| screen.click_on(name));
                assert_eq!(heard, ["dislike", "previous", "pause", "next", "like"], "{case}");
                assert_eq!(screen.click_on("Repeat this track"), "repeat true", "{case}");
                // In order, none over another, and all in the window.
                let ends = ["Repeat this track", "Mute", "Volume", "Mini player"];
                let mut right = 0.0;
                for name in buttons.into_iter().chain(ends) {
                    let name = if name == "Mute" { "Unmute" } else { name };
                    let place = screen.find(name).unwrap_or_else(|| panic!("{name}: {case}"));
                    assert!(place.min_x() >= right && place.min_y() >= height as f32 - 96.0, "{name}: {case}");
                    right = place.max_x();
                }
                assert!(right <= width as f32 - 16.0, "{case}");
            }
            // The track opens Up next.
            screen.click(30.0, height as f32 - 37.0);
            assert_eq!(window.get_section(), Section::UpNext);
            screen.settle();
        }
    }

    #[test]
    fn covers_are_made_anew_on_a_screen_of_another_scale() {
        let screen = Screen::new();
        let window = &screen.window;
        window.on_rescaled(says(&screen.heard, "rescaled"));
        let cover = Arc::new(Cover { side: 96, rgba: vec![255; 96 * 96 * 4] });
        let view = Snapshot {
            upcoming: songs("a"),
            row_covers: Arc::new([("a".to_owned(), Arc::clone(&cover))].into()),
            cover: Some(("x".to_owned(), cover)),
            ..Snapshot::default()
        };
        let sides = || {
            copy(window, &view, true);
            let row = window.get_upcoming().row_data(0).expect("a row");
            [row.cover, window.get_small_cover(), window.get_cover()].map(|picture| picture.size().width)
        };
        assert_eq!(sides(), [36, 52, 220]);
        window.window().dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
        screen.settle();
        assert_eq!(screen.heard.take().join(", "), "rescaled");
        assert_eq!(sides(), [54, 78, 330]);
    }

    /// The moods and genres, "Chill" alone, and whether more are on their way.
    fn chill(loading_genres: bool) -> Snapshot {
        let moods = EngineSection { title: "Moods & moments".to_owned(), genres: vec![("Chill".to_owned(), 0)] };
        Snapshot { genres: Arc::new(vec![moods]), loading_genres, changed: changed::GENRES, ..Snapshot::default() }
    }

    #[test]
    fn the_second_press_of_a_double_click_does_nothing_on_the_tab_that_opened() {
        let screen = Screen::new();
        let window = &screen.window;
        window.on_play_likes(says(&screen.heard, "likes"));
        window.on_play_liked(tells(&screen.heard, "liked"));
        window.on_play_genre(tells(&screen.heard, "genre"));
        window.on_play_similar(tells(&screen.heard, "similar"));
        window.on_play_playlist(tells(&screen.heard, "playlist"));
        // High enough for the first moods.
        window.window().set_size(PhysicalSize::new(600, 640));
        let view = Snapshot {
            upcoming: songs(&"abcdefgh".repeat(4)),
            likes: songs("abcdefgh"),
            results: songs("abcdefgh"),
            playlists: Arc::new(vec![drift_core::Playlist::default(); 8]),
            genres: chill(false).genres,
            ..home("abcdefgh")
        };
        copy(window, &view, true);

        // "See all" gives way to the liked songs.
        screen.show(Section::Home);
        assert_eq!((screen.click_on("See all"), screen.click(200.0, row(1))), (String::new(), String::new()));
        assert_eq!(window.get_section(), Section::Liked);
        screen.settle();
        assert!(screen.click(200.0, row(1)).starts_with("liked "));
        screen.show(Section::Liked);
        assert_eq!((screen.click_on("Play all").as_str(), window.get_section()), ("likes", Section::UpNext));

        // What starts playing from Home gives way to Up next's rows.
        for (name, heard) in [("Song a, Artist", "liked a"), ("Play all", "likes"), ("Chill", "genre 0")] {
            screen.show(Section::Home);
            let (x, y) = screen.spot(name);
            assert_eq!((screen.click(x, y).as_str(), screen.click(x, y).as_str()), (heard, ""), "{name}");
            assert_eq!(window.get_section(), Section::UpNext);
            // Nor does a press that began in that time, however long it is held.
            screen.press(x, y);
            screen.settle();
            assert_eq!(screen.release(x, y), "", "{name}");
            // A row or one of its buttons is there.
            assert_ne!(screen.click(x, y), "", "{name}");
        }

        // Every change starts the wait afresh, by a key or the app too, and so does one of the results' tabs.
        screen.key("f");
        screen.wait(200);
        screen.key("f");
        screen.wait(200);
        assert_eq!(screen.click(200.0, row(1)), "");
        screen.wait(101);
        assert_eq!(screen.click(200.0, row(1)), "play 1");
        window.set_tab(0);
        screen.show(Section::Results);
        window.set_tab(1);
        assert_eq!(screen.click(200.0, row(1)), "");
        screen.settle();
        assert!(screen.click(200.0, row(1)).starts_with("playlist "));

        // The menu, the player and the wheel aren't held up.
        for (name, section) in [("Home", Section::Home), ("Liked", Section::Liked), ("Up next", Section::UpNext)] {
            screen.click_on(name);
            assert_eq!(window.get_section(), section);
        }
        assert_eq!(screen.click_on("Mini player"), "shrink");
        let position = LogicalPosition::new(200.0, row(1));
        let wheel = WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -480.0 };
        window.window().dispatch_event(wheel);
        assert_eq!(screen.click(200.0, row(1)), "");
        screen.wait(1000);
        assert_eq!(screen.click(200.0, row(1)), "play 11");
    }

    #[test]
    fn a_press_just_after_the_moods_came_does_nothing() {
        let screen = Screen::new();
        screen.window.on_play_genre(tells(&screen.heard, "genre"));
        copy(&screen.window, &Snapshot { upcoming: songs("abcdefgh"), ..home("abc") }, true);
        screen.show(Section::Home);
        screen.hear(&chill(false));
        assert_eq!(screen.click_on("Chill"), "");
        screen.wait(301);
        assert_eq!(screen.click_on("Chill"), "genre 0");

        // Up next has nothing to do with them.
        screen.settle();
        screen.hear(&chill(true));
        assert_eq!(screen.click(200.0, row(1)), "play 1");
    }

    #[test]
    fn home_shows_what_there_is() {
        let screen = Screen::new();
        let window = &screen.window;
        window.on_play_likes(says(&screen.heard, "likes"));
        for (language, [songs, play_all, see_all, moods, hint, loads]) in [
            (
                "en",
                [
                    "Your most played",
                    "Play all",
                    "See all",
                    "Moods and genres",
                    "Press H or the heart while a track plays to keep it here",
                    "Loading moods and genres…",
                ],
            ),
            (
                "ru",
                [
                    "Чаще всего играют",
                    "Включить все",
                    "Показать все",
                    "Настроения и жанры",
                    "Нажмите H или сердечко, пока играет трек, и он останется здесь",
                    "Загружаю настроения и жанры…",
                ],
            ),
        ] {
            translated(&window.global::<Tr>(), language);
            // With the menu's names and without.
            for (width, height, menu, across) in [(1000, 680, 208, 4), (720, 560, 64, 2), (600, 440, 64, 2)] {
                window.window().set_size(PhysicalSize::new(width, height));
                for ids in ["", "abc", "abcdefgh"] {
                    let case = format!("{} songs at {width}x{height}, {language}", ids.len());
                    copy(window, &Snapshot { genres: chill(false).genres, ..home(ids) }, true);
                    screen.show(Section::Home);
                    let seen = screen.read();
                    let says = |text: &str| seen.iter().any(|(name, _)| name == text);
                    assert_eq!([says(songs), says(play_all), says(see_all)], [!ids.is_empty(); 3], "{case}");
                    assert_eq!(says(hint), ids.is_empty(), "{case}");

                    // In order, each as wide as the next, none over another or over the window's edge.
                    // The smallest window has the last two under its edge.
                    let in_sight = if height == 440 { 6 } else { 8 };
                    let names = ids.chars().take(in_sight).map(|id| format!("Song {id}, Artist"));
                    let places: Vec<_> =
                        names.map(|name| screen.find(&name).unwrap_or_else(|| panic!("{name}: {case}"))).collect();
                    for (i, place) in places.iter().enumerate() {
                        let room = (width - menu - 40 - 14) as f32;
                        let share = (room - 8.0 * (across - 1) as f32) / across as f32;
                        let left = (menu + 20) as f32 + (share + 8.0) * (i % across) as f32;
                        assert!((place.min_x() - left).abs() < 1.0, "{place:?}: {case}");
                        assert!((place.width() - share).abs() < 1.0, "{place:?}: {case}");
                        assert_eq!(place.min_y(), places[0].min_y() + 56.0 * (i / across) as f32, "{case}");
                    }
                    // The first moods are in view without scrolling, in a window of the usual size.
                    if height == 680 {
                        assert!(says(moods), "{case}");
                        let mood = screen.find("Chill").expect("a mood");
                        assert!(mood.max_y() <= 680.0 - 96.0 - 8.0, "{mood:?}: {case}");
                        // More of them on their way move nothing, and it says so.
                        assert!(!says(loads), "{case}");
                        screen.hear(&chill(true));
                        assert!(screen.find(loads).is_some(), "{case}");
                        assert_eq!(screen.find("Chill"), Some(mood), "{case}");
                        screen.settle();
                    }

                    if !ids.is_empty() {
                        assert_eq!(screen.click_on(play_all), "likes", "{case}");
                        assert_eq!(window.get_section(), Section::UpNext);
                        screen.show(Section::Home);
                        assert_eq!(screen.click_on(see_all), "");
                        assert_eq!(window.get_section(), Section::Liked);
                    }
                }
            }
        }
    }

    #[test]
    fn home_songs_keep_their_pictures() {
        let screen = Screen::new();
        let cover = |id: &str| (id.to_owned(), Arc::new(Cover { side: 1, rgba: vec![255; 4] }));
        let with = |ids: &str, covers: &[&str], changed: u32| Snapshot {
            row_covers: Arc::new(covers.iter().map(|id| cover(id)).collect()),
            changed,
            ..home(ids)
        };
        let rows = || screen.window.get_most_played().iter().collect::<Vec<_>>();
        copy(&screen.window, &with("abc", &["a", "b"], 0), true);
        let before = rows();
        assert_eq!(before.iter().map(|row| row.has_cover).collect::<Vec<_>>(), [true, true, false]);

        screen.hear(&with("bac", &["a", "b"], changed::MOST_PLAYED));
        let after = rows();
        assert_eq!((&after[0], &after[1]), (&before[1], &before[0]));

        screen.hear(&with("bac", &["a", "b", "c"], changed::ROW_COVERS));
        let last = rows();
        assert_eq!(last[..2], after[..2]);
        assert_eq!((last[2].id.as_str(), last[2].has_cover), ("c", true));
        // So do the liked songs and the search's, as covers come.
        let lists = |covers: &[&str], changed: u32| Snapshot {
            likes: songs("ab"),
            results: songs("ab"),
            ..with("bac", covers, changed)
        };
        let shown = || (screen.window.get_likes(), screen.window.get_results());
        screen.hear(&lists(&["a"], changed::LIKES | changed::RESULTS));
        let (likes, results) = shown();
        let first = (likes.row_data(0), results.row_data(0));
        assert!(first.0.as_ref().is_some_and(|row| row.has_cover) && first.1.as_ref().is_some_and(|row| row.has_cover));
        screen.hear(&lists(&["a", "b"], changed::ROW_COVERS));
        assert!(shown() == (likes.clone(), results.clone()) && (likes.row_data(0), results.row_data(0)) == first);
        assert!(likes.row_data(1).is_some_and(|row| row.has_cover));
        assert!(results.row_data(1).is_some_and(|row| row.has_cover));
        // One that goes takes its picture along.
        screen.hear(&with("bac", &["a"], changed::ROW_COVERS));
        assert_eq!(rows().iter().map(|row| row.has_cover).collect::<Vec<_>>(), [false, true, false]);
    }

    /// A song playing, and this artist's card: a top song, sung with another, the release "r" and the similar "UCb".
    fn card(name: &str) -> Snapshot {
        let tile = |id: &str, title: &str| Tile {
            id: id.to_owned(),
            title: title.to_owned(),
            details: "2024".to_owned(),
            picture: format!("https://p/{id}"),
        };
        let artist = Artist {
            name: name.to_owned(),
            details: "20.1M monthly audience".to_owned(),
            photo: "https://p/photo".to_owned(),
            playlist: "RDAOx".to_owned(),
            songs: vec![Track::new("t", "Top", "Artist & Other"), Track::new("u", "Second", name)],
            releases: vec![tile("r", "Album")],
            similar: vec![tile("UCb", "Other")],
        };
        Snapshot {
            current: Track::new("v", "Song", "Artist"),
            likes: Arc::new(vec![Track::new("l", "Liked song", "Its artist")]),
            upcoming: songs("abcdefgh"),
            artist: Some(Arc::new(artist)),
            changed: changed::ARTIST,
            ..Snapshot::default()
        }
    }

    /// The same without the card.
    fn no_card() -> Snapshot {
        Snapshot { artist: None, ..card("") }
    }

    /// The callbacks of artists' cards.
    fn hear_artists(screen: &Screen<MainWindow>) {
        let (window, heard) = (&screen.window, &screen.heard);
        let named = |what: &'static str| {
            let tell = tells::<String>(heard, what);
            move |id: SharedString, name: SharedString| tell(format!("{id} {name}"))
        };
        window.on_open_artist_of(named("artist of"));
        window.on_open_artist(named("artist"));
        window.on_open_found_artist(tells(heard, "found artist"));
        window.on_close_artist(says(heard, "close"));
        window.on_toggle_artist_like(says(heard, "like artist"));
        window.on_play_artist(says(heard, "play artist"));
        window.on_play_artist_song(tells(heard, "song"));
        window.on_play_release(tells(heard, "release"));
        window.on_play_liked(tells(heard, "liked"));
        window.on_clear_results(says(heard, "clear"));
    }

    #[test]
    fn an_artists_name_opens_their_card() {
        let screen = Screen::new();
        let window = &screen.window;
        hear_artists(&screen);
        copy(window, &no_card(), true);
        // In the player, by the mouse or by A, which also goes back to Up next.
        assert_eq!(screen.click_on("Open the artist Artist"), "artist of v Artist");
        assert_eq!(window.get_section(), Section::Artist);
        assert_eq!((screen.key("a").as_str(), window.get_section()), ("", Section::UpNext));
        assert_eq!((screen.key("ф").as_str(), window.get_section()), ("artist of v Artist", Section::Artist));

        // On a liked song, whose row plays it everywhere else.
        screen.show(Section::Liked);
        let (x, y) = screen.spot("Open the artist Its artist");
        assert_eq!((screen.click(x + 200.0, y).as_str(), window.get_section()), ("liked l", Section::UpNext));
        screen.show(Section::Liked);
        assert_eq!((screen.click(x, y).as_str(), window.get_section()), ("artist of l Its artist", Section::Artist));

        // With no track there is no name.
        copy(window, &Snapshot::default(), true);
        screen.show(Section::UpNext);
        assert_eq!((screen.key("a").as_str(), window.get_section()), ("", Section::UpNext));
    }

    #[test]
    fn an_artist_text_splits_into_names() {
        let split = |text: &str| -> Vec<(String, String)> {
            singers(text).iter().map(|s| (s.before.into(), s.name.into())).collect()
        };
        for text in ["9mice, Егор Крид, тёмный принц & madk1d", "Кино", "AC/DC", "R&B, x", ""] {
            assert_eq!(split(text).iter().map(|(before, name)| format!("{before}{name}")).collect::<String>(), text);
        }
        let names: Vec<_> = split("9mice, Егор Крид & madk1d").into_iter().map(|(_, name)| name).collect();
        assert_eq!(names, ["9mice", "Егор Крид", "madk1d"]);
        assert_eq!(split("R&B").len(), 1);
        for text in [", ", " & A", "A & "] {
            assert!(split(text).iter().all(|(_, name)| !name.is_empty()), "{text}");
        }
    }

    #[test]
    fn each_artist_of_a_song_opens_their_own_card() {
        let screen = Screen::new();
        let window = &screen.window;
        hear_artists(&screen);
        let four = "9mice, Егор Крид, тёмный принц & madk1d";
        let many = "Симфонический оркестр Московской филармонии, Государственный академический хор, Someone & Кино";
        for artist in [four, many] {
            let song = Track::new("v", "Jealous", artist);
            copy(window, &Snapshot { likes: Arc::new(vec![song.clone()]), current: song, ..no_card() }, true);
            let names: Vec<_> = window.get_singers().iter().map(|singer| singer.name).collect();
            assert_eq!(names.len(), 4);
            for section in [Section::UpNext, Section::Liked] {
                for name in &names {
                    screen.show(section);
                    // On the liked song, else in the player, which has less room for them.
                    let place = screen.find(&format!("Open the artist {name}")).expect("the name");
                    let widest = if section == Section::Liked { 480.0 } else { 194.0 };
                    assert!(place.width() >= 16.0 && place.max_x() <= widest, "{name}: {place:?}");
                    let middle = place.center();
                    assert_eq!(screen.click(middle.x, middle.y), format!("artist of v {name}"));
                    assert_eq!(window.get_section(), Section::Artist);
                }
            }
        }
        // A opens the first.
        screen.show(Section::UpNext);
        assert_eq!(screen.key("a"), "artist of v Симфонический оркестр Московской филармонии");
    }

    #[test]
    fn an_artists_card_plays_what_is_pressed() {
        let screen = Screen::new();
        let window = &screen.window;
        hear_artists(&screen);
        window.window().set_size(PhysicalSize::new(600, 1000));
        copy(window, &card("Artist"), true);
        for (name, heard) in [
            ("Play Artist", "play artist"),
            ("Play radio like Top", "song t"),
            ("Play radio like Second", "song u"),
            ("Album, 2024", "release r"),
        ] {
            screen.show(Section::Artist);
            assert_eq!((screen.click_on(name).as_str(), window.get_section()), (heard, Section::UpNext), "{name}");
        }
        // Only what others sing on names them.
        let singers: Vec<_> = window.get_card_songs().iter().map(|song| song.details).collect();
        assert_eq!(singers, ["Artist & Other", ""]);

        // Another's card takes this one's place, and the second press of a double click does nothing on it.
        screen.show(Section::Artist);
        let (x, y) = screen.spot("Other, 2024");
        assert_eq!((screen.click(x, y).as_str(), window.get_section()), ("artist UCb Other", Section::Artist));
        screen.hear(&card("Other"));
        assert_eq!(screen.click(x, y), "");
        screen.wait(301);
        assert_eq!(screen.click(x, y), "artist UCb Other");

        // While it loads there is nothing to play.
        let loading = Artist { name: "Other".to_owned(), ..Artist::default() };
        screen.hear(&Snapshot { artist: Some(Arc::new(loading)), loading_artist: true, ..card("") });
        assert!(screen.find("Loading…").is_some());
        assert!(screen.find("Play Other").is_none());
    }

    #[test]
    fn closing_the_card_goes_back_to_where_it_was_opened() {
        let screen = Screen::new();
        let window = &screen.window;
        hear_artists(&screen);
        for section in [Section::UpNext, Section::Liked, Section::Home] {
            copy(window, &no_card(), true);
            screen.show(section);
            screen.key("a");
            screen.hear(&card("Artist"));
            // Seeing it again from the menu doesn't make it its own way back.
            let place = screen.in_menu("Artist").center();
            screen.click(place.x, place.y);
            assert_eq!(window.get_section(), Section::Artist);
            assert_eq!((screen.key("\u{1b}").as_str(), window.get_section()), ("close", section), "{section:?}");
            // One that couldn't be loaded goes by itself.
            screen.settle();
            screen.key("a");
            screen.hear(&card("Artist"));
            screen.hear(&no_card());
            assert_eq!(window.get_section(), section, "{section:?}");
        }
        // So does the cross, which is only there beside the artist's name.
        screen.show(Section::Liked);
        screen.key("a");
        screen.hear(&card("Artist"));
        assert_eq!((screen.click_on("Close the artist").as_str(), window.get_section()), ("close", Section::Liked));
        assert!(screen.find("Close the artist").is_none());
        screen.settle();

        // From the search it goes back to the results, and Esc once more closes those.
        let found = |id: &str| Tile { id: id.to_owned(), title: id.to_owned(), ..Tile::default() };
        let artists = Arc::new(vec![found("UCa"), found("UCb")]);
        let results = Snapshot { results: songs("ab"), artists, changed: changed::RESULTS, ..no_card() };
        screen.hear(&results);
        assert_eq!((window.get_section(), window.get_tab()), (Section::Results, 0));
        // The arrows go through the three tabs, and an empty one has nothing to pick.
        screen.key(Key::RightArrow);
        assert_eq!((window.get_tab(), screen.key("\n").as_str()), (1, ""));
        for _ in 0..2 {
            screen.key(Key::RightArrow);
        }
        screen.key(Key::DownArrow);
        assert_eq!((window.get_tab(), window.get_picked()), (2, 1));
        assert_eq!((screen.key("\n").as_str(), window.get_section()), ("found artist 1", Section::Artist));
        screen.hear(&Snapshot { changed: changed::ARTIST, ..card("UCb") });
        assert_eq!((screen.key("\u{1b}").as_str(), window.get_section()), ("close", Section::Results));
        assert_eq!(window.get_tab(), 2);
        assert_eq!((screen.key("\u{1b}").as_str(), window.get_section()), ("clear", Section::UpNext));
    }

    /// A search that found these songs, and so many playlists and artists.
    fn found(ids: &str, playlists: usize, artists: usize) -> Snapshot {
        let playlist = |n| drift_core::Playlist { title: format!("Playlist {n}"), ..drift_core::Playlist::default() };
        let artist = |n| Tile { title: format!("Singer {n}"), ..Tile::default() };
        Snapshot {
            results: songs(ids),
            playlists: Arc::new((0..playlists).map(playlist).collect()),
            artists: Arc::new((0..artists).map(artist).collect()),
            changed: changed::RESULTS,
            ..Snapshot::default()
        }
    }

    /// The callbacks of the search and its results.
    fn hear_results(screen: &Screen<MainWindow>) {
        let (window, heard) = (&screen.window, &screen.heard);
        window.on_submit(tells(heard, "search"));
        window.on_play_similar(tells(heard, "song"));
        window.on_play_playlist(tells(heard, "playlist"));
        window.on_open_found_artist(tells(heard, "artist"));
    }

    #[test]
    fn a_results_tab_without_rows_has_nothing_to_pick() {
        let screen = Screen::new();
        let window = &screen.window;
        hear_results(&screen);
        for (view, there, back, plays) in [
            (found("ab", 0, 0), Key::RightArrow, Key::LeftArrow, "song 0"),
            (found("", 2, 0), Key::LeftArrow, Key::RightArrow, "playlist 0"),
            (found("", 2, 0), Key::RightArrow, Key::LeftArrow, "playlist 0"),
        ] {
            window.set_tab(0);
            window.set_field_text("".into());
            screen.hear(&view);
            screen.key(there);
            let empty = (Section::Results, window.get_tab());
            screen.key(Key::DownArrow);
            assert_eq!(screen.key("\n"), "", "{empty:?}");
            assert_eq!((window.get_section(), window.get_tab()), empty);
            // Up gives the keyboard to the search field, as from the first row, and Down takes it back.
            screen.key(Key::UpArrow);
            screen.key("q");
            assert_eq!(window.get_field_text(), "q", "{empty:?}");
            screen.key(Key::DownArrow);
            assert_eq!(screen.key("\n"), "", "{empty:?}");
            screen.key(back);
            assert_eq!((screen.key("\n").as_str(), window.get_section()), (plays, Section::UpNext));
        }
    }

    #[test]
    fn the_picked_result_is_a_row_of_the_open_tab() {
        let screen = Screen::new();
        let window = &screen.window;
        hear_results(&screen);
        let press = |keys: &[Key]| keys.iter().for_each(|key| drop(screen.key(*key)));
        let pick_last_song = || {
            window.set_tab(0);
            window.invoke_focus_content();
            screen.hear(&found("abcdefghijklmnopqrst", 0, 10));
            press(&[Key::DownArrow; 22]);
            assert_eq!(window.get_picked(), 19);
        };
        pick_last_song();
        assert_eq!(screen.key("\n"), "song 19");

        // Past the empty tab there are fewer rows, and the picked one is in sight.
        pick_last_song();
        press(&[Key::RightArrow, Key::DownArrow]);
        screen.settle();
        press(&[Key::RightArrow]);
        screen.settle();
        assert!(screen.find("Singer 9").is_some());
        assert_eq!(screen.key("\n"), "artist 9");
        pick_last_song();
        press(&[Key::RightArrow, Key::RightArrow, Key::UpArrow]);
        assert_eq!(screen.key("\n"), "artist 8");

        // The playlists come while their tab has the keyboard.
        pick_last_song();
        press(&[Key::RightArrow, Key::DownArrow]);
        screen.hear(&found("abcdefghijklmnopqrst", 10, 10));
        assert_eq!(screen.key("\n"), "playlist 9");

        // From the empty tab Up goes to the search field at once.
        pick_last_song();
        press(&[Key::RightArrow, Key::UpArrow]);
        screen.key("q");
        assert_eq!(window.get_field_text(), "q");
    }

    #[test]
    fn liked_artists_open_their_cards() {
        let screen = Screen::new();
        let window = &screen.window;
        hear_artists(&screen);
        let liked = |names: &[&str]| {
            let artist = |name: &&str| Tile {
                id: format!("UC{name}"),
                title: (*name).to_owned(),
                picture: format!("https://p/{name}"),
                ..Tile::default()
            };
            Arc::new(names.iter().map(artist).collect::<Vec<_>>())
        };
        let five = ["One", "Two", "Three", "Four", "Five"];
        let view = Snapshot { liked_artists: liked(&five), changed: changed::LIKED_ARTISTS, ..no_card() };
        copy(window, &view, true);
        for name in five {
            screen.show(Section::Liked);
            assert_eq!(screen.click_on(name), format!("artist UC{name} {name}"));
            assert_eq!(window.get_section(), Section::Artist);
        }
        // Four in a row where there is room, else two, and the songs under them.
        for (width, row) in
            [(1000, ["One", "Four", "Five", "Liked song"]), (600, ["One", "Two", "Three", "Liked song"])]
        {
            window.window().set_size(PhysicalSize::new(width, 560));
            copy(window, &view, true);
            screen.show(Section::Liked);
            let [first, last, next, song] = row.map(|name| screen.spot(name));
            assert!(first.1 == last.1 && last.0 > first.0 && next.1 > first.1 && song.1 > next.1, "{width}");
        }
        let [one, song] = ["One", "Liked song"].map(|name| screen.spot(name));
        assert_eq!((screen.click(song.0, song.1).as_str(), window.get_section()), ("liked l", Section::UpNext));

        // A photo that comes leaves the tile in its place, also between a press and the release.
        let cover = Arc::new(Cover { side: 1, rgba: vec![255; 4] });
        let pictures = Arc::new(HashMap::from([(("https://p/One".to_owned(), net::ROW_COVER), cover)]));
        screen.show(Section::Liked);
        let position = LogicalPosition::new(one.0, one.1);
        let button = PointerEventButton::Left;
        window.window().dispatch_event(WindowEvent::PointerPressed { position, button });
        screen.hear(&Snapshot { pictures, changed: changed::PICTURES, ..view.clone() });
        window.window().dispatch_event(WindowEvent::PointerReleased { position, button });
        assert_eq!(screen.heard.take(), ["artist UCOne One"]);
        assert!(window.get_liked_artists().row_data(0).is_some_and(|artist| artist.has_cover));

        // Without liked songs there is no radio from them, and without either only how to like one.
        let none = Arc::new(Vec::new());
        screen.hear(&Snapshot { likes: Arc::clone(&none), changed: changed::LIKES, ..view });
        screen.show(Section::Liked);
        assert!(screen.find("Play all").is_none() && screen.find("One").is_some());
        screen.hear(&Snapshot { likes: none, changed: changed::LIKED_ARTISTS, ..no_card() });
        assert_eq!(window.get_likes().row_count(), 0);
    }

    #[test]
    fn the_heart_on_a_card_likes_the_artist() {
        let screen = Screen::new();
        let window = &screen.window;
        hear_artists(&screen);
        copy(window, &card("Artist"), true);
        screen.show(Section::Artist);
        assert_eq!(screen.click_on("Like this artist"), "like artist");
        // It fills, and nothing else changes: the card is still there to be pressed.
        screen.hear(&Snapshot { artist_liked: true, changed: changed::LIKED_ARTISTS, ..card("Artist") });
        assert_eq!(screen.click_on("Remove this artist from Liked"), "like artist");
        assert_eq!((screen.click_on("Play Artist").as_str(), window.get_section()), ("play artist", Section::UpNext));
        // No heart until it is known whose card it is.
        screen.hear(&Snapshot { loading_artist: true, ..card("Artist") });
        screen.show(Section::Artist);
        assert!(screen.find("Like this artist").is_none() && screen.find("Remove this artist from Liked").is_none());
    }

    #[test]
    fn a_long_name_leaves_the_rest_its_place() {
        let screen = Screen::new();
        let window = &screen.window;
        let name = "Симфонический оркестр Московской филармонии";
        let artists = Arc::new(vec![Tile { title: "Someone".to_owned(), ..Tile::default() }]);
        copy(window, &Snapshot { artists, ..card(name) }, true);
        for language in ["en", "ru"] {
            translated(&window.global::<Tr>(), language);
            let i18n = I18n::new(language);
            for (width, menu) in [(600, 64.0), (720, 64.0), (1000, 208.0)] {
                window.window().set_size(PhysicalSize::new(width, 560));
                let place = |name: &str| screen.find(&i18n.tr(name)).unwrap_or_else(|| panic!("{name}, {language}"));
                let item = |name: &str| screen.in_menu(&i18n.tr(name));
                // Under the others in the menu, and as wide.
                screen.show(Section::Results);
                let places = ["Home", "Up next", "Liked", "Search results", name, "Settings"].map(item);
                assert!(
                    places.windows(2).all(|two| two[0].max_y() <= two[1].min_y()),
                    "{places:?}, {language}, {width}"
                );
                assert!(places[4].max_x() < menu, "{places:?}, {language}, {width}");
                let chips = ["Songs", "Playlists", "Artists"].map(place);
                assert!(chips.windows(2).all(|two| two[0].max_x() <= two[1].min_x()), "{chips:?}, {language}, {width}");
                // And over the card, with the cross.
                screen.show(Section::Artist);
                assert!(place("Close the artist").max_x() <= width as f32 - 20.0, "{language}, {width}");
            }
        }
    }

    #[test]
    fn a_card_keeps_its_pictures() {
        let screen = Screen::new();
        let window = &screen.window;
        let with = |urls: &[&str]| {
            let side = |url: &str| if url.ends_with("photo") { PHOTO } else { net::ROW_COVER };
            let cover = Arc::new(Cover { side: 1, rgba: vec![255; 4] });
            let picture = |url: &&str| (((*url).to_owned(), side(url)), Arc::clone(&cover));
            let pictures = Arc::new(urls.iter().map(picture).collect());
            Snapshot { pictures, changed: changed::PICTURES, ..card("Artist") }
        };
        copy(window, &with(&["https://p/r"]), true);
        let release = |window: &MainWindow| window.get_card_releases().row_data(0).expect("a release");
        let before = release(window);
        assert_eq!((before.has_cover, window.get_card_has_photo()), (true, false));
        screen.hear(&with(&["https://p/r", "https://p/photo", "https://p/UCb"]));
        assert_eq!(release(window), before);
        assert!(window.get_card_has_photo());
        assert!(window.get_card_similar().row_data(0).is_some_and(|other| other.has_cover));
    }

    // The middles of the buttons on Up next's rows and of the undo bar's, in a Screen's window.
    const FIRST: f32 = 434.0;
    const HEART: f32 = 466.0;
    const CROSS: f32 = 498.0;
    const UNDO: (f32, f32) = (520.0, 428.0);
    /// The mini player's button, at the player's right end.
    const MINI_PLAYER: (f32, f32) = (566.0, 523.0);

    /// The middle of a row in Up next. The undo bar lies over the seventh.
    fn row(row: u8) -> f32 {
        112.0 + 48.0 * f32::from(row) + 24.0
    }

    type Heard = Rc<RefCell<Vec<String>>>;

    /// A callback with nothing to say but that it was called.
    fn says(heard: &Heard, what: &'static str) -> impl Fn() + 'static {
        let heard = Rc::clone(heard);
        move || heard.borrow_mut().push(what.to_owned())
    }

    /// A callback and what it was called with.
    fn tells<T: std::fmt::Display>(heard: &Heard, what: &'static str) -> impl Fn(T) + 'static {
        let heard = Rc::clone(heard);
        move |value| heard.borrow_mut().push(format!("{what} {value}"))
    }

    /// Text in this language.
    fn translated(tr: &Tr, language: &str) {
        let i18n = I18n::new(language);
        let texts = i18n.clone();
        tr.on_translate(move |text, _| texts.tr(&text).into());
        tr.on_translate_arg(move |text, value, _| arg(&i18n.tr(&text), &[&value]).into());
        tr.set_revision(tr.get_revision() + 1);
    }

    /// Text as it is in the source.
    fn untranslated(tr: &Tr) {
        tr.on_translate(|text, _| text);
        tr.on_translate_arg(|text, value, _| arg(&text, &[&value]).into());
    }

    /// A window off screen, and what its callbacks heard.
    struct Screen<W> {
        window: W,
        clock: Rc<Cell<Duration>>,
        heard: Heard,
    }

    impl Screen<MainWindow> {
        /// The full window with a menu, 600 px wide, on Up next.
        fn new() -> Self {
            Self::laid_out(WindowLayout::Menu)
        }

        /// The same in the classic layout.
        fn classic() -> Self {
            Self::laid_out(WindowLayout::Classic)
        }

        fn laid_out(layout: WindowLayout) -> Self {
            let clock = OffScreen::start();
            let window = MainWindow::new().expect("a window off screen");
            put_layout(&window, layout);
            window.window().set_size(PhysicalSize::new(600, 560));
            window.set_section(Section::UpNext);
            window.show().expect("shown off screen");
            window.invoke_focus_content();

            let heard = Heard::default();
            let hears = |what: &'static str| tells::<SharedString>(&heard, what);
            let (first, heart, cross, play) = (hears("first"), hears("heart"), hears("cross"), hears("play"));
            window.on_play_next(move |id, _| first(id));
            window.on_like_queued(heart);
            window.on_remove_queued(move |id, _| cross(id));
            window.on_play_queued(move |row| play(row.to_string().into()));
            window.on_undo(says(&heard, "undo"));
            window.on_shrink(says(&heard, "shrink"));
            window.on_latin(|text| latin(&text));
            untranslated(&window.global::<Tr>());
            let screen = Self { window, clock, heard };
            screen.settle();
            screen
        }

        /// Opens a tab as the app does, and waits until it takes presses.
        fn show(&self, section: Section) {
            self.window.set_section(section);
            self.settle();
        }

        fn settle(&self) {
            update_timers_and_animations();
            self.wait(301);
        }

        /// Until the lyrics have gone to their line.
        fn glide(&self) {
            for _ in 0..20 {
                self.wait(16);
            }
        }

        fn hear(&self, view: &Snapshot) {
            copy(&self.window, view, false);
            update_timers_and_animations();
        }
    }

    impl Screen<MiniWindow> {
        /// The mini player, with a track of 200 seconds in it.
        fn mini() -> Self {
            let clock = OffScreen::start();
            let window = MiniWindow::new().expect("a window off screen");
            window.window().set_size(PhysicalSize::new(360, 100));
            window.show().expect("shown off screen");
            window.invoke_focus_content();

            let heard = Heard::default();
            window.on_toggle_pause(says(&heard, "pause"));
            window.on_next(says(&heard, "next"));
            window.on_previous(says(&heard, "previous"));
            window.on_dislike(says(&heard, "dislike"));
            window.on_undo(says(&heard, "undo"));
            window.on_toggle_like(says(&heard, "like"));
            window.on_seek(tells(&heard, "seek"));
            window.on_seek_to(tells(&heard, "seek-to"));
            window.on_change_volume(tells(&heard, "change-volume"));
            window.on_set_volume(tells(&heard, "volume"));
            window.on_set_normalize(tells(&heard, "normalize"));
            window.on_set_repeat(tells(&heard, "repeat"));
            window.on_quit(says(&heard, "quit"));
            window.on_expand(tells(&heard, "expand"));
            window.on_latin(|text| latin(&text));
            untranslated(&window.global::<Tr>());
            let current = Track::new("a", "Song", "Artist");
            let view = Snapshot { current, duration: 200, volume: 70, normalize: true, ..Snapshot::default() };
            copy_mini(&window, &view, true);
            Self { window, clock, heard }
        }

        fn hear(&self, view: &Snapshot) {
            copy_mini(&self.window, view, false);
            update_timers_and_animations();
        }
    }

    impl<W: ComponentHandle> Screen<W> {
        fn click(&self, x: f32, y: f32) -> String {
            self.press(x, y);
            self.release(x, y)
        }

        /// What a screen reader would find in sight: each thing's name and where it is.
        fn read(&self) -> Vec<(String, LogicalRect)> {
            let mut found = Vec::new();
            let root = ItemRc::new_root(WindowInner::from_pub(self.window.window()).component());
            root.visit_descendants(|item| {
                if item.is_accessible() && item.is_visible() {
                    let name = item.accessible_string_property(AccessibleStringProperty::Label).unwrap_or_default();
                    let place = item.geometry();
                    let corner = item.map_to_window(place.origin);
                    found.push((name.into(), LogicalRect::new(corner, place.size)));
                }
                ControlFlow::<()>::Continue(())
            });
            found
        }

        /// Where the button or text of this name is, if it is in sight.
        fn find(&self, name: &str) -> Option<LogicalRect> {
            self.read().into_iter().find(|(label, _)| label == name).map(|(_, place)| place)
        }

        /// The same in the menu, which comes after the page, whose name may be there too.
        fn in_menu(&self, name: &str) -> LogicalRect {
            let named = self.read().into_iter().rfind(|(label, place)| label == name && place.min_x() == 12.0);
            named.unwrap_or_else(|| panic!("no {name} in the menu")).1
        }

        /// The Glass layout's menu at the side, inside its panel.
        fn in_glass(&self, name: &str) -> LogicalRect {
            let named = self.read().into_iter().rfind(|(label, place)| label == name && place.min_x() == 24.0);
            named.unwrap_or_else(|| panic!("no {name} in the glass' menu")).1
        }

        /// The middle of it.
        fn spot(&self, name: &str) -> (f32, f32) {
            let middle = self.find(name).unwrap_or_else(|| panic!("no {name}")).center();
            (middle.x, middle.y)
        }

        fn click_on(&self, name: &str) -> String {
            let (x, y) = self.spot(name);
            self.click(x, y)
        }

        fn press(&self, x: f32, y: f32) {
            let position = LogicalPosition::new(x, y);
            let window = self.window.window();
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        }

        fn release(&self, x: f32, y: f32) -> String {
            let position = LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            self.window.window().dispatch_event(WindowEvent::PointerReleased { position, button });
            self.heard.take().join(", ")
        }

        fn key(&self, text: impl Into<SharedString>) -> String {
            let text = text.into();
            self.window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            self.window.window().dispatch_event(WindowEvent::KeyReleased { text });
            self.heard.take().join(", ")
        }

        /// A key held down until it repeats.
        fn hold(&self, text: impl Into<SharedString>) -> String {
            let text = text.into();
            self.window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            self.repeat(text)
        }

        /// The repeats and the release of a key that went down in another window.
        fn repeat(&self, text: impl Into<SharedString>) -> String {
            let text = text.into();
            self.window.window().dispatch_event(WindowEvent::KeyPressRepeated { text: text.clone() });
            self.window.window().dispatch_event(WindowEvent::KeyReleased { text });
            self.heard.take().join(", ")
        }

        fn ctrl(&self, text: &str) -> String {
            let control = SharedString::from(Key::Control);
            self.window.window().dispatch_event(WindowEvent::KeyPressed { text: control.clone() });
            let heard = self.key(text);
            self.window.window().dispatch_event(WindowEvent::KeyReleased { text: control });
            heard
        }

        fn drag(&self, from: (f32, f32), to: (f32, f32)) -> String {
            let window = self.window.window();
            let button = PointerEventButton::Left;
            let (from, to) = (LogicalPosition::new(from.0, from.1), LogicalPosition::new(to.0, to.1));
            window.dispatch_event(WindowEvent::PointerMoved { position: from });
            window.dispatch_event(WindowEvent::PointerPressed { position: from, button });
            window.dispatch_event(WindowEvent::PointerMoved { position: to });
            window.dispatch_event(WindowEvent::PointerReleased { position: to, button });
            self.heard.take().join(", ")
        }

        fn wait(&self, ms: u64) {
            self.clock.set(self.clock.get() + Duration::from_millis(ms));
            update_timers_and_animations();
        }
    }

    /// A song was taken out of Up next, or disliked.
    fn undoable(title: &str, disliked: bool) -> Snapshot {
        let undo = Some(Undo { title: title.to_owned(), disliked });
        Snapshot { upcoming: songs("abcdefgh"), undo, changed: changed::UNDO, ..Snapshot::default() }
    }

    /// A track of 200 seconds with this many lines of lyrics, one every two seconds from the second one on.
    fn sung(lines: usize, line: Option<usize>) -> Snapshot {
        let text = |i: usize| if i == 2 { String::new() } else { format!("Line {i}") };
        let lyrics = Lyrics {
            lines: (0..lines).map(text).collect(),
            starts: (0..lines).map(|i| 2.0 + 2.0 * i as f64).collect(),
            source: "Source: X".into(),
        };
        Snapshot {
            current: Track::new("a", "Song", "Artist"),
            duration: 200,
            lyrics: LyricsState::Found(Arc::new(lyrics)),
            lyrics_line: line,
            changed: changed::CURRENT | changed::DURATION | changed::LYRICS | changed::LYRICS_LINE,
            ..Snapshot::default()
        }
    }

    /// The layouts with the page of the lyrics: the terminal and the palette have them as rows.
    fn with_pages() -> impl Iterator<Item = WindowLayout> {
        let rows = |layout: &WindowLayout| matches!(layout, WindowLayout::Terminal | WindowLayout::Palette);
        LAYOUTS.into_iter().map(|(_, layout)| layout).filter(move |layout| !rows(layout))
    }

    #[test]
    fn w_opens_the_lyrics_in_every_layout_with_pages() {
        let screen = Screen::classic();
        let window = &screen.window;
        window.on_show_lyrics(tells(&screen.heard, "lyrics"));
        for layout in with_pages() {
            window.set_layout(layout);
            let rest = if staged(layout) { Section::Track } else { Section::UpNext };
            screen.show(rest);
            screen.hear(&sung(5, Some(1)));
            screen.heard.take();
            // On the Russian layout too, and held down it opens them once.
            assert_eq!(
                (screen.hold("ц").as_str(), window.get_section()),
                ("lyrics true", Section::Lyrics),
                "{layout:?}"
            );
            screen.settle();
            assert!(screen.find("Line 1").is_some() && screen.find("Source: X").is_some(), "{layout:?}");
            assert_eq!(window.get_section(), Section::Lyrics);
            assert_eq!((screen.key("w").as_str(), window.get_section()), ("lyrics false", rest), "{layout:?}");
            screen.settle();
            assert!(screen.find("Line 1").is_none(), "{layout:?}");
        }
    }

    #[test]
    fn the_lyrics_open_from_the_tabs_and_the_menus() {
        let screen = Screen::classic();
        for layout in [WindowLayout::Classic, WindowLayout::Menu, WindowLayout::Quiet] {
            screen.window.set_layout(layout);
            screen.hear(&sung(5, None));
            screen.show(if staged(layout) { Section::Track } else { Section::UpNext });
            if staged(layout) {
                screen.click_on("Menu");
                screen.settle();
            }
            screen.click_on("Lyrics");
            assert_eq!(screen.window.get_section(), Section::Lyrics, "{layout:?}");
        }
    }

    #[test]
    fn the_lyrics_are_in_the_glass_menu_of_any_width() {
        for (width, height) in [(600, 440), (800, 440), (1000, 680)] {
            std::thread::spawn(move || {
                let screen = glazed(width, height);
                screen.hear(&sung(5, Some(1)));
                screen.show(Section::UpNext);
                screen.click_on("Lyrics");
                screen.settle();
                assert_eq!(screen.window.get_section(), Section::Lyrics);
                assert!(screen.find("Line 1").is_some());
            })
            .join()
            .unwrap_or_else(|_| panic!("at {width}"));
        }
    }

    #[test]
    fn the_terminal_s_cursor_follows_the_lyrics() {
        let (screen, seen) = terminal_with(sung(60, Some(1)));
        let window = &screen.window;
        window.on_show_lyrics(tells(&screen.heard, "lyrics"));
        let line = tells(&screen.heard, "line");
        window.on_play_line(move |id, row| line(format!("{row} of {id}")));
        let sing = |line| tell(&screen, &seen, Snapshot { changed: changed::LYRICS_LINE, ..sung(60, line) });
        assert_eq!((screen.hold("ц").as_str(), window.get_section()), ("lyrics true", Section::Lyrics));
        screen.settle();
        assert_eq!(picked(window), "Line 1");
        // The blank line is passed over, and one far off comes into sight.
        sing(Some(2));
        assert_eq!(picked(window), "Line 1");
        sing(Some(40));
        assert_eq!(picked(window), "Line 40");
        assert!(screen.find("Line 40").is_some() && screen.find("Line 41").is_some());
        // Moved by hand it stays there, until Enter plays from its line.
        screen.key("j");
        sing(Some(42));
        assert_eq!(picked(window), "Line 41");
        assert_eq!(screen.key(Key::Return), "line 41 of a");
        assert_eq!(window.get_section(), Section::Lyrics);
        sing(Some(43));
        assert_eq!(picked(window), "Line 43");
        // The song starts over.
        sing(None);
        assert_eq!(picked(window), "Line 0");
        assert!(screen.find("Line 0").is_some());
        // Without times there is nowhere to seek, and the rows say why there are no lyrics.
        let mut untimed = sung(5, None);
        if let LyricsState::Found(lyrics) = &mut untimed.lyrics {
            Arc::make_mut(lyrics).starts.clear();
        }
        tell(&screen, &seen, untimed);
        screen.settle();
        assert_eq!((picked(window).as_str(), screen.key(Key::Return).as_str()), ("Line 0", ""));
        tell(&screen, &seen, Snapshot { lyrics: LyricsState::Missing, ..sung(0, None) });
        assert!(window.get_rows().iter().any(|row| row.title == "YouTube Music has no lyrics for this track"));
        assert_eq!((screen.key("w").as_str(), window.get_section()), ("lyrics false", Section::UpNext));
    }

    fn lyrics_on_the_way() -> Snapshot {
        Snapshot { lyrics: LyricsState::Loading, ..sung(0, None) }
    }

    #[test]
    fn the_terminal_goes_to_the_line_as_the_lyrics_come() {
        let (screen, seen) = terminal_with(lyrics_on_the_way());
        let drawn = || (screen.settle(), screen.read(), screen.settle());
        screen.key("w");
        drawn();
        // For the next track too, though the cursor was moved in the one before.
        for _ in 0..2 {
            tell(&screen, &seen, lyrics_on_the_way());
            drawn();
            tell(&screen, &seen, sung(60, Some(30)));
            drawn();
            assert_eq!(picked(&screen.window), "Line 30");
            assert!(screen.find("Line 30").is_some() && screen.find("Line 33").is_some());
            tell(&screen, &seen, Snapshot { changed: changed::LYRICS_LINE, ..sung(60, Some(45)) });
            drawn();
            assert!(screen.find("Line 45").is_some());
            screen.key("j");
        }
    }

    #[test]
    fn the_terminal_opens_on_the_line_from_another_layout() {
        for before in [WindowLayout::Classic, WindowLayout::Menu, WindowLayout::Glass] {
            std::thread::spawn(move || {
                let screen = Screen::laid_out(before);
                let window = &screen.window;
                screen.hear(&sung(60, Some(40)));
                screen.show(Section::Lyrics);
                screen.read();
                put_layout(window, WindowLayout::Terminal);
                copy(window, &sung(60, Some(40)), true);
                screen.settle();
                screen.read();
                screen.settle();
                assert!(screen.find("Line 40").is_some() && screen.find("Line 43").is_some());
            })
            .join()
            .unwrap_or_else(|_| panic!("from {before:?}"));
        }
    }

    #[test]
    fn the_palette_goes_to_the_line_as_the_lyrics_come() {
        let palette = Palettes::new(lyrics_on_the_way());
        let screen = &palette.screen;
        let drawn = || (screen.settle(), screen.read(), screen.settle());
        palette.enter("Lyrics");
        drawn();
        for _ in 0..2 {
            palette.tell(lyrics_on_the_way());
            drawn();
            palette.tell(sung(60, Some(30)));
            drawn();
            assert_eq!(palette.picked(), "Line 30");
            assert!(screen.find("Line 30").is_some() && screen.find("Line 32").is_some());
            palette.tell(Snapshot { changed: changed::LYRICS_LINE, ..sung(60, Some(45)) });
            drawn();
            assert!(screen.find("Line 45").is_some());
            screen.key(Key::DownArrow);
        }
        palette.tell(Snapshot { lyrics: LyricsState::Failed, ..sung(0, None) });
        assert_eq!(palette.titles(), ["Couldn't load the lyrics. Go back and open them again."]);
        // Opened with the lyrics there already.
        palette.tell(sung(60, Some(30)));
        screen.key(Key::Escape);
        drawn();
        palette.enter("Lyrics");
        drawn();
        assert!(screen.find("Line 30").is_some() && screen.find("Line 32").is_some());
    }

    #[test]
    fn the_palette_lists_the_lyrics_while_they_are_open() {
        let palette = Palettes::new(sung(60, Some(1)));
        let (screen, window) = (&palette.screen, &palette.screen.window);
        window.on_show_lyrics(tells(&screen.heard, "lyrics"));
        let line = tells(&screen.heard, "line");
        window.on_play_line(move |id, row| line(format!("{row} of {id}")));
        let sing = |line| palette.tell(Snapshot { changed: changed::LYRICS_LINE, ..sung(60, line) });
        assert_eq!(palette.enter("Lyrics"), "lyrics true");
        assert_eq!((palette.crumb().as_str(), palette.picked().as_str()), ("Lyrics", "Line 1"));
        sing(Some(2));
        assert_eq!(palette.picked(), "Line 1");
        sing(Some(40));
        assert_eq!(palette.picked(), "Line 40");
        assert!(screen.find("Line 40").is_some() && screen.find("Line 41").is_some());
        // Moved by hand it stays there, until Enter plays from its line.
        screen.key(Key::DownArrow);
        sing(Some(42));
        assert_eq!(palette.picked(), "Line 41");
        screen.wait(301);
        assert_eq!(screen.key(Key::Return), "line 41 of a");
        sing(Some(43));
        assert_eq!((palette.crumb().as_str(), palette.picked().as_str()), ("Lyrics", "Line 43"));
        // The song starts over.
        sing(None);
        assert_eq!(palette.picked(), "Line 0");
        assert!(screen.find("Line 0").is_some());
        // What is typed finds a line.
        palette.write("line 5");
        assert_eq!(palette.titles()[..2], ["Line 5", "Line 50"]);
        assert_eq!(screen.key(Key::Escape), "lyrics false");
        assert_eq!((palette.crumb().as_str(), palette.picked().as_str()), ("", "Lyrics"));
    }

    #[test]
    fn a_line_pressed_plays() {
        let screen = Screen::new();
        let line = tells(&screen.heard, "line");
        screen.window.on_play_line(move |id, row| line(format!("{row} of {id}")));
        screen.show(Section::Lyrics);
        screen.hear(&sung(5, None));
        // They have just come, so a press may have been meant for something else.
        assert_eq!(screen.click_on("Line 3"), "");
        screen.settle();
        assert_eq!(screen.click_on("Line 3"), "line 3 of a");
        // Without times there is nowhere to seek.
        let mut view = sung(5, None);
        if let LyricsState::Found(lyrics) = &mut view.lyrics {
            Arc::make_mut(lyrics).starts.clear();
        }
        screen.hear(&view);
        screen.settle();
        assert_eq!(screen.click_on("Line 3"), "");
    }

    #[test]
    fn the_line_sung_stays_in_sight() {
        let screen = Screen::new();
        let sing = |line: Option<usize>| {
            screen.hear(&Snapshot { changed: changed::LYRICS_LINE, ..sung(60, line) });
            // The page goes there in a quarter of a second.
            screen.glide();
        };
        let line = |i: usize| sing(Some(i));
        let middle = |i: usize| screen.find(&format!("Line {i}")).map(|place| place.center().y);
        // Opened in the middle of the song.
        screen.hear(&sung(60, Some(30)));
        screen.show(Section::Lyrics);
        // The first frame makes the lines, and the next has them in place.
        screen.read();
        screen.wait(16);
        let y = middle(30).expect("the line in sight");
        assert!((150.0..400.0).contains(&y), "{y}");
        line(31);
        assert!(middle(31).is_some_and(|at| (at - y).abs() < 2.0), "{:?}", middle(31));
        // At the ends the page goes no further than its own.
        line(0);
        let first = middle(0).expect("the first line in sight");
        assert!(first < y - 50.0, "{first}");
        line(59);
        assert!(middle(59).is_some_and(|at| at > y + 50.0));
        // The song starts over, and its first line has yet to come.
        sing(None);
        // But for its letters, which are smaller while it isn't sung.
        assert!(middle(0).is_some_and(|at| (at - first).abs() < 3.0), "{:?}", middle(0));

        // Scrolled by hand it stays for five seconds, then goes on with the song.
        line(30);
        let position = LogicalPosition::new(300.0, 300.0);
        let wheel = WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: 300.0 };
        screen.window.window().dispatch_event(wheel);
        screen.wait(1000);
        let there = middle(24).expect("an earlier line in sight");
        line(31);
        assert_eq!(middle(24), Some(there));
        screen.wait(5001);
        line(32);
        assert!(middle(32).is_some_and(|at| (at - y).abs() < 2.0), "{:?}", middle(32));
    }

    /// The lyrics in this look, the window this large, line 20 of 40 being sung.
    fn looking(look: LyricsLook, width: u32, height: u32) -> Screen<MainWindow> {
        let screen = Screen::new();
        screen.window.window().set_size(PhysicalSize::new(width, height));
        screen.window.set_lyrics_look(look);
        let cover = Some(("a".into(), Arc::new(Cover { side: 4, rgba: vec![200; 64] })));
        let view = Snapshot { cover, ..sung(40, Some(20)) };
        screen.hear(&Snapshot { changed: view.changed | changed::COVER, ..view });
        screen.show(Section::Lyrics);
        screen.read();
        screen.wait(16);
        screen.glide();
        screen
    }

    /// Each test of a look has a thread of its own, as a platform is set once in each.
    fn in_each_look(run: fn(LyricsLook)) {
        for (name, look) in LYRICS_LOOKS {
            std::thread::spawn(move || run(look)).join().unwrap_or_else(|_| panic!("in {name}"));
        }
    }

    #[test]
    fn every_look_shows_the_line_being_sung() {
        in_each_look(|look| {
            let screen = looking(look, 600, 440);
            for (width, height) in [(600, 440), (1000, 680)] {
                screen.window.window().set_size(PhysicalSize::new(width, height));
                screen.read();
                screen.glide();
                let label = if look == LyricsLook::Poster { "20" } else { "Line 20" };
                let place = screen.find(label).unwrap_or_else(|| panic!("no line at {width}"));
                assert!(place.min_y() > 60.0 && place.max_y() < height as f32 - 96.0, "{width}: {place:?}");
                assert!(place.min_x() > 0.0 && place.max_x() <= width as f32, "{width}: {place:?}");
                // What comes next shows in all of them, and in focus nothing further does.
                assert!(screen.find("Line 21").is_some(), "{width}");
                let further = !matches!(look, LyricsLook::Focus | LyricsLook::Poster);
                assert_eq!(screen.find("Line 22").is_some(), further, "{width}");
            }
        });
    }

    #[test]
    fn focus_shows_the_rest_to_those_who_look() {
        let screen = looking(LyricsLook::Focus, 600, 560);
        assert!(screen.find("Line 24").is_none());
        let position = LogicalPosition::new(300.0, 300.0);
        let wheel = WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -60.0 };
        screen.window.window().dispatch_event(wheel);
        screen.wait(16);
        assert!(screen.find("Line 24").is_some());
        screen.wait(5001);
        assert!(screen.find("Line 24").is_none());
        // However far they went, the line being sung is back then.
        for _ in 0..6 {
            let wheel = WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: 120.0 };
            screen.window.window().dispatch_event(wheel);
            screen.wait(16);
        }
        assert!(screen.find("Line 20").is_none());
        screen.wait(5001);
        screen.glide();
        assert!(screen.find("Line 20").is_some_and(|line| (150.0..400.0).contains(&line.center().y)));
        // Before anybody sings the first line waits in the middle.
        screen.hear(&Snapshot { changed: changed::LYRICS_LINE, ..sung(40, None) });
        screen.glide();
        assert!(screen.find("Line 0").is_some_and(|first| (150.0..400.0).contains(&first.center().y)));
        assert!(screen.find("Line 1").is_none());
    }

    #[test]
    fn without_times_every_look_shows_all_the_lines() {
        in_each_look(|look| {
            let screen = looking(look, 600, 560);
            let mut view = sung(40, None);
            if let LyricsState::Found(lyrics) = &mut view.lyrics {
                Arc::make_mut(lyrics).starts.clear();
            }
            screen.hear(&view);
            screen.settle();
            screen.glide();
            for label in
                ["These lyrics come without times, so they don't follow the song", "Line 0", "Line 1", "Line 3"]
            {
                assert!(screen.find(label).is_some(), "{label}");
            }
        });
    }

    #[test]
    fn the_cover_is_beside_the_lyrics_where_there_is_room() {
        let screen = looking(LyricsLook::Cover, 1000, 680);
        let left = |look, width, height| {
            screen.window.set_lyrics_look(look);
            screen.window.window().set_size(PhysicalSize::new(width, height));
            screen.read();
            screen.glide();
            screen.find("Line 20").expect("the line").min_x()
        };
        assert!(left(LyricsLook::Cover, 1000, 680) > left(LyricsLook::List, 1000, 680) + 250.0);
        assert_eq!(left(LyricsLook::Cover, 600, 680), left(LyricsLook::List, 600, 680));
        assert_eq!(left(LyricsLook::Cover, 1000, 440), left(LyricsLook::List, 1000, 440));
    }

    #[test]
    fn the_poster_of_the_lyrics_is_never_small() {
        let screen = looking(LyricsLook::Poster, 600, 440);
        // As many lines as the poster has.
        let words = || Lyrics { lines: vec!["one two three four".into()], starts: vec![0.0], source: String::new() };
        for layout in with_pages() {
            screen.window.set_layout(layout);
            for (width, height) in [(600, 440), (600, 480), (600, 520), (720, 560), (1000, 680)] {
                screen.window.window().set_size(PhysicalSize::new(width, height));
                screen.hear(&Snapshot { lyrics: LyricsState::Found(Arc::new(words())), ..sung(1, Some(0)) });
                screen.read();
                screen.glide();
                let line = screen.find("FOUR").or_else(|| screen.find("one two three four"));
                let high = line.expect("the line").height();
                assert!(high >= 24.0, "{high} in {layout:?} at {width}x{height}");
            }
        }
    }

    #[test]
    fn the_poster_gives_way_to_the_list_on_the_line_being_sung() {
        let screen = looking(LyricsLook::Poster, 1246, 732);
        assert!(screen.find("20").is_some());
        // A tiling window manager makes it lower than Drift asks for, and the page is drawn anew.
        screen.window.window().set_size(PhysicalSize::new(618, 361));
        for _ in 0..3 {
            screen.read();
            screen.glide();
        }
        let line = screen.find("Line 20").expect("the line being sung");
        assert!((100.0..265.0).contains(&line.center().y), "{line:?}");
        screen.window.window().set_size(PhysicalSize::new(1246, 732));
        screen.read();
        assert!(screen.find("20").is_some() && screen.find("Line 20").is_none());
    }

    #[test]
    fn the_corners_menu_scrolls_in_a_low_window() {
        in_each_alone(|layout| {
            let screen = alone(layout);
            screen.window.window().set_size(PhysicalSize::new(600, 440));
            // With all the rows it can have.
            screen.window.set_results(model(vec![SongRow::default()]));
            screen.window.set_card_open(true);
            screen.window.set_card_name("Somebody".into());
            screen.show(Section::Lyrics);
            screen.click_on("Menu");
            screen.settle();
            let position = LogicalPosition::new(450.0, 300.0);
            let wheel = WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -300.0 };
            screen.window.window().dispatch_event(wheel);
            screen.settle();
            let last = screen.find("Keyboard shortcuts").expect("the last row");
            assert!(last.max_y() <= 440.0, "{last:?}");
            screen.click_on("Keyboard shortcuts");
            assert!(screen.find("Play or pause").is_some());
        });
    }

    #[test]
    fn the_lyrics_look_is_picked_in_settings_and_kept() {
        OffScreen::start();
        let app = demo();
        app.show();
        let window = app.window().expect("the full window");
        assert_eq!(window.get_lyrics_look(), LyricsLook::List, "the list comes first");
        window.set_section(Section::Lyrics);
        update_timers_and_animations();
        for (name, look, side) in
            [("poster", LyricsLook::Poster, 960), ("cover", LyricsLook::Cover, 260), ("wall", LyricsLook::Wall, 0)]
        {
            window.invoke_set_lyrics_look(look);
            assert_eq!((window.get_lyrics_look(), app.settings.lock().string(LYRICS_LOOK).as_str()), (look, name));
            assert_eq!(window.get_lyrics_cover().size().width, side, "{name}");
            assert_eq!(window.get_verse().row_count() > 0, look == LyricsLook::Poster, "{name}");
        }
        // The cover is made as the page opens, and goes with it.
        window.invoke_set_lyrics_look(LyricsLook::Poster);
        for (section, side) in [(Section::Home, 0), (Section::Lyrics, 960)] {
            window.set_section(section);
            update_timers_and_animations();
            assert_eq!(window.get_lyrics_cover().size().width, side, "{section:?}");
        }
        app.window.take();
        app.show();
        assert_eq!(app.window().expect("another window").get_lyrics_look(), LyricsLook::Poster);
        app.settings.lock().set(LYRICS_LOOK, "gone");
        assert_eq!(lyrics_look(&app.settings.lock()), LyricsLook::List);
        uninstall();
    }

    #[test]
    fn the_page_says_why_there_are_no_lyrics() {
        let screen = Screen::new();
        screen.show(Section::Lyrics);
        assert!(screen.find("Nothing is playing").is_some());
        for (lyrics, note) in [
            (LyricsState::Loading, "Loading…"),
            (LyricsState::Missing, "YouTube Music has no lyrics for this track"),
            (LyricsState::Failed, "Couldn't load the lyrics. Press W twice to try again."),
        ] {
            screen.hear(&Snapshot { lyrics, ..sung(0, None) });
            assert!(screen.find(note).is_some(), "{note}");
        }
        screen.hear(&sung(3, None));
        assert!(screen.find("Line 0").is_some());
        // Another track's.
        screen.hear(&Snapshot { lyrics: LyricsState::Loading, ..sung(0, None) });
        assert!(screen.find("Line 0").is_none() && screen.find("Loading…").is_some());
    }

    #[test]
    fn a_press_just_after_the_list_moved_does_nothing() {
        let screen = Screen::new();
        let click = |x: f32, y: f32| screen.click(x, y);
        let wait = |ms: u64| screen.wait(ms);
        let queue = |ids: &str| {
            screen.hear(&Snapshot { upcoming: songs(ids), changed: changed::UPCOMING, ..Snapshot::default() });
        };
        copy(&screen.window, &Snapshot { upcoming: songs("abcdefgh"), ..Snapshot::default() }, true);

        // A double click on the cross takes out one song, two clicks at a normal pace two.
        assert_eq!(click(CROSS, row(1)), "cross b");
        queue("acdefgh");
        assert_eq!(click(CROSS, row(1)), "");
        wait(301);
        assert_eq!(click(CROSS, row(1)), "cross c");
        queue("adefgh");
        wait(301);

        // The track ended, and the list moved up just before the press. Moving again starts the wait afresh.
        queue("defgh");
        assert_eq!((click(FIRST, row(1)), click(HEART, row(1))), (String::new(), String::new()));
        assert_eq!(click(200.0, row(1)), "play 1");
        wait(200);
        queue("efgh");
        wait(200);
        assert_eq!(click(CROSS, row(1)), "");
        wait(101);
        assert_eq!(click(FIRST, row(1)), "first f");

        // Songs added at the end move nothing, and neither does a like.
        queue("efghijklm");
        assert_eq!(click(HEART, row(1)), "heart f");
        screen.hear(&Snapshot {
            upcoming: songs("efghijklm"),
            likes: songs("f"),
            changed: changed::LIKES,
            ..Snapshot::default()
        });
        assert_eq!(click(HEART, row(1)), "heart f");

        // With the last song gone from the end, the row above comes under the mouse, its song the same as before.
        let position = LogicalPosition::new(CROSS, row(1));
        screen.window.window().dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.0,
            delta_y: -2000.0,
        });
        wait(1000);
        assert_eq!(click(CROSS, row(6)), "cross m");
        queue("efghijkl");
        assert_eq!(click(CROSS, row(6)), "");
        wait(301);
        assert_eq!(click(CROSS, row(6)), "cross l");
    }

    #[test]
    fn the_undo_bar_shows_for_eight_seconds() {
        let screen = Screen::new();
        let undone = Snapshot { undo: None, ..undoable("", false) };

        // A window just built shows no old one.
        copy(&screen.window, &undoable("Song", false), true);
        assert_eq!((screen.key("z"), screen.click(UNDO.0, UNDO.1)), (String::new(), "play 6".to_owned()));

        screen.hear(&undoable("Song", false));
        screen.wait(7900);
        assert_eq!((screen.key("z"), screen.click(UNDO.0, UNDO.1)), ("undo".to_owned(), "undo".to_owned()));
        screen.wait(200);
        assert_eq!((screen.key("z"), screen.click(UNDO.0, UNDO.1)), (String::new(), "play 6".to_owned()));

        // A newer one has eight seconds of its own, even if it says the same.
        screen.hear(&undoable("Song", false));
        screen.wait(5000);
        screen.hear(&undoable("Song", false));
        screen.wait(7900);
        assert_eq!(screen.key("z"), "undo");
        screen.wait(200);
        assert_eq!(screen.key("z"), "");

        // Other changes leave it be, and it goes once undone or with another radio.
        screen.hear(&undoable("Song", false));
        screen.hear(&Snapshot { changed: changed::POSITION, ..undone.clone() });
        assert_eq!(screen.key("z"), "undo");
        screen.hear(&undone);
        assert_eq!((screen.key("z"), screen.click(UNDO.0, UNDO.1)), (String::new(), "play 6".to_owned()));
    }

    #[test]
    fn the_undo_bar_keeps_its_clicks_and_the_list_the_rest() {
        let screen = Screen::new();
        copy(&screen.window, &undoable("", false), true);
        assert_eq!(screen.click(CROSS, row(6)), "cross g");

        // It comes up under the mouse: the second press of a double click on the cross undoes nothing.
        screen.hear(&Snapshot {
            upcoming: songs("abcdefh"),
            changed: changed::UNDO | changed::UPCOMING,
            ..undoable(&"A long title ".repeat(20), false)
        });
        assert_eq!(screen.click(CROSS, row(6)), "");
        screen.wait(301);
        assert_eq!(screen.click(CROSS, row(6)), "undo");
        assert_eq!(screen.click(100.0, row(6)), "");
        assert_eq!(screen.click(100.0, row(5)), "play 5");
        assert_eq!(screen.click(CROSS, row(5)), "cross f");

        // The panels lie over it.
        screen.window.set_settings(true);
        assert_eq!(screen.click(UNDO.0, UNDO.1), "");
    }

    #[test]
    fn z_undoes_on_any_layout_but_not_while_typing() {
        let screen = Screen::new();
        screen.hear(&undoable("Song", true));
        assert_eq!((screen.key("Z"), screen.key("я")), ("undo".to_owned(), "undo".to_owned()));
        assert_eq!(screen.hold("z"), "undo");

        screen.click(100.0, 42.0);
        assert_eq!(screen.key("z"), "");
        assert_eq!(screen.window.get_field_text(), "z");
    }

    const LINK: &str = "https://audio-drift.github.io/drift/?v=pRpeEdMmmQ0";

    /// This track plays now.
    fn plays(id: &str, title: &str, artist: &str) -> Snapshot {
        Snapshot { current: Track::new(id, title, artist), changed: changed::CURRENT, ..Snapshot::default() }
    }

    #[test]
    fn c_and_the_chain_copy_the_track_s_link() {
        const BUTTON: &str = "Copy a link to this track";
        for layout in [WindowLayout::Menu, WindowLayout::Classic] {
            let run = move || {
                let screen = Screen::laid_out(layout);
                screen
                    .window
                    .window()
                    .set_size(PhysicalSize::new(if layout == WindowLayout::Classic { 600 } else { 1000 }, 560));
                screen.hear(&plays("file", "A film", ""));
                screen.key("c");
                screen.click_on(BUTTON);
                assert_eq!((COPIED.take().as_str(), screen.find("Link copied")), ("", None));

                screen.hear(&plays("pRpeEdMmmQ0", "A song", "Somebody"));
                let ways: [fn(&Screen<MainWindow>) -> String; 2] =
                    [|screen| screen.key("c"), |screen| screen.click_on(BUTTON)];
                for copy in ways {
                    copy(&screen);
                    assert_eq!(COPIED.take(), LINK);
                    assert!(screen.find("Link copied").is_some());
                    // It isn't the undo bar.
                    assert_eq!(screen.key("z"), "");
                    screen.wait(2501);
                    assert_eq!(screen.find("Link copied"), None);
                }
                // A press on the message doesn't reach the song under it.
                let view = Snapshot { upcoming: songs("abcdefghijkl"), ..plays("pRpeEdMmmQ0", "A song", "Somebody") };
                copy(&screen.window, &view, true);
                screen.settle();
                screen.key("c");
                assert_eq!(screen.click_on("Link copied"), "");
                COPIED.take();
                // The narrowest window has room for the player with it.
                screen.window.window().set_size(PhysicalSize::new(600, 560));
                screen.settle();
                let outside = |(_, place): &(String, LogicalRect)| place.max_x() > 600.0;
                assert_eq!(screen.read().into_iter().find(outside), None);
                // On a Russian keyboard; another track's link after this one's; once however long it is held.
                screen.hear(&plays("a_b-c_d-e_f", "Another", "Somebody"));
                screen.key("с");
                assert!(COPIED.take().ends_with("?v=a_b-c_d-e_f"));
                screen.repeat("c");
                assert_eq!(COPIED.take(), "");
                // A letter in the search field, whose own copying is left alone.
                screen.key("/");
                screen.key("c");
                assert_eq!((COPIED.take().as_str(), screen.window.get_field_text().as_str()), ("", "c"));
            };
            // Slint keeps a platform per thread.
            std::thread::spawn(run).join().expect("the window copies");
        }
    }

    #[test]
    fn the_mini_player_copies_the_link_and_says_so() {
        let screen = Screen::mini();
        screen.key("c");
        assert_eq!((COPIED.take().as_str(), screen.window.get_line().as_str()), ("", "Artist"));
        screen.hear(&plays("pRpeEdMmmQ0", "Song", "Artist"));
        screen.hear(&undoable("Song", true));
        screen.key("c");
        assert_eq!(COPIED.take(), LINK);
        assert_eq!(screen.window.get_line(), "Link copied");
        screen.wait(2501);
        assert_eq!(screen.window.get_line(), "Last track won't play again");
        // What can be taken back is said at once.
        screen.key("c");
        screen.hear(&undoable("", false));
        assert_eq!(screen.window.get_line(), "Removed from Up next");
    }

    #[test]
    fn the_undo_bar_says_what_it_undoes() {
        let screen = Screen::new();
        let says = |title: &str, disliked: bool| {
            screen.hear(&undoable(title, disliked));
            screen.window.get_undo_text().to_string()
        };
        assert_eq!(says("Paper Boats", true), "“Paper Boats” won't play again");
        assert_eq!(says("Paper Boats", false), "“Paper Boats” removed from Up next");
        // Known only by its id.
        assert_eq!(says("", true), "This track won't play again");
        assert_eq!(says("", false), "Removed from Up next");
        // Cut short, so that what happened still fits.
        let fits = "Ж".repeat(TITLE_IN_UNDO);
        assert_eq!(says(&fits, false), format!("“{fits}” removed from Up next"));
        assert_eq!(says(&format!("{fits}Ж"), false), format!("“{fits}…” removed from Up next"));
    }

    // The middles of the mini player's buttons and of "Undo", then places on what isn't a button: the text
    // of the artist's line, the cover and the title.
    const MINI_HEART: (f32, f32) = (226.0, 26.0);
    const MINI_PAUSE: (f32, f32) = (262.0, 26.0);
    const MINI_NEXT: (f32, f32) = (298.0, 26.0);
    const MINI_EXPAND: (f32, f32) = (334.0, 26.0);
    const MINI_UNDO: (f32, f32) = (322.0, 54.0);
    const MINI_LINE: (f32, f32) = (90.0, 54.0);
    const MINI_COVER: (f32, f32) = (36.0, 36.0);
    const MINI_TITLE: (f32, f32) = (90.0, 26.0);

    /// The mini player's progress bar at this part of its length.
    fn mini_bar(part: f32) -> (f32, f32) {
        (8.0 + 344.0 * part, 82.0)
    }

    #[test]
    fn the_mini_player_keeps_the_playback_keys() {
        let screen = Screen::mini();
        screen.hear(&undoable("Song", true));
        for (key, heard) in [
            (" ", "pause"),
            ("n", "next"),
            ("p", "previous"),
            ("h", "like"),
            ("x", "dislike"),
            ("z", "undo"),
            ("c", ""),
            ("m", "volume 0"),
            ("r", "repeat true"),
            ("l", "normalize false"),
            ("q", "quit"),
            ("i", "expand "),
            ("ш", "expand "),
            ("t", "expand t"),
            ("?", "expand ?"),
            ("g", "expand g"),
            ("f", "expand f"),
            ("d", ""),
            ("s", ""),
            ("b", ""),
        ] {
            assert_eq!(screen.key(key), heard, "{key}");
        }
        for (key, heard) in [
            (Key::LeftArrow, "seek -10"),
            (Key::RightArrow, "seek 10"),
            (Key::UpArrow, "change-volume 5"),
            (Key::DownArrow, "change-volume -5"),
            (Key::Escape, "expand "),
        ] {
            assert_eq!(screen.key(key), heard, "{heard}");
        }
        assert_eq!(screen.ctrl("l"), "expand l");
        assert_eq!(screen.ctrl("n"), "");

        for (key, heard) in [("n", "next"), ("p", "previous"), ("x", "dislike"), ("h", "like"), ("z", "undo")] {
            assert_eq!(screen.hold(key), heard, "{key} held");
        }
        // I went down in the full window, which this one took the place of.
        assert_eq!((screen.repeat("i"), screen.repeat("ш")), (String::new(), String::new()));

        // M brings back the volume there was, and Z has nothing to undo after eight seconds.
        screen.hear(&Snapshot { volume: 0, changed: changed::VOLUME, ..Snapshot::default() });
        assert_eq!(screen.key("m"), "volume 70");
        screen.wait(8001);
        assert_eq!(screen.key("z"), "");
    }

    #[test]
    fn the_mini_player_s_buttons_and_bar() {
        let screen = Screen::mini();
        let click = |(x, y): (f32, f32)| screen.click(x, y);
        assert_eq!(click(MINI_HEART), "like");
        assert_eq!(click(MINI_PAUSE), "pause");
        assert_eq!(click(MINI_NEXT), "next");
        assert_eq!(click(MINI_EXPAND), "expand ");
        for nothing in [MINI_TITLE, MINI_COVER, MINI_LINE] {
            assert_eq!(click(nothing), "");
        }

        let second = |heard: String| heard.strip_prefix("seek-to ").and_then(|s| s.parse::<i32>().ok());
        assert!(second(click(mini_bar(0.75))).is_some_and(|s| (145..=155).contains(&s)));
        // A drag seeks to where it ends, and one off a button does nothing.
        assert!(second(screen.drag(mini_bar(0.25), mini_bar(0.75))).is_some_and(|s| (145..=155).contains(&s)));
        assert_eq!(screen.drag(MINI_NEXT, MINI_LINE), "");

        // Tiled, it can be of any size: the bar stays along the bottom.
        screen.window.window().set_size(PhysicalSize::new(700, 300));
        assert!(second(screen.click(8.0 + 684.0 * 0.75, 282.0)).is_some_and(|s| (145..=155).contains(&s)));
    }

    #[test]
    fn the_mini_player_says_one_thing_at_a_time() {
        let screen = Screen::mini();
        let line = || screen.window.get_line().to_string();
        assert_eq!(line(), "Artist");

        let mut view = Snapshot {
            status: "Loading".to_owned(),
            error: "It broke".to_owned(),
            changed: changed::UNDO | changed::STATUS | changed::ERROR,
            ..undoable("Northern Lights Over", true)
        };
        screen.hear(&view);
        // Without the title, which would leave no room for what happened.
        assert_eq!(line(), "Last track won't play again");
        assert_eq!(screen.click(MINI_LINE.0, MINI_LINE.1), "");
        assert_eq!(screen.click(MINI_UNDO.0, MINI_UNDO.1), "undo");

        screen.wait(8001);
        assert_eq!(line(), "It broke");
        assert_eq!(screen.click(MINI_LINE.0, MINI_LINE.1), "expand ");

        view = Snapshot { error: String::new(), changed: changed::ERROR, ..view };
        screen.hear(&view);
        assert_eq!(line(), "Artist");

        // A status may be set for the whole track: it gives the line back after eight seconds.
        let says = |status: &str| {
            screen.hear(&Snapshot { status: status.to_owned(), changed: changed::STATUS, ..Snapshot::default() });
        };
        says("143 tracks in playlist");
        assert_eq!(line(), "143 tracks in playlist");
        assert_eq!(screen.click(MINI_LINE.0, MINI_LINE.1), "");
        screen.wait(7900);
        assert_eq!(line(), "143 tracks in playlist");
        // One that changes meanwhile has eight seconds of its own.
        says("Signed in");
        screen.wait(7900);
        assert_eq!(line(), "Signed in");
        screen.wait(101);
        assert_eq!(line(), "Artist");
        // What Drift waits for shows as long as it does.
        says("Finding the next track…");
        screen.wait(60_000);
        assert_eq!(line(), "Finding the next track…");
        says("");
        assert_eq!(line(), "Artist");

        // With no track there is nothing else to say. A window just built has the eight seconds too.
        let current = Track::new("a", "Song", "Artist");
        let launched = Snapshot { status: "143 tracks in playlist".to_owned(), ..Snapshot::default() };
        copy_mini(&screen.window, &launched, true);
        screen.wait(8001);
        assert_eq!(line(), "143 tracks in playlist");
        copy_mini(&screen.window, &Snapshot { current, ..launched }, true);
        assert_eq!(line(), "143 tracks in playlist");
        screen.wait(8001);
        assert_eq!(line(), "Artist");

        // Undone, it goes at once.
        screen.hear(&undoable("Song", false));
        assert_eq!(line(), "Removed from Up next");
        screen.hear(&Snapshot { undo: None, ..undoable("", false) });
        assert_eq!(line(), "Artist");
    }

    #[test]
    fn what_drift_waits_for_is_known_by_its_dots() {
        for language in ["en", "ru"] {
            let i18n = I18n::new(language);
            for status in
                ["Loading playlist…", "Searching…", "Loading %1…", "Finding the next track…", "Updating yt-dlp…"]
            {
                assert!(waits(&i18n.tr(status)), "{status} in {language}");
            }
            assert!(!waits(&i18n.tr("Nothing found.")));
        }
    }

    /// Space, M, L, R, D, S and B do this once a press, however long it is held, and the arrows act on each repeat.
    fn act_once_a_press<W: ComponentHandle>(screen: &Screen<W>, done: [&str; 7]) {
        // On the Russian layout, and with Shift or Caps Lock too.
        for keys in [
            [" ", "m", "l", "r", "d", "s", "b"],
            [" ", "M", "L", "R", "D", "S", "B"],
            [" ", "ь", "д", "к", "в", "ы", "и"],
            [" ", "Ь", "Д", "К", "В", "Ы", "И"],
        ] {
            assert_eq!(keys.map(|key| screen.hold(key)), done, "{keys:?} held");
            assert_eq!(keys.map(|key| [screen.key(key), screen.key(key)]), done.map(|what| [what, what]));
            // Pressed in the other window, before the swap.
            assert_eq!(keys.map(|key| screen.repeat(key)), [""; 7]);
        }
        let arrows = [Key::LeftArrow, Key::RightArrow, Key::UpArrow, Key::DownArrow].map(|key| screen.hold(key));
        let twice =
            ["seek -10", "seek 10", "change-volume 5", "change-volume -5"].map(|what| format!("{what}, {what}"));
        assert_eq!(arrows, twice);
    }

    #[test]
    fn a_held_key_acts_once_in_the_mini_player() {
        // It has no D, S and B.
        act_once_a_press(&Screen::mini(), ["pause", "volume 0", "normalize false", "repeat true", "", "", ""]);
    }

    #[test]
    fn a_held_key_acts_once_in_the_full_window() {
        let screen = Screen::new();
        let window = &screen.window;
        window.on_toggle_pause(says(&screen.heard, "pause"));
        window.on_set_volume(tells(&screen.heard, "volume"));
        window.on_set_normalize(tells(&screen.heard, "normalize"));
        window.on_set_repeat(tells(&screen.heard, "repeat"));
        window.on_set_discord(tells(&screen.heard, "discord"));
        window.on_next_browser(says(&screen.heard, "browser"));
        window.on_report_bug(says(&screen.heard, "report"));
        window.on_seek(tells(&screen.heard, "seek"));
        window.on_change_volume(tells(&screen.heard, "change-volume"));
        window.set_volume(70);
        let done = ["pause", "volume 0", "normalize true", "repeat true", "discord false", "browser", "report"];
        act_once_a_press(&screen, done);

        // In the search field they are typed, as often as they repeat.
        screen.key("/");
        assert_eq!((screen.hold("m") + &screen.hold(" "), window.get_field_text().as_str()), (String::new(), "mm  "));
    }

    #[test]
    fn i_opens_the_mini_player() {
        let screen = Screen::new();
        assert_eq!((screen.key("i"), screen.key("ш")), ("shrink".to_owned(), "shrink".to_owned()));
        assert_eq!(screen.click(MINI_PLAYER.0, MINI_PLAYER.1), "shrink");
        // I went down in the mini player, which this window took the place of.
        assert_eq!(screen.repeat("i"), "");

        screen.click(100.0, 42.0);
        assert_eq!(screen.key("i"), "");
        assert_eq!(screen.window.get_field_text(), "i");
    }

    /// Presses the key every 40 ms for a second, as X11 sends one held since before the window had the keyboard:
    /// the first press says nothing of being a repeat.
    fn held_over<W: ComponentHandle>(screen: &Screen<W>, text: &SharedString) -> String {
        let heard = (0..25).map(|_| {
            screen.window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            screen.wait(40);
            screen.heard.take().concat()
        });
        let heard = heard.collect();
        screen.window.window().dispatch_event(WindowEvent::KeyReleased { text: text.clone() });
        heard
    }

    #[test]
    fn a_key_held_over_a_swap_does_nothing_in_the_mini_player() {
        let screen = Screen::mini();
        let came_up = || screen.window.global::<Shortcuts>().invoke_window_came_up();
        for text in ["i".into(), "ш".into(), "t".into(), "?".into(), "g".into(), "f".into(), Key::Escape.into()] {
            came_up();
            screen.wait(250);
            assert_eq!(held_over(&screen, &text), "");
            // The others work at once.
            assert_eq!((screen.key("n"), screen.key(" ")), ("next".to_owned(), "pause".to_owned()));
            // 299 ms after the last of them.
            screen.wait(259);
            assert_eq!(screen.key(text.clone()), "");
            screen.wait(300);
            assert!(screen.key(text).starts_with("expand "));
        }
        // Swapped with a click, a press soon after counts.
        came_up();
        screen.wait(300);
        assert_eq!(screen.key("i"), "expand ");
    }

    #[test]
    fn a_key_held_over_a_swap_does_nothing_in_the_full_window() {
        let screen = Screen::new();
        let window = &screen.window;
        let came_up = || window.global::<Shortcuts>().invoke_window_came_up();
        let opened = || (window.get_settings(), window.get_help(), window.get_section());
        for (key, asked_for) in [
            ("t", (true, false, Section::UpNext)),
            ("?", (false, true, Section::UpNext)),
            ("g", (false, false, Section::Home)),
            ("f", (false, false, Section::Liked)),
        ] {
            window.invoke_open_from_mini(key.into());
            came_up();
            assert_eq!(held_over(&screen, &key.into()), "");
            assert_eq!(opened(), asked_for, "{key}");
            screen.wait(300);
            screen.key(key);
            assert_ne!(opened(), asked_for, "{key}");
        }

        window.invoke_open_from_mini("f".into());
        came_up();
        assert_eq!(held_over(&screen, &Key::Escape.into()) + &held_over(&screen, &"i".into()), "");
        assert_eq!(opened(), (false, false, Section::Liked));
        screen.wait(300);
        screen.key(Key::Escape);
        assert_eq!((screen.key("i"), opened().2), ("shrink".to_owned(), Section::UpNext));

        // In the search field they are letters.
        window.invoke_open_from_mini("l".into());
        came_up();
        screen.key("i");
        screen.key("t");
        assert_eq!(window.get_field_text(), "it");
    }

    #[test]
    fn the_full_window_opens_what_a_key_asked_for() {
        let screen = Screen::new();
        let window = &screen.window;
        let heard = Rc::clone(&screen.heard);
        window.on_open_home(says(&heard, "home"));
        let opened = || (window.get_settings(), window.get_help(), window.get_section());
        for (key, asked_for) in [
            ("", (false, false, Section::UpNext)),
            ("t", (true, false, Section::UpNext)),
            ("?", (false, true, Section::UpNext)),
            ("g", (false, false, Section::Home)),
            ("f", (false, false, Section::Liked)),
            ("", (false, false, Section::Liked)),
        ] {
            for _ in 0..2 {
                window.invoke_open_from_mini(key.into());
                assert_eq!(opened(), asked_for, "{key}");
            }
            // The key went down in the mini player, and is still held. Home is told each time it opens.
            assert_eq!(screen.repeat(key), if key == "g" { "home, home" } else { "" });
            assert_eq!(opened(), asked_for, "{key} held");
        }
        // So with Esc, which here would go to Up next.
        screen.repeat(Key::Escape);
        assert_eq!(opened(), (false, false, Section::Liked));

        // The search field has the keyboard, its text selected, until the next key asks for something else.
        window.set_field_text("old".into());
        for _ in 0..2 {
            window.invoke_open_from_mini("l".into());
            screen.key("n");
            assert_eq!(window.get_field_text(), "n");
        }
        window.invoke_open_from_mini("".into());
        assert_eq!(screen.key("i"), "shrink");
    }

    /// Waits for the engine, which runs on a thread of its own.
    fn engine_has(app: &App, what: impl Fn(&Snapshot) -> bool) -> Arc<Snapshot> {
        for _ in 0..500 {
            let view = app.engine.snapshot();
            if what(&view) {
                return view;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the engine never got there");
    }

    /// Drift with made-up tracks, as with --demo: no drift.log, no network, no mpv, and settings and likes in memory.
    fn demo() -> Rc<App> {
        drift_radio::log::off();
        let settings = Shared::new(drift_radio::settings::Settings::in_memory());
        settings.lock().set("discord", false);
        let i18n = I18n::new("en");
        let engine = Handle::start(
            i18n.clone(),
            settings.clone(),
            Arc::new(|_: &Arc<Snapshot>| {}),
            drift_radio::engine::Options { demo: Some(Some(Arc::new(Cover { side: 1, rgba: vec![255; 4] }))) },
        );
        let discord = Discord::start(settings.clone());
        let updater = Updater::new(crate::VERSION, settings.clone(), |_| {});
        let app = Rc::new(App::new(engine, i18n, discord, updater, settings));
        install(Rc::clone(&app));
        engine_has(&app, |view| !view.current.id.is_empty());
        app
    }

    /// The Terminal layout with a track of 200 seconds playing, on Up next.
    fn terminal_with(view: Snapshot) -> (Screen<MainWindow>, Rc<RefCell<Snapshot>>) {
        let screen = Screen::laid_out(WindowLayout::Terminal);
        let window = &screen.window;
        window.on_open_home(|| {});
        window.on_toggle_pause(says(&screen.heard, "pause"));
        window.on_play_liked(tells(&screen.heard, "liked"));
        window.on_play_likes(says(&screen.heard, "likes"));
        window.on_play_genre(tells(&screen.heard, "genre"));
        window.on_play_similar(tells(&screen.heard, "similar"));
        window.on_play_playlist(tells(&screen.heard, "playlist"));
        window.on_play_query(tells(&screen.heard, "query"));
        window.on_open_found_artist(tells(&screen.heard, "found artist"));
        window.on_clear_results(says(&screen.heard, "clear"));
        window.on_change_volume(tells(&screen.heard, "volume"));
        window.on_unlike(tells(&screen.heard, "unlike"));
        window.on_submit(tells(&screen.heard, "submit"));
        window.on_is_blank(|text| text.trim().is_empty());
        window.on_is_link(|text| is_link(&text));
        hear_artists(&screen);
        let seen = Rc::new(RefCell::new(view.clone()));
        let (weak, now) = (window.as_weak(), Rc::clone(&seen));
        window.on_list_rows(move || terminal::list(&weak.upgrade().expect("the window"), &now.borrow()));
        copy(window, &view, true);
        screen.settle();
        (screen, seen)
    }

    /// The snapshot changes, for the window and for what it asks for later.
    fn tell(screen: &Screen<MainWindow>, seen: &RefCell<Snapshot>, view: Snapshot) {
        seen.replace(view.clone());
        screen.hear(&view);
    }

    /// Songs told apart by a letter each.
    fn named(ids: &str) -> Arc<Vec<Track>> {
        let song = |id: char| Track::new(id.to_string(), format!("Song {id}"), "Artist");
        Arc::new(ids.chars().map(song).collect())
    }

    fn listened() -> Snapshot {
        Snapshot {
            current: Track::new("a", "Northern Lights", "Somebody"),
            playing: true,
            duration: 200,
            likes: named("bcd"),
            most_played: named("cb"),
            plays: Arc::new(vec![4, 1]),
            upcoming: named("xyz"),
            genres: vec![EngineSection { title: "Moods".into(), genres: vec![("Chill".into(), 7)] }].into(),
            ..Snapshot::default()
        }
    }

    /// The row the terminal's cursor is on.
    fn picked(window: &MainWindow) -> String {
        window.get_rows().row_data(index(window.get_cursor())).map_or_else(String::new, |row| row.title.into())
    }

    #[test]
    fn the_terminal_s_cursor_goes_through_every_page() {
        let (screen, _) = terminal_with(listened());
        let window = &screen.window;
        // Up next: the track playing, then what follows it. J and K stop at the ends, and the arrows are the volume.
        assert_eq!((picked(window).as_str(), window.get_rows_total()), ("Northern Lights", 4));
        assert_eq!(screen.key(Key::Return), "pause");
        assert_eq!(screen.key("k"), "");
        assert_eq!(picked(window), "Northern Lights");
        assert_eq!((screen.key(Key::DownArrow).as_str(), picked(window).as_str()), ("volume -5", "Northern Lights"));
        let songs: Vec<String> = ["j", "j", "j", "j"].map(|key| (screen.key(key), picked(window)).1).into();
        assert_eq!(songs, ["Song x", "Song y", "Song z", "Song z"]);
        // The same on the Russian layout, and held down it goes on.
        screen.key("л");
        assert_eq!(picked(window), "Song y");
        screen.hold("k");
        assert_eq!(picked(window), "Northern Lights");
        screen.key("j");
        assert_eq!(screen.key(Key::Return), "play 0");
        assert_eq!(picked(window), "Northern Lights", "the list is at its top again");

        // Home: past the headings, down to the genres.
        screen.key("g");
        screen.settle();
        assert_eq!(picked(window), "Play all");
        screen.key("j");
        assert_eq!((picked(window).as_str(), screen.key(Key::Return).as_str()), ("Song c", "liked c"));
        assert_eq!(window.get_section(), Section::UpNext);
        screen.key("g");
        screen.settle();
        "jjj".chars().for_each(|key| _ = screen.key(key.to_string()));
        assert_eq!((picked(window).as_str(), screen.key(Key::Return).as_str()), ("Chill", "genre 7"));

        // The mouse does the same.
        screen.key("f");
        screen.settle();
        assert_eq!((screen.click_on("Play all").as_str(), window.get_section()), ("likes", Section::UpNext));
        // Nothing is played behind a panel.
        screen.key("?");
        assert_eq!(screen.key(Key::Return), "");
    }

    #[test]
    fn the_terminal_s_cursor_stays_on_its_song() {
        let (screen, seen) = terminal_with(listened());
        let window = &screen.window;
        "jj".chars().for_each(|key| _ = screen.key(key.to_string()));
        assert_eq!(picked(window), "Song y");
        let queue = |ids: &str| {
            let view = Snapshot { upcoming: named(ids), changed: changed::UPCOMING, ..listened() };
            tell(&screen, &seen, view);
        };
        queue("yzw");
        assert_eq!((picked(window).as_str(), window.get_cursor()), ("Song y", 1));
        assert_eq!(screen.key(Key::Return), "play 0");
        screen.wait(301);
        // Gone, so an Enter on its way isn't for the song in its place.
        screen.key("j");
        queue("zw");
        assert_eq!((picked(window).as_str(), screen.key(Key::Return).as_str()), ("Song z", ""));
        screen.wait(301);
        assert_eq!(screen.key(Key::Return), "play 0");
        // Nor is a press.
        queue("wz");
        assert_eq!(screen.click_on("Song w, Artist"), "");
        screen.wait(301);
        assert_eq!(screen.click_on("Song w, Artist"), "play 0");
        // Songs that come at the end move nothing.
        queue("wzx");
        assert_eq!(screen.click_on("Song z, Artist"), "play 1");
    }

    #[test]
    fn the_terminal_s_rows_have_the_buttons_of_the_others() {
        let (screen, seen) = terminal_with(listened());
        let over = |name: &str| {
            let (x, y) = screen.spot(name);
            screen.window.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) });
            update_timers_and_animations();
        };
        over("Song y, Artist");
        assert_eq!(screen.click_on("Play next"), "first y");
        assert_eq!(screen.click_on("Remove from Up next"), "cross y");
        over("Song y, Artist");
        assert!(!screen.window.get_undoing());
        tell(&screen, &seen, Snapshot { undo: undoable("Song y", false).undo, changed: changed::UNDO, ..listened() });
        assert!(screen.find("Undo").is_some());
        assert_eq!(screen.key("z"), "undo");

        screen.key("f");
        screen.settle();
        over("Song c, Artist");
        assert_eq!(screen.click_on("Remove Song c from Liked"), "unlike c");
        assert_eq!(screen.click_on("Open the artist Artist"), "artist of b Artist");
        assert_eq!(screen.window.get_section(), Section::Artist);
    }

    #[test]
    fn the_terminal_searches_in_its_last_line() {
        let (screen, seen) = terminal_with(listened());
        let window = &screen.window;
        screen.key("/");
        screen.key("q");
        assert_eq!(window.get_field_text(), "q");
        assert_eq!(screen.key(Key::Return), "submit q");
        let tile = |title: &str| Tile { title: title.to_owned(), ..Tile::default() };
        let found = Snapshot {
            results: named("mn"),
            artists: Arc::new(vec![tile("Someone")]),
            playlists: Arc::new(vec![drift_core::Playlist { title: "Mix".to_owned(), ..Default::default() }]),
            query: "q".to_owned(),
            changed: changed::RESULTS,
            ..listened()
        };
        tell(&screen, &seen, found);
        screen.settle();
        // Songs, artists and playlists in one list, where the arrows pick too.
        assert_eq!((window.get_section(), picked(window).as_str()), (Section::Results, "Song m"));
        let down = || (screen.key(Key::DownArrow), picked(window));
        let rows: Vec<String> = (0..4).map(|_| down().1).collect();
        assert_eq!(rows, ["Song n", "Someone", "Radio from all of them", "Mix"]);
        assert_eq!(screen.key(Key::Return), "playlist 0");
        assert_eq!((window.get_section(), window.get_field_text().as_str()), (Section::UpNext, ""));

        window.set_section(Section::Results);
        screen.settle();
        "jj".chars().for_each(|key| _ = screen.key(key.to_string()));
        assert_eq!((screen.key(Key::Return).as_str(), window.get_section()), ("found artist 0", Section::Artist));
        window.set_section(Section::Results);
        screen.settle();
        // Up from the first row leads back to the field, Esc from it to the list, and once more to Up next.
        screen.key(Key::UpArrow);
        assert_eq!(screen.key("w"), "");
        assert_eq!(window.get_field_text(), "w");
        screen.key(Key::Escape);
        assert_eq!(window.get_section(), Section::Results);
        assert_eq!((screen.key(Key::Escape).as_str(), window.get_section()), ("clear", Section::UpNext));
    }

    #[test]
    fn the_terminal_s_cursor_starts_anew_with_each_search() {
        let (screen, seen) = terminal_with(listened());
        let window = &screen.window;
        let found = |ids: &str, playlists: Arc<Vec<drift_core::Playlist>>| Snapshot {
            results: named(ids),
            playlists,
            query: "q".into(),
            changed: changed::RESULTS,
            ..listened()
        };
        let some = Arc::new(vec![drift_core::Playlist { title: "Mix".to_owned(), ..Default::default() }]);
        // The playlists may come before the songs.
        tell(&screen, &seen, found("", Arc::clone(&some)));
        screen.settle();
        assert_eq!(picked(window), "Radio from all of them");
        tell(&screen, &seen, found("abcdefghijklmnopqrstuvwxyz", some));
        assert_eq!((picked(window).as_str(), screen.key(Key::Return).as_str()), ("Song a", ""));
        screen.settle();
        (0..20).for_each(|_| _ = screen.key("j"));
        assert_eq!(picked(window), "Song u");
        assert!(screen.find("Song u, Artist").is_some() && screen.find("Song a, Artist").is_none());

        // One of the songs is found again, but the cursor doesn't go with it.
        screen.key("/");
        screen.key("q");
        assert_eq!(screen.key(Key::Return), "submit q");
        tell(&screen, &seen, found("ABCDEFGHIJKLMNOPQRSTuVWXYZ", Arc::default()));
        screen.settle();
        assert_eq!(picked(window), "Song A");
        assert!(screen.find("Song A, Artist").is_some());
        assert_eq!(
            (screen.click_on("Close search results").as_str(), window.get_section()),
            ("clear", Section::UpNext)
        );
    }

    #[test]
    fn the_terminal_s_cursor_keeps_its_place_and_sight() {
        // The same song twice.
        let (screen, seen) = terminal_with(Snapshot { upcoming: named("xyxz"), ..listened() });
        let window = &screen.window;
        "jjj".chars().for_each(|key| _ = screen.key(key.to_string()));
        tell(&screen, &seen, Snapshot { upcoming: named("xyxz"), changed: changed::LIKES, ..listened() });
        assert_eq!(window.get_cursor(), 3);
        // A second Enter isn't for the row that plays now.
        assert_eq!((screen.key(Key::Return).as_str(), screen.key(Key::Return).as_str()), ("play 2", ""));

        // Many leave at once, and the list goes with the cursor.
        let queue = |ids: &str| {
            let view = Snapshot { upcoming: named(ids), changed: changed::UPCOMING, ..listened() };
            tell(&screen, &seen, view);
            screen.settle();
        };
        queue("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ");
        (0..30).for_each(|_| _ = screen.key("j"));
        assert_eq!(picked(window), "Song D");
        queue("yzABCDEFGHIJKLMNOPQRSTUVWXYZ");
        assert_eq!(picked(window), "Song D");
        assert!(screen.find("Song D, Artist").is_some());
    }

    #[test]
    fn the_terminal_s_cursor_gets_past_all_that_is_no_row() {
        let none = Arc::default();
        let view = Snapshot {
            most_played: Arc::clone(&none),
            likes: none,
            plays: Arc::default(),
            playlist_url: "https://x?list=1".into(),
            loading_genres: true,
            ..listened()
        };
        let (screen, _) = terminal_with(view);
        screen.key("g");
        screen.settle();
        assert_eq!(picked(&screen.window), "Play my playlist");
        screen.key("j");
        assert_eq!(picked(&screen.window), "Chill");
        screen.key("k");
        assert_eq!(picked(&screen.window), "Play my playlist");
    }

    #[test]
    fn the_terminal_closes_the_artist_and_rests_without_a_track() {
        let (screen, seen) = terminal_with(Snapshot { artist: card("Someone").artist, ..listened() });
        screen.show(Section::Artist);
        assert_eq!(
            (screen.click_on("Close the artist").as_str(), screen.window.get_section()),
            ("close", Section::UpNext)
        );
        tell(&screen, &seen, Snapshot { changed: changed::CURRENT | changed::PLAYING, ..Snapshot::default() });
        assert_eq!(screen.click_on("Play"), "");
    }

    #[test]
    fn the_terminal_fits_a_small_window() {
        let (screen, seen) = terminal_with(Snapshot {
            has_previous: true,
            artist: card("Симфонический оркестр Московской филармонии").artist,
            ..listened()
        });
        let window = &screen.window;
        let found = Snapshot { changed: changed::RESULTS, results: named("m"), ..seen.borrow().clone() };
        tell(&screen, &seen, found);
        for language in ["en", "ru"] {
            translated(&window.global::<Tr>(), language);
            let i18n = I18n::new(language);
            for (width, height) in [(600, 440), (859, 440), (860, 440), (1000, 680)] {
                window.window().set_size(PhysicalSize::new(width, height));
                for section in [Section::Home, Section::UpNext, Section::Results] {
                    screen.show(section);
                    let place =
                        |name: &str| screen.find(&i18n.tr(name)).unwrap_or_else(|| panic!("{name}, {language}"));
                    let names = ["Home", "Up next", "Liked", "Search results", "Search", "Settings", "Show shortcuts"];
                    let head = names.map(place);
                    // The keys have the room they need, however long the names beside them.
                    assert!(head[1].width() > 20.0 && head.iter().all(|key| key.width() > 4.0), "{head:?}, {width}");
                    assert!(head.windows(2).all(|two| two[0].max_x() < two[1].min_x()), "{head:?}, {width}");
                    assert!(place("Volume").min_x() > head[6].max_x() && place("Volume").max_x() < width as f32);
                    // Each of the track's keys has a place of its own, inside the window.
                    let keys = ["Pause", "Next track", "Previous track", "Remove this track from Liked"];
                    let more = [
                        "Repeat this track",
                        "Copy a link to this track",
                        "Mini player",
                        "Never play this track again",
                    ];
                    let like = if window.get_liked() { keys[3] } else { "Like this track" };
                    let keys: Vec<_> = keys[..3].iter().chain([&like]).chain(&more).map(|name| place(name)).collect();
                    for (i, key) in keys.iter().enumerate() {
                        assert!(key.max_x() <= width as f32 && key.max_y() <= height as f32 - 30.0, "{key:?}, {width}");
                        assert!(keys[i + 1..].iter().all(|other| !key.intersects(other)), "{keys:?}, {width}");
                    }
                }
            }
        }
    }

    /// Whether the full window and the mini player show, if they exist; and whether the mini player is to.
    fn windows(app: &App) -> (Option<bool>, Option<bool>, bool) {
        let full = app.window().map(|w| w.window().is_visible());
        let mini = app.mini().map(|w| w.window().is_visible());
        (full, mini, app.small.get())
    }

    /// The main monitor, at this scale.
    fn main_monitor(scale: f64) -> Monitor {
        Monitor { x: 0, y: 0, width: 2880, height: 1620, scale }
    }

    #[test]
    fn the_mini_player_keeps_its_place() {
        let second = Monitor { x: -1920, y: -200, width: 1920, height: 1080, scale: 1.0 };
        let monitors = [main_monitor(1.0), second];
        for kept in [(0, 0), (2500, 1500), (-1900, -190), (-400, 700)] {
            assert_eq!(place(Some(kept), &monitors), Some(kept));
        }
        // It may hang over an edge, as long as its middle is on a screen.
        assert_eq!(place(Some((-180, 1200)), &monitors), Some((-180, 1200)));
        assert_eq!(place(Some((2699, 1569)), &monitors), Some((2699, 1569)));
        // At the scale of the screen it is on, the middle is further off.
        assert_eq!(place(Some((2650, 0)), &[main_monitor(1.0)]), Some((2650, 0)));
        assert_ne!(place(Some((2650, 0)), &[main_monitor(1.5)]), Some((2650, 0)));
    }

    #[test]
    fn the_mini_player_never_opens_out_of_sight() {
        let second = Monitor { x: -1920, y: -200, width: 1920, height: 1080, scale: 1.0 };
        let monitors = [main_monitor(1.0), second];
        // The bottom right of the main screen, clear of a taskbar.
        let corner = Some((2880 - 360 - 24, 1620 - 100 - 72));
        for gone in [(5000, 5000), (-32000, -32000), (2700, 0), (0, 1570), (-181, 1200), (i32::MAX, i32::MIN)] {
            assert_eq!(place(Some(gone), &monitors), corner, "{gone:?}");
        }
        assert_eq!(place(None, &monitors), corner);
        assert_eq!(place(None, &[main_monitor(1.5)]), Some((2304, 1362)));
        let right = Monitor { x: 1920, y: 100, width: 1920, height: 1080, scale: 1.0 };
        assert_eq!(place(None, &[right]), Some((1920 + 1536, 100 + 908)));
    }

    #[test]
    fn on_macos_screens_of_different_scales_share_points() {
        let at = |x, y| PixelPosition::new(x, y);
        // As winit gives them: each multiplied by its own scale, so in pixels the second would lie over the first.
        let first = Monitor::new(at(0, 0), PixelSize::new(3024, 1964), 2.0, true);
        let second = Monitor::new(at(1512, 0), PixelSize::new(1920, 1080), 1.0, true);
        let monitors = [first, second];
        for (spot, scale, points) in [
            (at(2000, 300), 1.0, (2000, 300)),
            (at(3200, 900), 1.0, (3200, 900)),
            (at(400, 601), 2.0, (200, 301)),
            (at(-100, 600), 2.0, (-50, 300)),
        ] {
            let noted = side_by_side(spot, scale, true);
            assert_eq!(noted, points);
            assert_eq!(place(Some(noted), &monitors), Some(points));
        }
        assert_eq!(place(None, &monitors), Some((1512 - 360 - 24, 982 - 100 - 72)));
        assert_eq!(place(Some((3300, 900)), &monitors), Some((1128, 810)));
        assert_eq!(window_position((1128, 810), true), LogicalPosition::new(1128.0, 810.0).into());

        // Elsewhere pixels are shared as they are.
        assert_eq!(side_by_side(at(400, 601), 2.0, false), (400, 601));
        let screen = Monitor::new(at(0, 0), PixelSize::new(2880, 1620), 1.5, false);
        assert_eq!(place(None, &[screen]), Some((2304, 1362)));
        assert_eq!(window_position((2304, 1362), false), PhysicalPosition::new(2304, 1362).into());
    }

    #[test]
    fn without_monitors_the_mini_player_goes_where_it_was() {
        assert_eq!(place(Some((5000, 5000)), &[]), Some((5000, 5000)));
        assert_eq!(place(None, &[]), None);
    }

    #[test]
    fn drift_opens_on_home() {
        OffScreen::start();
        let app = demo();
        app.show();
        let full = app.window().expect("the full window");
        assert_eq!((full.get_section(), app.homes.get()), (Section::Home, 1));
        assert_eq!(full.get_most_played().row_count(), app.engine.snapshot().most_played.len());

        let key = |text: SharedString| {
            full.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            full.window().dispatch_event(WindowEvent::KeyReleased { text });
            (full.get_section(), app.homes.get())
        };
        assert_eq!(key("g".into()), (Section::UpNext, 1));
        assert_eq!(key("g".into()), (Section::Home, 2));
        assert_eq!(key(Key::Escape.into()), (Section::UpNext, 2));
        // Showing the window that is there asks for nothing.
        key("g".into());
        app.show();
        assert_eq!((full.get_section(), app.homes.get()), (Section::Home, 3));
        drop(uninstall());
    }

    #[test]
    fn home_is_opened_again_by_coming_back_from_the_mini_player() {
        let clock = OffScreen::start();
        let app = demo();
        app.show();
        let back = |key: &str| {
            app.shrink();
            app.expand(key);
            (app.window().expect("the full window").get_section(), app.homes.get())
        };
        assert_eq!(app.homes.get(), 1);
        assert_eq!(back(""), (Section::Home, 2));
        // Once too where G opens it, and under a panel.
        assert_eq!(back("g"), (Section::Home, 3));
        assert_eq!(back("t"), (Section::Home, 4));
        assert_eq!(back("f"), (Section::Liked, 4));
        assert_eq!(back(""), (Section::Liked, 4));
        assert_eq!(back("g"), (Section::Home, 5));

        // On macOS a closed window is only minimized.
        if !cfg!(target_os = "macos") {
            // Built anew, on Home or on its way to it.
            for (section, key) in [(Section::Home, ""), (Section::Home, "g"), (Section::Liked, "g")] {
                app.window().expect("the full window").set_section(section);
                let homes = app.homes.get();
                app.shrink();
                app.close();
                clock.set(clock.get() + Duration::from_millis(1));
                update_timers_and_animations();
                app.show();
                assert_eq!((windows(&app), app.homes.get()), ((None, Some(true), true), homes));
                app.expand(key);
                let full = app.window().expect("a new full window");
                assert_eq!((full.get_section(), app.homes.get()), (Section::Home, homes + 1), "{section:?}, {key:?}");
            }
        }
        drop(uninstall());
    }

    #[test]
    fn the_shortcuts_say_where_esc_goes() {
        let screen = Screen::new();
        let window = &screen.window;
        window.set_help(true);
        for (language, esc) in
            [("en", "Close search results, go to Up next"), ("ru", "Закрыть поиск, перейти в «Далее»")]
        {
            translated(&window.global::<Tr>(), language);
            screen.settle();
            // In the narrowest window there is, high enough for every shortcut. The column is as wide as its
            // longest row, so this holds for every one of them.
            window.window().set_size(PhysicalSize::new(600, 1000));
            let text = screen.find(esc).expect("what Esc does");
            assert!(text.min_x() > 16.0 && text.max_x() < 600.0 - 16.0 - 24.0, "{text:?}");
        }
    }

    #[test]
    fn a_reopened_window_shows_the_tab_it_was_closed_on() {
        // On macOS a closed window is only minimized.
        if cfg!(target_os = "macos") {
            return;
        }
        let clock = OffScreen::start();
        let app = demo();
        let close = || {
            app.close();
            clock.set(clock.get() + Duration::from_millis(1));
            update_timers_and_animations();
            assert_eq!(windows(&app).0, None);
        };
        let reopen = || {
            app.show();
            let full = app.window().expect("the full window");
            (full.get_section(), full.get_tab(), app.homes.get())
        };
        let closed_on = |section: Section, tab: i32| {
            let full = app.window().expect("the full window");
            full.set_section(section);
            full.set_tab(tab);
            close();
        };
        assert_eq!(reopen(), (Section::Home, 0, 1));
        closed_on(Section::Liked, 0);
        assert_eq!(reopen(), (Section::Liked, 0, 1));
        closed_on(Section::Home, 0);
        assert_eq!(reopen(), (Section::Home, 0, 2));
        closed_on(Section::Results, 1);
        assert_eq!(reopen(), (Section::Results, 1, 2));

        // Closed as the mini player, it comes back to its tab once that is expanded.
        app.shrink();
        close();
        app.show();
        app.expand("");
        assert_eq!(reopen(), (Section::Results, 1, 2));

        // Another radio took the results away.
        close();
        app.engine.send(Command::ClearResults);
        engine_has(&app, |view| view.results.is_empty() && view.playlists.is_empty());
        assert_eq!(reopen().0, Section::UpNext);
        drop(uninstall());

        // A newer search may have found only songs, or only playlists.
        let found = |songs: usize, playlists: usize| Snapshot {
            results: Arc::new(vec![Track::default(); songs]),
            playlists: Arc::new(vec![drift_core::Playlist::default(); playlists]),
            ..Snapshot::default()
        };
        for (tab, view, shown) in [(0, found(0, 1), 1), (1, found(1, 0), 0), (0, found(1, 1), 0), (1, found(1, 1), 1)] {
            assert_eq!(tab_to_reopen((Section::Results, tab), &view), (Section::Results, shown));
        }
    }

    #[test]
    fn swapping_windows() {
        let clock = OffScreen::start();
        let app = demo();

        let wait = |ms: u64| {
            clock.set(clock.get() + Duration::from_millis(ms));
            update_timers_and_animations();
        };
        // Space in a window pauses the track, or plays it on: the window has the keyboard.
        let space = |window: &slint::Window| {
            let playing = app.engine.snapshot().playing;
            window.dispatch_event(WindowEvent::KeyPressed { text: " ".into() });
            window.dispatch_event(WindowEvent::KeyReleased { text: " ".into() });
            engine_has(&app, |view| view.playing != playing)
        };
        // The next song is taken out of Up next, and the windows hear of it.
        let remove = || {
            let view = app.engine.snapshot();
            let id = view.upcoming[0].id.clone();
            app.engine.send(Command::RemoveQueued(id.clone(), 0));
            let view = engine_has(&app, |view| view.undo.is_some() && view.upcoming[0].id != id);
            app.apply(&Snapshot { changed: changed::UNDO, ..Snapshot::clone(&view) });
        };
        assert_eq!(windows(&app), (None, None, false));
        app.show();
        assert_eq!(windows(&app), (Some(true), None, false));
        engine_has(&app, |view| !view.row_covers.is_empty());

        // What was removed just before can still be taken back in the mini player, and M brings back the same volume.
        let full = app.window().expect("the full window");
        full.set_field_text("kept".into());
        full.global::<Mute>().set_unmuted_volume(35);
        drop(full);
        remove();
        app.shrink();
        assert_eq!(windows(&app), (Some(false), Some(true), true));
        let mini = app.mini().expect("the mini player");
        assert_eq!(mini.get_line(), "Removed from Up next");
        assert_eq!(mini.global::<Mute>().get_unmuted_volume(), 35);
        // I still held down, or pressed afresh later.
        let presses_i = |window: &slint::Window, ms: u64| {
            wait(ms);
            window.dispatch_event(WindowEvent::KeyPressed { text: "i".into() });
            window.dispatch_event(WindowEvent::KeyReleased { text: "i".into() });
            wait(1);
            windows(&app).2
        };
        assert!(presses_i(mini.window(), 0));
        engine_has(&app, |view| view.row_covers.is_empty());
        space(mini.window());
        app.shrink();
        app.show();
        assert_eq!(windows(&app), (Some(false), Some(true), true));

        // Both follow the engine meanwhile.
        let current = Track::new("b", "Next song", "Artist");
        app.apply(&Snapshot { current, changed: changed::CURRENT, ..Snapshot::default() });
        assert_eq!(mini.get_track_title(), "Next song");
        assert_eq!(app.window().expect("the full window").get_track_title(), "Next song");

        // Back in the full window, the offer has the rest of its eight seconds.
        mini.global::<Mute>().set_unmuted_volume(45);
        wait(5000);
        let backdrops = app.backdrop_generation.get();
        assert_eq!(saved_place(&app.settings.lock()), None);
        app.spot.set(Some((40, 50)));
        app.expand("f");
        assert_eq!(windows(&app), (Some(true), None, false));
        let saved = |key| app.settings.lock().int(key, 0);
        assert_eq!((saved("mini/x"), saved("mini/y")), (40, 50));
        assert!(!mini.window().is_visible());
        drop(mini);
        assert_eq!(app.backdrop_generation.get(), backdrops + 1);
        engine_has(&app, |view| !view.row_covers.is_empty());
        let full = app.window().expect("the full window");
        space(full.window());
        assert_eq!((full.get_field_text().as_str(), full.get_section()), ("kept", Section::Liked));
        assert_eq!(full.global::<Mute>().get_unmuted_volume(), 45);
        assert!(full.get_undoing());
        wait(3001);
        assert!(!full.get_undoing());

        // What the mini player still offers goes on in the full window, whose own offer ran out meanwhile.
        remove();
        wait(7000);
        app.shrink();
        wait(2000);
        assert!(!full.get_undoing());
        app.expand("");
        assert!(full.get_undoing() && full.get_undo_text().ends_with("removed from Up next"));
        wait(8001);
        assert!(!full.get_undoing());

        // Neither way does a key still held swap back, and one pressed later does.
        assert!(presses_i(full.window(), 0));
        assert!(presses_i(app.mini().expect("the mini player").window(), 0));
        assert!(!presses_i(app.mini().expect("the mini player").window(), 300));
        assert!(!presses_i(full.window(), 0));

        // By the window's own callbacks, which swap once they are over.
        full.invoke_shrink();
        assert_eq!(windows(&app), (Some(true), None, false));
        wait(1);
        assert_eq!(windows(&app), (Some(false), Some(true), true));

        // On macOS a closed window is only minimized.
        if !cfg!(target_os = "macos") {
            // Whichever window hears of the close, neither stays on the screen without the app.
            let mini = app.mini().expect("the mini player");
            app.spot.set(Some((-60, 70)));
            full.window().dispatch_event(WindowEvent::CloseRequested);
            assert_eq!(saved_place(&app.settings.lock()), Some((-60, 70)));
            wait(1);
            assert_eq!(windows(&app), (None, None, true));
            assert!(!full.window().is_visible() && !mini.window().is_visible());

            app.show();
            assert_eq!(windows(&app), (None, Some(true), true));
            let mini = app.mini().expect("a new mini player");
            assert!(space(mini.window()).row_covers.is_empty());

            // The full window is built anew, with what was removed in the meantime still to be taken back.
            remove();
            let backdrops = app.backdrop_generation.get();
            mini.invoke_expand("".into());
            wait(1);
            assert_eq!(windows(&app), (Some(true), None, false));
            assert_eq!(app.backdrop_generation.get(), backdrops + 1);
            engine_has(&app, |view| !view.row_covers.is_empty());
            let full = app.window().expect("a new full window");
            space(full.window());
            assert_eq!(full.get_section(), Section::Liked);
            assert!(full.get_undoing() && full.get_undo_text().ends_with("removed from Up next"));

            // The window that shows is closed, as --hide-after does.
            app.shrink();
            let mini = app.mini().expect("the mini player");
            app.close();
            assert!(!mini.window().is_visible());
            wait(1);
            assert_eq!(windows(&app), (None, None, true));
            app.show();
            app.expand("");
            engine_has(&app, |view| !view.row_covers.is_empty());
            app.close();
            wait(1);
            assert_eq!(windows(&app), (None, None, false));
            engine_has(&app, |view| view.row_covers.is_empty());
        }
        drop(uninstall());
    }

    #[test]
    fn a_window_stays_until_the_other_is_there() {
        let clock = OffScreen::start();
        let app = demo();
        app.show();
        let events = Events::start();
        let windows = || windows(&app);
        let both = |small: bool| (Some(true), Some(true), small);

        app.shrink();
        assert_eq!(windows(), both(true));
        events.run();
        assert_eq!(windows(), (Some(false), Some(true), true));
        engine_has(&app, |view| view.row_covers.is_empty());
        // And the mini player until the full window is, its place kept.
        app.spot.set(Some((40, 50)));
        app.expand("");
        assert_eq!(windows(), both(false));
        assert_eq!(saved_place(&app.settings.lock()), Some((40, 50)));
        app.spot.take();
        events.run();
        assert_eq!(windows(), (Some(true), None, false));
        engine_has(&app, |view| !view.row_covers.is_empty());

        // Back before the mini player was there.
        app.shrink();
        app.expand("");
        events.run();
        assert_eq!(windows(), (Some(true), None, false));

        // Nothing is done to a window hidden before its wait is over.
        let full = app.window().expect("the full window");
        let done: fn(&Rc<App>, &MainWindow) = |app, _| app.spot.set(Some((1, 2)));
        app.once_made(&full, done);
        full.hide().expect("hidden");
        events.run();
        assert_eq!(app.spot.get(), None);
        full.show().expect("shown");
        app.once_made(&full, done);
        events.run();
        assert_eq!(app.spot.take(), Some((1, 2)));
        drop(full);

        // There and back and there again, all at once.
        app.shrink();
        app.expand("");
        app.shrink();
        assert_eq!(windows(), both(true));
        events.run();
        assert_eq!(windows(), (Some(false), Some(true), true));
        app.expand("");
        app.shrink();
        assert_eq!(windows(), both(true));
        events.run();
        assert_eq!(windows(), (Some(false), Some(true), true));
        app.expand("");
        app.shrink();
        app.expand("");
        assert_eq!(windows(), both(false));
        events.run();
        assert_eq!(windows(), (Some(true), None, false));
        engine_has(&app, |view| !view.row_covers.is_empty());

        // On macOS a closed window is only minimized.
        if !cfg!(target_os = "macos") {
            // Closed meanwhile, on either way and whichever comes first, neither comes back, and nothing keeps them.
            for (to_small, closed_first) in [(true, true), (true, false), (false, true), (false, false)] {
                app.shrink();
                if !to_small {
                    events.run();
                    app.expand("");
                }
                assert_eq!(windows(), both(to_small));
                let full = app.window().expect("the full window").as_weak();
                let mini = app.mini().expect("the mini player").as_weak();
                app.close();
                if !closed_first {
                    events.run();
                }
                clock.set(clock.get() + Duration::from_millis(1));
                update_timers_and_animations();
                assert!(full.upgrade().is_none() && mini.upgrade().is_none());
                events.run();
                assert_eq!(windows(), (None, None, to_small));
                app.show();
                events.run();
                assert_eq!(windows(), if to_small { (None, Some(true), true) } else { (Some(true), None, false) });
                // Built anew, the full window is waited for as well.
                if to_small {
                    app.expand("");
                    assert_eq!(windows(), both(false));
                    events.run();
                    assert_eq!(windows(), (Some(true), None, false));
                }
            }
        }
        // Ended while a window is on its way.
        app.shrink();
        drop(uninstall());
        drop(app);
        events.run();
    }

    /// The Palette layout, and how it hears of another snapshot.
    struct Palettes {
        screen: Screen<MainWindow>,
        state: Rc<RefCell<palette::State>>,
        seen: Rc<RefCell<Arc<Snapshot>>>,
    }

    impl Palettes {
        fn new(view: Snapshot) -> Self {
            let screen = Screen::laid_out(WindowLayout::Palette);
            let (window, heard) = (&screen.window, &screen.heard);
            hear_artists(&screen);
            window.on_toggle_pause(says(heard, "pause"));
            window.on_next(says(heard, "next"));
            window.on_dislike(says(heard, "dislike"));
            window.on_open_home(says(heard, "home"));
            window.on_open_liked(says(heard, "open liked"));
            window.on_play_genre(tells(heard, "genre"));
            window.on_play_similar(tells(heard, "similar"));
            window.on_play_playlist(tells(heard, "playlist"));
            window.on_change_volume(tells(heard, "volume"));
            window.on_seek(tells(heard, "seek"));
            window.on_unlike(tells(heard, "unlike"));
            window.on_submit(tells(heard, "submit"));
            window.on_set_repeat(tells(heard, "repeat"));
            window.on_pick_theme(tells(heard, "theme"));
            window.on_is_blank(|text| text.trim().is_empty());
            window.on_is_link(|text| is_link(&text));
            let theme = |id: &str| ThemeCard { id: id.into(), name: id.to_uppercase().into(), ..ThemeCard::default() };
            window.set_themes(model(vec![theme("one"), theme("two"), theme("three")]));
            window.set_current_theme("two".into());
            let state = Rc::new(RefCell::new(palette::State::default()));
            let seen = Rc::new(RefCell::new(Arc::new(view)));
            let (now, looks) = (Rc::clone(&seen), tells::<String>(heard, "look"));
            let show = move |theme: Option<String>| looks(theme.unwrap_or_else(|| "away".into()));
            palette::wire(window, &state, Rc::new(move || Arc::clone(&now.borrow())), Rc::new(show));
            let made = Self { screen, state, seen };
            let view = Arc::clone(&made.seen.borrow());
            copy(&made.screen.window, &view, true);
            made.state.borrow_mut().refresh(&made.screen.window, &view, true);
            made.screen.settle();
            made.screen.heard.take();
            made
        }

        fn tell(&self, view: Snapshot) {
            let view = Arc::new(view);
            self.seen.replace(Arc::clone(&view));
            self.screen.hear(&view);
            self.state.borrow_mut().refresh(&self.screen.window, &view, false);
        }

        fn picked(&self) -> String {
            let window = &self.screen.window;
            let row = window.get_palette_rows().row_data(index(window.get_palette_cursor()));
            row.map_or_else(String::new, |row| row.title.into())
        }

        fn titles(&self) -> Vec<String> {
            self.screen.window.get_palette_rows().iter().map(|row| row.title.into()).collect()
        }

        fn write(&self, text: &str) {
            text.chars().for_each(|c| _ = self.screen.key(c.to_string()));
            assert_eq!(self.screen.window.get_field_text(), text);
        }

        /// Goes to the row of this name and presses Enter there, once that counts.
        fn enter(&self, title: &str) -> String {
            for _ in 0..self.titles().len() {
                if self.picked() == title {
                    self.screen.wait(301);
                    return self.screen.key(Key::Return);
                }
                self.screen.key(Key::DownArrow);
            }
            panic!("no {title} in {:?}", self.titles());
        }

        fn crumb(&self) -> SharedString {
            self.screen.window.get_palette_crumb()
        }
    }

    #[test]
    fn the_palette_goes_into_its_lists_and_back() {
        let palette = Palettes::new(listened());
        let screen = &palette.screen;
        assert_eq!(palette.picked(), "Song x");
        // Up goes round to the last row, Down back.
        screen.key(Key::UpArrow);
        assert_eq!(palette.picked(), "Mini player");
        screen.key(Key::DownArrow);
        assert_eq!((palette.picked().as_str(), screen.key(Key::Return).as_str()), ("Song x", "play 0"));
        // The second press of a double Enter isn't for the next song.
        assert_eq!(screen.key(Key::Return), "");

        assert_eq!(palette.enter("Moods and genres"), "home");
        assert_eq!((palette.crumb().as_str(), palette.titles()), ("Moods and genres", vec!["Chill".to_owned()]));
        // Esc goes back to the row it came from, and so does Backspace.
        screen.key(Key::Escape);
        assert_eq!((palette.crumb().as_str(), palette.picked().as_str()), ("", "Moods and genres"));
        palette.enter("Moods and genres");
        screen.key(Key::Backspace);
        assert_eq!((palette.crumb().as_str(), palette.picked().as_str()), ("", "Moods and genres"));
        palette.enter("Moods and genres");
        // What is played leads back to the first list.
        assert_eq!(palette.enter("Chill"), "genre 7");
        assert_eq!((palette.crumb().as_str(), palette.picked().as_str()), ("", "Song x"));
        // There Esc clears the field, then opens the mini player, and held down does neither again.
        palette.write("abc");
        assert_eq!((screen.hold(Key::Escape).as_str(), screen.window.get_field_text().as_str()), ("", ""));
        assert_eq!(screen.key(Key::Escape), "shrink");
    }

    #[test]
    fn the_palette_answers_what_is_typed() {
        let palette = Palettes::new(listened());
        let screen = &palette.screen;
        // Drift's own songs at once, a liked one as such, then the search.
        palette.write("song");
        let songs = ["Songs", "Song c", "Song b", "Song d", "Song x", "Song y", "Search YouTube Music"];
        assert_eq!(palette.titles(), songs);
        assert_eq!(screen.key(Key::Return), "liked c");
        assert_eq!(screen.window.get_field_text(), "");
        // Letters are text here, whatever they do elsewhere, and a space within it too.
        palette.write("theme n");
        assert_eq!(palette.titles(), ["Search YouTube Music"]);
        screen.wait(301);
        assert_eq!(screen.key(Key::Return), "submit theme n");
        assert_eq!((palette.crumb().as_str(), palette.titles()), ("Search results", vec!["Searching…".to_owned()]));

        // The answers come in any order, and the cursor waits on the first until it is moved.
        let answer = |results: &str| Snapshot {
            query: "theme n".into(),
            results: named(results),
            playlists: Arc::new(vec![drift_core::Playlist { title: "Mix".into(), ..drift_core::Playlist::default() }]),
            changed: changed::RESULTS,
            ..listened()
        };
        palette.tell(answer(""));
        assert_eq!((palette.crumb().as_str(), palette.picked().as_str()), ("theme n", "Radio from all of them"));
        palette.tell(answer("rs"));
        assert_eq!(palette.picked(), "Song r");
        // The field narrows the results down.
        palette.write("mix");
        assert_eq!(palette.titles(), ["Playlists", "Mix"]);
        screen.wait(301);
        assert_eq!(screen.key(Key::Return), "playlist 0");
        // A link starts at once.
        palette.write("https://music.youtube.com/playlist?list=PLx");
        assert_eq!(palette.titles(), ["Start radio"]);
        screen.wait(301);
        assert_eq!(screen.key(Key::Return), "submit https://music.youtube.com/playlist?list=PLx");
        assert_eq!(palette.crumb(), "");
        // Another search has nothing of the last one's while it is asked.
        palette.write("other");
        palette.enter("Search YouTube Music");
        assert_eq!(palette.titles(), ["Searching…"]);
        // One of the three searches is in, without a find.
        palette.tell(Snapshot { changed: changed::RESULTS, ..listened() });
        assert_eq!(palette.titles(), ["Searching…"]);
        palette.tell(Snapshot { status: "Nothing found.".into(), changed: changed::STATUS, ..listened() });
        assert_eq!(palette.titles(), ["Nothing found."]);
    }

    #[test]
    fn the_palette_has_more_to_do_with_a_song() {
        let ids = ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"];
        let songs = |ids: &[&str]| Arc::new(ids.iter().map(|id| Track::new(*id, *id, "One, Two")).collect::<Vec<_>>());
        let view = Snapshot { upcoming: songs(&ids), ..listened() };
        let palette = Palettes::new(view.clone());
        let screen = &palette.screen;
        screen.key(Key::DownArrow);
        screen.key(Key::Tab);
        assert_eq!(palette.crumb(), "bbbbbbbbbbb");
        let all =
            ["Play", "Play next", "Like this track", "One", "Two", "Copy a link to this track", "Remove from Up next"];
        assert_eq!(palette.titles(), all);
        // The queue goes on meanwhile: the song is known by its id, not its place.
        palette.tell(Snapshot { upcoming: songs(&ids[1..]), changed: changed::UPCOMING, ..view.clone() });
        assert!(!palette.titles().contains(&"Play next".to_owned()));
        assert_eq!(palette.enter("Play"), "play 0");
        screen.wait(301);
        screen.key(Key::Tab);
        assert_eq!(
            (palette.crumb().as_str(), palette.enter("Remove from Up next").as_str()),
            ("bbbbbbbbbbb", "cross bbbbbbbbbbb")
        );
        assert_eq!(palette.crumb(), "");
        // Gone from Up next, there is nothing to be done with it.
        screen.wait(301);
        screen.key(Key::Tab);
        palette.tell(Snapshot { upcoming: songs(&ids[2..]), changed: changed::UPCOMING, ..view });
        assert_eq!(
            (palette.crumb().as_str(), palette.picked().as_str(), screen.key(Key::Return).as_str()),
            ("", "ccccccccccc", "")
        );
        // The mouse has it too.
        screen.wait(301);
        screen.click_on("What else to do with the song");
        assert_eq!(palette.crumb(), "ccccccccccc");
        screen.wait(301);
        screen.click_on("Back");
        assert_eq!(palette.crumb(), "");
        // A command has nothing more.
        palette.write("volume");
        assert_eq!(palette.picked(), "Volume");
        screen.key(Key::Tab);
        assert_eq!(palette.crumb(), "");
    }

    #[test]
    fn the_palette_opens_one_artist_after_another() {
        let palette = Palettes::new(listened());
        let screen = &palette.screen;
        palette.tell(Snapshot {
            liked_artists: card("x").artist.map(|a| Arc::new(a.similar.clone())).unwrap_or_default(),
            changed: changed::LIKED_ARTISTS,
            ..listened()
        });
        palette.enter("Liked");
        let first = palette.titles()[2].clone();
        let heard = palette.enter(&first);
        assert!(heard.starts_with("artist "), "{heard}");
        // The card of the artist before isn't this one's.
        palette.tell(Snapshot { changed: changed::POSITION, ..card("Before") });
        assert_eq!(palette.titles(), ["Loading…"]);
        palette.tell(Snapshot { changed: changed::ARTIST, ..card("First") });
        let other = palette.titles().last().cloned().expect("a similar artist");
        assert!(palette.enter(&other).starts_with("artist "));
        // Back on the first one, whose card has to be asked for again.
        assert_eq!(screen.key(Key::Escape), heard);
        assert_eq!((palette.crumb().as_str(), palette.titles()), (first.as_str(), vec!["Loading…".to_owned()]));
        // It can't be loaded.
        palette.tell(Snapshot { changed: changed::ARTIST, ..listened() });
        assert_eq!(palette.crumb(), "Liked");
    }

    #[test]
    fn the_palette_s_cursor_stays_where_a_list_put_it() {
        let palette = Palettes::new(listened());
        let screen = &palette.screen;
        let later = |bits: u32| {
            palette.tell(Snapshot { playing: false, changed: bits, ..listened() });
            screen.wait(301);
        };
        palette.enter("Settings");
        palette.enter("Theme");
        later(changed::PLAYING);
        assert_eq!((palette.picked().as_str(), screen.key(Key::Return).as_str()), ("TWO", "theme two"));
        later(changed::ROW_COVERS);
        assert_eq!(palette.picked(), "Theme");
        palette.enter("Layout");
        later(changed::PLAYING);
        assert_eq!(palette.picked(), "Palette");
        screen.key(Key::Escape);
        screen.key(Key::Escape);
        later(changed::ROW_COVERS);
        assert_eq!(palette.picked(), "Settings");
        // Of a song that is there twice it is the same one.
        palette.tell(Snapshot { upcoming: named("xyzy"), changed: changed::UPCOMING, ..listened() });
        palette.enter("Up next");
        "123".chars().for_each(|_| _ = screen.key(Key::DownArrow));
        screen.wait(301);
        screen.key(Key::Tab);
        assert_eq!(palette.crumb(), "Song y");
        screen.key(Key::Escape);
        assert_eq!(screen.window.get_palette_cursor(), 3);
    }

    #[test]
    fn the_palette_follows_a_song_under_an_artist_s_card() {
        let ids = ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"];
        let songs = |ids: &[&str]| Arc::new(ids.iter().map(|id| Track::new(*id, *id, "One")).collect::<Vec<_>>());
        let view = Snapshot { upcoming: songs(&ids), ..listened() };
        let palette = Palettes::new(view.clone());
        let screen = &palette.screen;
        let queue = |ids: &[&str]| {
            palette.tell(Snapshot { upcoming: songs(ids), changed: changed::UPCOMING, ..view.clone() });
        };
        screen.key(Key::DownArrow);
        screen.key(Key::Tab);
        palette.enter("One");
        queue(&ids[1..]);
        screen.key(Key::Escape);
        assert_eq!((palette.crumb().as_str(), palette.enter("Play").as_str()), ("bbbbbbbbbbb", "play 0"));
        // Once it has left Up next, the way back goes past it.
        screen.wait(301);
        screen.key(Key::Tab);
        palette.enter("One");
        queue(&ids[2..]);
        assert_eq!(palette.crumb(), "One");
        screen.key(Key::Escape);
        assert_eq!(palette.crumb(), "");
    }

    #[test]
    fn the_palette_tells_of_what_failed() {
        let palette = Palettes::new(listened());
        let screen = &palette.screen;
        // A similar artist: the card before isn't asked for again, which would take the error away.
        let artist = |name: &str| Snapshot { changed: changed::ARTIST, ..card(name) };
        let artists = card("x").artist.map(|artist| Arc::new(artist.similar.clone())).unwrap_or_default();
        palette.tell(Snapshot { liked_artists: artists, changed: changed::LIKED_ARTISTS, ..listened() });
        palette.enter("Liked");
        palette.enter(&palette.titles()[2].clone());
        palette.tell(artist("First"));
        palette.enter(palette.titles().last().expect("a similar artist"));
        let failed = changed::ARTIST | changed::ERROR;
        palette.tell(Snapshot { error: "No page".into(), changed: failed, ..listened() });
        assert_eq!((palette.crumb().as_str(), screen.heard.take().len()), ("Liked", 0));
        screen.key(Key::Escape);
        // A search can be asked for again, from the same place.
        palette.write("theme n");
        palette.enter("Search YouTube Music");
        let error = Snapshot { query: "theme n".into(), error: "No net".into(), changed: changed::ERROR, ..listened() };
        palette.tell(error);
        assert_eq!(palette.enter("Search YouTube Music"), "submit theme n");
        assert_eq!(palette.titles(), ["Searching…"]);
        screen.key(Key::Escape);
        assert_eq!(palette.crumb(), "");
    }

    #[test]
    fn the_palette_s_volume_is_set_with_the_mouse() {
        let palette = Palettes::new(Snapshot { volume: 70, ..listened() });
        let screen = &palette.screen;
        screen.window.on_set_volume(tells(&screen.heard, "set"));
        palette.write("volume");
        screen.wait(301);
        let row = screen.find("Volume").expect("the row");
        let heard: Vec<String> = (380..560)
            .step_by(20)
            .map(|x| screen.click(x as f32, row.center().y))
            .filter(|h| h.contains("set"))
            .collect();
        assert!(heard.len() > 3, "{heard:?} {:?}", screen.read());
    }

    #[test]
    fn the_palette_shows_a_theme_before_it_is_picked() {
        let palette = Palettes::new(listened());
        let screen = &palette.screen;
        palette.write("theme");
        screen.wait(301);
        assert_eq!((palette.picked().as_str(), screen.key(Key::Return).as_str()), ("Theme", ""));
        // On the one in use, and nothing is shown until the cursor moves.
        assert_eq!(palette.picked(), "TWO");
        assert_eq!(screen.key(Key::DownArrow), "look three");
        assert_eq!(screen.key(Key::UpArrow), "look away");
        assert_eq!(screen.key(Key::UpArrow), "look one");
        // Left, the one in use is back.
        assert_eq!(screen.key(Key::Escape), "look away");
        palette.enter("Settings");
        palette.enter("Theme");
        assert_eq!(screen.key(Key::DownArrow), "look three");
        screen.wait(301);
        assert_eq!(screen.key(Key::Return), "theme three, look away");
        assert_eq!(palette.crumb(), "Settings");
    }

    #[test]
    fn the_palette_s_other_keys_wait_for_an_empty_field() {
        let palette = Palettes::new(listened());
        let screen = &palette.screen;
        assert_eq!(screen.key(" "), "pause");
        assert_eq!(screen.hold(" "), "pause");
        assert_eq!(
            (screen.key(Key::RightArrow).as_str(), screen.key(Key::LeftArrow).as_str()),
            ("seek 10", "seek -10")
        );
        palette.write("a b");
        assert_eq!(screen.key(Key::LeftArrow), "");
        screen.key(Key::Escape);
        // On the volume the arrows set it, and Enter leaves it.
        palette.write("volume");
        assert_eq!((screen.key(Key::RightArrow).as_str(), screen.key(Key::Return).as_str()), ("volume 5", ""));
        screen.key(Key::Escape);
        // Next can be pressed again and again, what bans a track can't.
        assert_eq!((palette.enter("Next track").as_str(), screen.key(Key::Return).as_str()), ("next", "next"));
        assert_eq!(
            (palette.enter("Never play this track again").as_str(), screen.key(Key::Return).as_str()),
            ("dislike", "")
        );
        assert_eq!(palette.enter("Repeat this track"), "repeat true");

        // A panel has its keys, and the field has them again after it.
        palette.enter("Settings");
        palette.enter("Keyboard shortcuts");
        screen.settle();
        assert!(screen.window.get_help());
        assert_eq!(screen.key("n"), "next");
        assert_eq!(screen.key(Key::Return), "");
        screen.key(Key::Escape);
        screen.settle();
        assert!(!screen.window.get_help());
        palette.write("n");
        // The mini player's keys open what they do elsewhere.
        screen.window.invoke_open_from_mini("f".into());
        screen.settle();
        assert_eq!((palette.crumb().as_str(), screen.heard.take().join(", ").as_str()), ("Liked", "open liked"));
        screen.window.invoke_open_from_mini("".into());
        screen.settle();
        palette.write("b");
    }

    #[test]
    fn the_palette_s_rows_take_no_press_as_they_move() {
        let view = listened();
        let palette = Palettes::new(view.clone());
        let screen = &palette.screen;
        assert_eq!(screen.click_on("Song y, Artist"), "play 1");
        palette.tell(Snapshot { upcoming: named("yzw"), changed: changed::UPCOMING, ..view.clone() });
        assert_eq!(screen.click_on("Song z, Artist"), "");
        screen.wait(301);
        assert_eq!(screen.click_on("Song z, Artist"), "play 1");
        // The cursor stays on its song.
        screen.wait(301);
        palette.enter("Up next");
        screen.key(Key::DownArrow);
        assert_eq!(palette.picked(), "Song z");
        palette.tell(Snapshot { upcoming: named("wvz"), changed: changed::UPCOMING, ..view.clone() });
        assert_eq!(palette.picked(), "Song z");
        screen.wait(301);
        assert_eq!(screen.key(Key::Return), "play 2");
        // A long list follows the cursor.
        let many: String = ('a'..='z').collect();
        palette.tell(Snapshot { upcoming: named(&many), changed: changed::UPCOMING, ..view });
        palette.enter("Up next");
        screen.key(Key::UpArrow);
        assert_eq!(palette.picked(), "Song z");
        assert!(screen.find("Song z, Artist").is_some_and(|row| row.max_y() <= 560.0 - 66.0), "{:?}", screen.read());
    }

    #[test]
    fn the_palette_fits_a_small_window() {
        let palette = Palettes::new(listened());
        for language in ["en", "ru"] {
            for width in [600, 1000] {
                let window = &palette.screen.window;
                translated(&window.global::<Tr>(), language);
                window.window().set_size(PhysicalSize::new(width, 440));
                palette.state.borrow_mut().again(window, &listened());
                palette.screen.settle();
                let read = palette.screen.read();
                assert!(
                    read.iter().all(|(_, place)| place.min_x() >= 0.0 && place.max_x() <= width as f32),
                    "{read:?}"
                );
                let row = palette.screen.find("Song x, Artist").expect("the first song");
                assert!(row.width() <= 760.0 && (row.center().x - width as f32 / 2.0).abs() < 1.0, "{row:?}");
            }
        }
    }

    #[test]
    fn the_app_looks_at_a_theme_and_changes_to_the_palette_and_back() {
        let _platform = OffScreen::start();
        let app = demo();
        app.show_full();
        let window = app.window().expect("the window");
        window.set_field_text("typed".into());
        window.invoke_set_layout(WindowLayout::Palette);
        assert_eq!((app.layout(), window.get_field_text().as_str()), (WindowLayout::Palette, ""));
        assert!(window.get_palette_rows().row_count() > 5);
        let used = app.theme().0;
        let rows = || window.get_palette_rows().iter().map(|row| row.title.to_string()).collect::<Vec<_>>();
        let take = |title: &str| {
            let at = rows().iter().position(|row| row == title).unwrap_or_else(|| panic!("{title}: {:?}", rows()));
            window.invoke_palette_take(at as i32);
        };
        take("Settings");
        take("Theme");
        window.invoke_palette_move(false);
        let shown = app.theme().0;
        assert_ne!(shown, used);
        assert_eq!(app.settings.lock().string(THEME), "");
        window.invoke_palette_back();
        assert_eq!(app.theme().0, used);
        // Kept, once Enter was pressed on it.
        take("Theme");
        window.invoke_palette_move(false);
        window.invoke_palette_take(window.get_palette_cursor());
        assert_eq!((app.theme().0, app.settings.lock().string(THEME)), (shown.clone(), shown));
        // Another layout has none of the palette's lists.
        take("Layout");
        take("Classic");
        assert_eq!(app.layout(), WindowLayout::Classic);
        // A page whose card has gone meanwhile isn't there afterwards.
        window.set_section(Section::Artist);
        window.invoke_set_layout(WindowLayout::Palette);
        assert_eq!(window.get_palette_crumb(), "");
        window.invoke_set_layout(WindowLayout::Menu);
        assert_eq!(window.get_section(), Section::UpNext);
        uninstall();
    }

    #[test]
    fn every_layout_has_its_name_in_the_palette() {
        let named = palette::NAMES.map(|(_, layout)| layout);
        assert_eq!(named, LAYOUTS.map(|(_, layout)| layout));
    }

    /// The Glass layout on Up next, with a track of 200 seconds and nothing but the theme's colour behind its panels.
    fn glazed(width: u32, height: u32) -> Screen<MainWindow> {
        let screen = alone(WindowLayout::Glass);
        for (name, set) in [("next", MainWindow::on_next as fn(&MainWindow, _)), ("like", MainWindow::on_toggle_like)] {
            set(&screen.window, says(&screen.heard, name));
        }
        screen.window.on_dislike(says(&screen.heard, "dislike"));
        wire_glass(&screen.window, Rc::default());
        screen.window.window().set_size(PhysicalSize::new(width, height));
        screen.window.set_volume(50);
        screen.show(Section::UpNext);
        screen
    }

    #[test]
    fn the_glass_has_its_menu_and_player_at_any_width() {
        for (width, height) in [(600, 440), (759, 500), (760, 440), (860, 560), (1000, 680), (1600, 900)] {
            std::thread::spawn(move || {
                let screen = glazed(width, height);
                let case = format!("{width}x{height}");
                let inside = |name: &str| {
                    let place = screen.find(name).unwrap_or_else(|| panic!("no {name}: {case}"));
                    let (right, bottom) = (width as f32 - 12.0, height as f32 - 12.0);
                    assert!(place.min_x() >= 12.0 && place.max_x() <= right, "{name} {place:?}: {case}");
                    assert!(place.min_y() >= 12.0 && place.max_y() <= bottom, "{name} {place:?}: {case}");
                    place
                };
                // The menu: at the side, or in a narrow window under the player.
                for (name, section) in
                    [("Home", Section::Home), ("Liked", Section::Liked), ("Up next", Section::UpNext)]
                {
                    // The page has a text of the same name, but only the menu's is a button.
                    let (x, y) = if width < 760 { screen.spot(name) } else { (60.0, screen.in_glass(name).center().y) };
                    screen.click(x, y);
                    assert_eq!(screen.window.get_section(), section, "{name}: {case}");
                    screen.settle();
                    screen.heard.take();
                }
                let player = inside("Pause");
                let settings = inside("Settings");
                assert_eq!(settings.min_y() > player.max_y(), width < 760, "{case}");
                // The page ends over the player.
                let row = screen.find("Song x").or_else(|| screen.find("Song x, Artist"));
                assert!(row.is_none_or(|row| row.max_y() < player.min_y()), "{row:?}: {case}");

                let mut right = 0.0;
                for (name, says) in [
                    ("Previous track", None),
                    ("Pause", Some("pause")),
                    ("Next track", Some("next")),
                    ("Like this track", Some("like")),
                    ("More", Some("")),
                ] {
                    let place = inside(name);
                    assert!(place.min_x() >= right, "{name}: {case}");
                    right = place.max_x();
                    if let Some(says) = says {
                        assert_eq!(screen.click_on(name), says, "{name}: {case}");
                    }
                }
                // Behind the dots there is what the player may have no room for.
                for name in
                    ["Repeat this track", "Mute", "Never play this track again", "Mini player", "Keyboard shortcuts"]
                {
                    inside(name);
                }
                screen.key(Key::Escape);
                assert_eq!(screen.find("Keyboard shortcuts"), None, "{case}");
                assert_eq!(screen.window.get_section(), Section::UpNext, "Esc only closes that: {case}");
                screen.click_on("More");
                assert_eq!(screen.click_on("Never play this track again"), "dislike", "{case}");
                assert_eq!(screen.find("Keyboard shortcuts"), None, "{case}");
            })
            .join()
            .unwrap_or_else(|_| panic!("at {width}x{height}"));
        }
    }

    #[test]
    fn the_glass_hints_lie_over_its_player() {
        let screen = glazed(600, 440);
        for name in ["Home", "Settings", "Next track"] {
            let (x, y) = screen.spot(name);
            screen.window.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) });
            screen.wait(1);
            let before = screen.window.window().take_snapshot().expect("a picture");
            screen.wait(501);
            let after = screen.window.window().take_snapshot().expect("a picture");
            let rows = before.as_slice().chunks(600).zip(after.as_slice().chunks(600)).filter(|(a, b)| a != b).count();
            assert!(rows > 20, "{name}: {rows} rows of its hint are in sight");
        }
    }

    #[test]
    fn the_glass_closes_its_menu_for_the_mini_player() {
        let screen = glazed(1000, 680);
        screen.click_on("More");
        assert!(screen.find("Keyboard shortcuts").is_some());
        assert_eq!(screen.key("i"), "shrink");
        assert_eq!(screen.find("Keyboard shortcuts"), None);
    }

    #[test]
    fn the_glass_has_its_search_beside_the_page_s_name() {
        for language in ["en", "ru"] {
            for width in [600, 760, 860, 1000] {
                std::thread::spawn(move || {
                    let screen = glazed(width, 440);
                    let window = &screen.window;
                    translated(&window.global::<Tr>(), language);
                    let i18n = I18n::new(language);
                    window.set_playlist_url(LINK.into());
                    window.set_status("Something long that Drift is busy with at the moment".into());
                    screen.show(Section::Home);
                    let play = screen.find(&i18n.tr("Play my playlist")).expect("the playlist's button");
                    assert!(play.max_x() <= width as f32 - 20.0 - if width >= 860 { 260.0 } else { 190.0 }, "{play:?}");
                    assert_eq!(screen.find(&i18n.tr("Search")), None, "nothing to search for");
                    screen.key("/");
                    window.set_field_text("a song".into());
                    screen.settle();
                    let go = screen.find(&i18n.tr("Search")).expect("the button in the field");
                    assert!((go.center().y - play.center().y).abs() < 2.0, "{go:?} {play:?}");
                    assert_eq!(screen.click(go.center().x, go.center().y), "submit a song");
                })
                .join()
                .unwrap_or_else(|_| panic!("{language}, {width} px"));
            }
        }
    }

    #[test]
    fn the_glass_shows_the_cover_behind_it_unless_told_otherwise() {
        let _platform = OffScreen::start();
        let app = demo();
        app.show_full();
        let window = app.window().expect("the window");
        assert_eq!(app.backdrop().0, Backdrop::None);
        window.set_section(Section::Liked);
        let card = window.global::<Theme>().get_card();
        window.invoke_set_layout(WindowLayout::Glass);
        assert_eq!((app.settings.lock().string(LAYOUT).as_str(), window.get_section()), ("glass", Section::Liked));
        assert_eq!(app.backdrop().0, Backdrop::Cover);
        assert!(window.global::<Theme>().get_card().alpha() < 255, "the picture shows through the page's cards");
        // The picture is made on a thread; here it comes at once.
        let glass = window.global::<Glass>();
        let picture = || Picture { width: 2, height: 1, rgba: vec![200, 0, 0, 255, 0, 0, 200, 255] };
        let revision = glass.get_revision();
        app.show_backdrop(app.backdrop_generation.get(), Ok((backdrop::frost(&picture()), picture())));
        assert!(app.frost.borrow().is_some() && window.global::<Theme>().get_has_backdrop());
        assert_ne!(glass.get_revision(), revision, "the panels are drawn anew");
        // What the user picked counts more.
        app.set_background("none");
        assert_eq!(app.backdrop().0, Backdrop::None);
        assert!(app.frost.borrow().is_none() && !window.global::<Theme>().get_has_backdrop());
        app.set_background("theme");
        assert_eq!(app.backdrop().0, Backdrop::Cover);
        window.invoke_set_layout(WindowLayout::Menu);
        assert_eq!(app.backdrop().0, Backdrop::None);
        assert!(!window.global::<Theme>().get_has_backdrop());
        assert_eq!(window.global::<Theme>().get_card(), card);
        uninstall();
    }
}
