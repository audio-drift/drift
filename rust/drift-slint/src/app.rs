//! The app around the window, as `main.cpp` holds it together for the C++
//! one: the engine, Discord, the updater, the language and Omarchy's look,
//! and the window itself, which is built when shown and dropped when closed
//! while a track plays, so a radio in the background keeps only the engine.
//!
//! Everything here runs on Slint's thread. Other threads (the engine's
//! observer, the watchers, a second launch) reach it with [`with_app`]
//! through Slint's event loop.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use drift_core::{Track, is_link, link_id};
use drift_radio::discord::Discord;
use drift_radio::engine::{GenreSection as EngineSection, changed};
use drift_radio::i18n::{self, I18n, arg};
use drift_radio::report::{self, Report, redact};
use drift_radio::theme::{self, Look};
use drift_radio::updater::{self, Offer, Updater};
use drift_radio::{Command, CommandSender, Handle, Snapshot};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{GenreButton, GenreSection, MainWindow, SongRow, Theme, Tr, UpRow};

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

/// The app.
pub struct App {
    // Fields drop in this order: the window before the engine, which saves the position and ends mpv.
    window: RefCell<Option<MainWindow>>,
    pub engine: Handle,
    pub i18n: I18n,
    pub discord: Discord,
    pub updater: Updater,
    revision: Cell<i32>,
    look: Cell<Look>,
    offer: RefCell<Offer>,
    followers: RefCell<Vec<Follower>>,
    /// What the last run's panic left, until it is reported or dismissed.
    crash: RefCell<Option<String>>,
    /// A report is being put together, so a second press doesn't open a second tab.
    reporting: Arc<AtomicBool>,
}

impl App {
    pub fn new(engine: Handle, i18n: I18n, discord: Discord, updater: Updater) -> Self {
        Self {
            window: RefCell::default(),
            engine,
            i18n,
            discord,
            updater,
            revision: Cell::new(0),
            look: Cell::new(Look { accent: theme::accent(), radius: 0 }),
            offer: RefCell::default(),
            followers: RefCell::default(),
            crash: RefCell::default(),
            reporting: Arc::default(),
        }
    }

    pub fn sender(&self) -> CommandSender {
        self.engine.sender()
    }

    /// Adds something that hears each snapshot after the window.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn follow(&self, follower: Follower) {
        follower(self, &self.engine.snapshot());
        self.followers.borrow_mut().push(follower);
    }

    /// A translation in the language in use.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn tr(&self, source: &str) -> String {
        self.i18n.tr(source)
    }

    /// The window, if it is built.
    pub fn window(&self) -> Option<MainWindow> {
        self.window.borrow().as_ref().map(ComponentHandle::clone_strong)
    }

    /// Hears a snapshot of the engine.
    pub fn apply(&self, view: &Snapshot) {
        if let Some(window) = self.window() {
            copy(&window, view, false);
        }
        for follower in self.followers.borrow().iter() {
            follower(self, view);
        }
    }

    /// Shows the window, building it if it was closed.
    pub fn show(self: &Rc<Self>) {
        if let Some(window) = self.window() {
            let _ = window.show();
            raise(&window);
            return;
        }
        let window = match MainWindow::new() {
            Ok(window) => window,
            Err(e) => {
                eprintln!("drift: {e}");
                drift_radio::log::note("window", &e.to_string());
                return;
            }
        };
        self.wire(&window);
        let view = self.engine.snapshot();
        window.set_field_text(view.playlist_url.as_str().into());
        window.set_windows(cfg!(windows));
        window.set_discord(self.discord.enabled());
        window.set_crashed(self.crash.borrow().is_some());
        set_offer(&window, &self.offer.borrow());
        set_look(&window, self.look.get());
        window.global::<Tr>().set_revision(self.revision.get());
        copy(&window, &view, true);
        let _ = window.show();
        window.invoke_focus_content();
        *self.window.borrow_mut() = Some(window);
    }

    /// The window was closed: with a track the radio goes on without it.
    fn closed(self: &Rc<Self>) -> CloseRequestResponse {
        if self.engine.snapshot().current.id.is_empty() {
            let _ = slint::quit_event_loop();
            return CloseRequestResponse::HideWindow;
        }
        if cfg!(target_os = "macos") {
            // A click on the Dock icon brings a minimized window back; a closed one it can't.
            if let Some(window) = self.window() {
                window.window().set_minimized(true);
            }
            return CloseRequestResponse::KeepWindowShown;
        }
        // Not from inside the window's own callback.
        slint::Timer::single_shot(Duration::ZERO, || {
            with_app(|app| drop(app.window.take()));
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
            }
            self.engine.send(Command::SetLanguage(self.i18n.language()));
            for follower in self.followers.borrow().iter() {
                follower(self, &self.engine.snapshot());
            }
        }
    }

    /// The accent or the rounding changed, or may have.
    pub fn set_look(&self, look: Look) {
        if look != self.look.replace(look)
            && let Some(window) = self.window()
        {
            set_look(&window, look);
        }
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
        for follower in self.followers.borrow().iter() {
            follower(self, &self.engine.snapshot());
        }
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
        let id = link_id(line);
        if !id.is_empty() {
            self.engine.send(Command::PlayId(id));
        }
        self.show();
    }

    fn wire(self: &Rc<Self>, window: &MainWindow) {
        let tr = window.global::<Tr>();
        let i18n = self.i18n.clone();
        tr.on_translate(move |text, _| i18n.tr(&text).into());
        let i18n = self.i18n.clone();
        tr.on_translate_arg(move |text, value, _| arg(&i18n.tr(&text), &[&value]).into());

        window.on_is_link(|text| is_link(&text));
        window.on_is_blank(|text| text.trim().is_empty());
        window.on_latin(|text| latin(&text));

        let send = |make: fn() -> Command| {
            let engine = self.sender();
            move || engine.send(make())
        };
        window.on_clear_results(send(|| Command::ClearResults));
        window.on_load_genres(send(|| Command::LoadGenres));
        window.on_toggle_pause(send(|| Command::TogglePause));
        window.on_next(send(|| Command::Next));
        window.on_previous(send(|| Command::Previous));
        window.on_dislike(send(|| Command::Dislike));

        let send_with = |make: fn(i32) -> Command| {
            let engine = self.sender();
            move |value: i32| engine.send(make(value))
        };
        window.on_play_similar(send_with(|i| Command::PlaySimilar(index(i))));
        window.on_play_playlist(send_with(|i| Command::PlayPlaylist(index(i))));
        window.on_play_genre(send_with(|i| Command::PlayGenre(index(i))));
        window.on_play_queued(send_with(|i| Command::PlayQueued(index(i))));
        window.on_seek(send_with(|s| Command::Seek(i64::from(s))));
        window.on_seek_to(send_with(|s| Command::SeekTo(i64::from(s))));
        window.on_change_volume(send_with(|v| Command::ChangeVolume(i64::from(v))));
        window.on_set_volume(send_with(|v| Command::SetVolume(i64::from(v))));

        let engine = self.sender();
        window.on_submit(move |text| engine.send(Command::Submit(text.into())));
        let engine = self.sender();
        window.on_play_query(move |text| engine.send(Command::PlayQuery(text.into())));
        let engine = self.sender();
        window.on_set_normalize(move |on| engine.send(Command::SetNormalize(on)));
        let engine = self.sender();
        window.on_set_repeat(move |on| engine.send(Command::SetRepeat(on)));
        let engine = self.sender();
        window.on_next_browser(move || engine.send(Command::NextBrowser));

        let app = Rc::downgrade(self);
        let weak = window.as_weak();
        window.on_set_discord(move |on| {
            if let Some(app) = app.upgrade() {
                app.discord.set_enabled(on);
            }
            if let Some(window) = weak.upgrade() {
                window.set_discord(on);
            }
        });
        let app = Rc::downgrade(self);
        window.on_install_update(move || {
            if let Some(app) = app.upgrade() {
                app.install_update();
            }
        });
        let app = Rc::downgrade(self);
        window.on_report_bug(move || {
            if let Some(app) = app.upgrade() {
                app.report_bug();
            }
        });
        let app = Rc::downgrade(self);
        window.on_dismiss_crash(move || {
            if let Some(app) = app.upgrade() {
                app.set_crash(None);
            }
        });
        window.on_quit(|| {
            let _ = slint::quit_event_loop();
        });

        let app = Rc::downgrade(self);
        window.window().on_close_requested(move || match app.upgrade() {
            Some(app) => app.closed(),
            None => CloseRequestResponse::HideWindow,
        });
    }
}

/// A model row's index; a negative one matches no row.
fn index(value: i32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// Brings a shown window to the front.
fn raise(window: &MainWindow) {
    use slint::winit_030::WinitWindowAccessor;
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

fn set_look(window: &MainWindow, look: Look) {
    let theme = window.global::<Theme>();
    let [r, g, b] = look.accent;
    theme.set_accent(slint::Color::from_rgb_u8(r, g, b));
    theme.set_accent_foreground(if look.dark_foreground() {
        slint::Color::from_rgb_u8(0, 0, 0)
    } else {
        slint::Color::from_rgb_u8(255, 255, 255)
    });
    theme.set_radius(look.radius as f32);
}

fn set_offer(window: &MainWindow, offer: &Offer) {
    window.set_update_version(offer.version.as_str().into());
    window.set_update_ready(offer.ready);
}

/// A key's letter where it sits on a US keyboard, for the Russian layout's
/// letters, so the single-key shortcuts work on either; lowercase.
fn latin(text: &str) -> SharedString {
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

fn length(track: &Track) -> SharedString {
    if track.duration > 0.0 { clock(track.duration) } else { SharedString::new() }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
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

/// Copies what changed in a snapshot into the window; `all` for a window just built.
pub fn copy(window: &MainWindow, view: &Snapshot, all: bool) {
    let changed = |bits: u32| all || view.changed(bits);
    if changed(changed::CURRENT) {
        window.set_has_track(!view.current.id.is_empty());
        window.set_track_title(view.current.title.as_str().into());
        window.set_artist(view.current.artist.as_str().into());
        window.set_from_playlist(view.current.from_playlist);
        window.set_has_previous(view.has_previous);
    }
    if changed(changed::CURRENT | changed::PLAYING) {
        window.set_playing(view.playing);
    }
    if changed(changed::GENRE) {
        window.set_genre(view.genre.as_str().into());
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
    if changed(changed::QUALITY) {
        window.set_quality(view.quality.as_str().into());
    }
    if changed(changed::COOKIES) {
        window.set_browser(view.cookies.as_str().into());
    }
    if changed(changed::COVER) {
        match &view.cover {
            Some((_, cover)) => {
                let pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                    &cover.rgba,
                    cover.side,
                    cover.side,
                );
                window.set_cover(slint::Image::from_rgba8(pixels));
                window.set_has_cover(true);
            }
            None => {
                window.set_has_cover(false);
                window.set_cover(slint::Image::default());
            }
        }
    }
    if changed(changed::UPCOMING) {
        let rows = view.upcoming.iter().map(|t| UpRow {
            title: t.title.as_str().into(),
            artist: t.artist.as_str().into(),
            from_playlist: t.from_playlist,
            length: length(t),
        });
        window.set_upcoming(model(rows.collect()));
    }
    if changed(changed::GENRES) {
        window.set_genres(sections(&view.genres));
        window.set_loading_genres(view.loading_genres);
    }
    if changed(changed::RESULTS) {
        window.set_query(view.query.as_str().into());
        let songs = view.results.iter().map(|t| SongRow {
            title: t.title.as_str().into(),
            details: t.artist.as_str().into(),
            length: length(t),
        });
        window.set_results(model(songs.collect()));
        let playlists = view.playlists.iter().map(|p| SongRow {
            title: p.title.as_str().into(),
            details: p.details.as_str().into(),
            length: SharedString::new(),
        });
        window.set_playlists(model(playlists.collect()));
        if !all {
            window.invoke_results_arrived();
        }
    }
}

/// Observers on the engine's thread besides Discord.
pub type Others = Arc<std::sync::Mutex<Vec<drift_radio::engine::Observer>>>;

/// The engine's observer: Discord on the engine's thread, the rest on Slint's.
/// `others` (MPRIS, the system's media controls) can be added once the engine runs.
pub fn observer(discord: Discord, others: Others) -> drift_radio::engine::Observer {
    Arc::new(move |view: &Arc<Snapshot>| {
        discord.notify(view);
        for other in others.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter() {
            other(view);
        }
        let view = Arc::clone(view);
        post(move |app| app.apply(&view));
    })
}
