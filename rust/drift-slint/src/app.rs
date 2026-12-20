//! The app around the window, as `main.cpp` holds it together for the C++
//! one: the engine, Discord, the updater, the language, the theme and the
//! background,
//! and the window itself, which is built when shown and dropped when closed
//! while a track plays, so a radio in the background keeps only the engine.
//!
//! Everything here runs on Slint's thread. Other threads (the engine's
//! observer, the watchers, a second launch) reach it with [`with_app`]
//! through Slint's event loop.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use drift_core::{Track, is_link, link_id};
use drift_radio::backdrop::{self, Picture};
use drift_radio::discord::Discord;
use drift_radio::engine::{GenreSection as EngineSection, Undo, changed};
use drift_radio::i18n::{self, I18n, arg};
use drift_radio::report::{self, Report, redact};
use drift_radio::settings::Shared;
use drift_radio::theme::{self, Look};
use drift_radio::themes::{self, Backdrop, Palette, Rgba};
use drift_radio::updater::{self, Offer, Updater};
use drift_radio::{Command, CommandSender, Handle, Snapshot};
use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{GenreButton, GenreSection, LikedRow, MainWindow, SongRow, Theme, ThemeCard, Tr, UpRow};

/// The theme's id.
const THEME: &str = "theme";
/// "theme" (the theme's own background), "none", "cover" or "image".
const BACKGROUND: &str = "background";
const BACKGROUND_IMAGE: &str = "background/image";
/// Set once the user moves the slider; until then the theme's.
const BACKGROUND_BLUR: &str = "background/blur";
const BACKGROUND_DIM: &str = "background/dim";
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

/// The app.
pub struct App {
    // Fields drop in this order: the window before the engine, which saves the position and ends mpv.
    window: RefCell<Option<MainWindow>>,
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
    offer: RefCell<Offer>,
    followers: RefCell<Vec<Follower>>,
    /// What the last run's panic left, until it is reported or dismissed.
    crash: RefCell<Option<String>>,
    /// A report is being put together, so a second press doesn't open a second tab.
    reporting: Arc<AtomicBool>,
}

impl App {
    pub fn new(engine: Handle, i18n: I18n, discord: Discord, updater: Updater, settings: Shared) -> Self {
        Self {
            window: RefCell::default(),
            engine,
            i18n,
            discord,
            updater,
            revision: Cell::new(0),
            look: Cell::new(Look { accent: theme::accent(), radius: 0 }),
            settings,
            themes: RefCell::new(themes::list(themes::themes_dir().as_deref())),
            backdrop: RefCell::default(),
            backdrop_generation: Cell::new(0),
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

    /// The window, if it is built.
    pub fn window(&self) -> Option<MainWindow> {
        self.window.borrow().as_ref().map(ComponentHandle::clone_strong)
    }

    /// Hears a snapshot of the engine.
    pub fn apply(&self, view: &Snapshot) {
        if let Some(window) = self.window() {
            copy(&window, view, false);
            if view.changed(changed::COVER) && self.backdrop().0 == Backdrop::Cover {
                self.refresh_backdrop(true);
            }
        }
        self.tell_followers(view);
    }

    fn tell_followers(&self, view: &Snapshot) {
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
        self.engine.send(Command::RowCovers(true));
        let view = self.engine.snapshot();
        window.set_field_text(view.playlist_url.as_str().into());
        window.set_windows(cfg!(windows));
        window.set_drops(!cfg!(target_os = "linux"));
        window.set_discord(self.discord.enabled());
        window.set_crashed(self.crash.borrow().is_some());
        set_offer(&window, &self.offer.borrow());
        self.paint(&window);
        window.global::<Tr>().set_revision(self.revision.get());
        copy(&window, &view, true);
        let _ = window.show();
        window.invoke_focus_content();
        *self.window.borrow_mut() = Some(window);
        self.refresh_backdrop(true);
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
            with_app(|app| {
                drop(app.window.take());
                app.engine.send(Command::RowCovers(false));
                app.backdrop.take();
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
            }
            self.engine.send(Command::SetLanguage(self.i18n.language()));
            self.tell_followers(&self.engine.snapshot());
        }
    }

    /// The system's accent or rounding changed, or may have.
    pub fn set_look(&self, look: Look) {
        if look != self.look.replace(look)
            && let Some(window) = self.window()
        {
            self.paint(&window);
        }
    }

    /// The theme in use.
    fn theme(&self) -> (String, Palette) {
        let id = self.settings.lock().string(THEME);
        let themes = self.themes.borrow();
        themes::find(&themes, &id)
            .map_or_else(|| (themes::DEFAULT.to_owned(), Palette::default()), |t| (t.id.clone(), t.palette.clone()))
    }

    /// The background in use, its blur and its dimming in percent: the theme's unless the user chose.
    fn backdrop(&self) -> (Backdrop, u32, u32) {
        let (_, palette) = self.theme();
        let settings = self.settings.lock();
        let backdrop = match settings.string(BACKGROUND).as_str() {
            "none" => Backdrop::None,
            "cover" => Backdrop::Cover,
            "image" => match settings.string(BACKGROUND_IMAGE) {
                path if path.is_empty() => Backdrop::None,
                path => Backdrop::Image(PathBuf::from(path)),
            },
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

    /// Puts the theme, the system's look and the background's settings in the window.
    fn paint(&self, window: &MainWindow) {
        let (id, palette) = self.theme();
        let look = self.look.get();
        let theme = window.global::<Theme>();
        theme.set_background(color(palette.background));
        theme.set_card(color(palette.surface));
        theme.set_control(color(palette.control));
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
        theme.set_radius(palette.radius.unwrap_or(look.radius) as f32);
        theme.set_light(palette.light);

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
        window.set_current_theme(id.into());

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

    /// Gets the background picture ready, on a thread, if it changed or `again`.
    fn refresh_backdrop(&self, again: bool) {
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
                clear_backdrop(&window);
                return;
            }
            Backdrop::Cover => match self.engine.snapshot().cover.clone() {
                Some((_, cover)) => {
                    Box::new(move || backdrop::from_cover(&cover, blur).ok_or_else(|| "a broken cover".to_owned()))
                }
                None => {
                    clear_backdrop(&window);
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
            let picture = work();
            post(move |app| app.show_backdrop(generation, picture));
        });
    }

    fn show_backdrop(&self, generation: u64, picture: Result<Picture, String>) {
        if generation != self.backdrop_generation.get() {
            return;
        }
        let Some(window) = self.window() else { return };
        match picture {
            Ok(picture) => {
                let theme = window.global::<Theme>();
                theme.set_backdrop(image(&picture.rgba, picture.width, picture.height));
                theme.set_has_backdrop(true);
            }
            Err(e) => {
                clear_backdrop(&window);
                window.set_background_error(arg(&self.i18n.tr("Can't open the picture: %1"), &[&e]).into());
            }
        }
    }

    /// The theme picked in Appearance.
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
        if let Some(window) = self.window() {
            self.paint(&window);
            self.refresh_backdrop(false);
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
        window.on_undo(send(|| Command::Undo));
        window.on_toggle_like(send(|| Command::ToggleLike));
        window.on_play_likes(send(|| Command::PlayLikes));
        window.on_next_browser(send(|| Command::NextBrowser));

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

        let send_text = |make: fn(String) -> Command| {
            let engine = self.sender();
            move |text: SharedString| engine.send(make(text.into()))
        };
        window.on_submit(send_text(Command::Submit));
        window.on_play_query(send_text(Command::PlayQuery));
        window.on_unlike(send_text(Command::Unlike));
        window.on_play_liked(send_text(Command::PlayLiked));
        window.on_like_queued(send_text(Command::LikeQueued));

        let send_row = |make: fn(String, usize) -> Command| {
            let engine = self.sender();
            move |id: SharedString, row: i32| engine.send(make(id.into(), index(row)))
        };
        window.on_play_next(send_row(Command::PlayNext));
        window.on_remove_queued(send_row(Command::RemoveQueued));

        let engine = self.sender();
        window.on_set_normalize(move |on| engine.send(Command::SetNormalize(on)));
        let engine = self.sender();
        window.on_set_repeat(move |on| engine.send(Command::SetRepeat(on)));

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
        window.on_pick_theme(move |id| {
            if let Some(app) = app.upgrade() {
                app.pick_theme(&id);
            }
        });
        let app = Rc::downgrade(self);
        window.on_set_background(move |mode| {
            if let Some(app) = app.upgrade() {
                app.set_background(&mode);
            }
        });
        let app = Rc::downgrade(self);
        window.on_set_blur(move |blur| {
            if let Some(app) = app.upgrade() {
                app.set_blur(blur);
            }
        });
        let app = Rc::downgrade(self);
        window.on_set_dim(move |dim| {
            if let Some(app) = app.upgrade() {
                app.set_dim(dim);
            }
        });
        let call = |work: fn(&App)| {
            let app = Rc::downgrade(self);
            move || {
                if let Some(app) = app.upgrade() {
                    work(&app);
                }
            }
        };
        window.on_choose_image(call(App::choose_image));
        window.on_open_themes_folder(call(App::open_themes_folder));
        window.on_reload_themes(call(App::reload_themes));
        window.on_install_update(call(App::install_update));
        window.on_report_bug(call(App::report_bug));
        window.on_dismiss_crash(call(|app| app.set_crash(None)));
        // A picture dropped onto the window becomes its background (X11, Windows and macOS: winit has no drops on Wayland).
        {
            use slint::winit_030::winit::event::WindowEvent;
            use slint::winit_030::{EventResult, WinitWindowAccessor};
            let app = Rc::downgrade(self);
            window.window().on_winit_window_event(move |_, event| {
                if let WindowEvent::DroppedFile(path) = event
                    && is_picture(path)
                    && let Some(app) = app.upgrade()
                {
                    app.set_image(path);
                    return EventResult::PreventDefault;
                }
                EventResult::Propagate
            });
        }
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

fn color([r, g, b, a]: Rgba) -> slint::Color {
    slint::Color::from_argb_u8(a, r, g, b)
}

fn image(rgba: &[u8], width: u32, height: u32) -> slint::Image {
    slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(rgba, width, height))
}

fn clear_backdrop(window: &MainWindow) {
    let theme = window.global::<Theme>();
    theme.set_has_backdrop(false);
    theme.set_backdrop(slint::Image::default());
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

fn clock(seconds: f64) -> SharedString {
    let s = seconds.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60).into()
}

fn length(track: &Track) -> SharedString {
    if track.duration > 0.0 { clock(track.duration) } else { SharedString::new() }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

/// Makes `model` hold `rows`, touching only those that differ, so the elements drawn for them stay.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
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

/// Up next's rows. Those `drawn` before lend their pictures, as a picture only equals itself.
fn up_rows(view: &Snapshot, drawn: &VecModel<UpRow>) -> Vec<UpRow> {
    let liked: HashSet<&str> = view.likes.iter().map(|t| t.id.as_str()).collect();
    let covers: HashMap<SharedString, slint::Image> =
        drawn.iter().filter(|row| row.has_cover).map(|row| (row.id, row.cover)).collect();
    let row = |t: &Track| {
        let cover = view.row_covers.get(&t.id).map(|cover| {
            covers.get(t.id.as_str()).cloned().unwrap_or_else(|| image(&cover.rgba, cover.side, cover.side))
        });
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

/// Whether a song in Up next gives its row to another; songs added at the end move none.
fn moves(drawn: &VecModel<UpRow>, rows: &[UpRow]) -> bool {
    rows.len() < drawn.row_count() || drawn.iter().zip(rows).any(|(old, new)| old.id != new.id)
}

/// What the undo bar says was done.
fn undo_text(tr: &Tr, undo: &Undo) -> SharedString {
    if undo.title.is_empty() {
        let text = if undo.disliked { "This track won't play again" } else { "Removed from Up next" };
        return tr.invoke_tr(text.into());
    }
    let mut title: String = undo.title.chars().take(TITLE_IN_UNDO).collect();
    if title.len() < undo.title.len() {
        title.truncate(title.trim_end().len());
        title.push('…');
    }
    let text = if undo.disliked { "“%1” won't play again" } else { "“%1” removed from Up next" };
    tr.invoke_arg(text.into(), title.into())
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
fn copy(window: &MainWindow, view: &Snapshot, all: bool) {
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
        window.set_likes_radio(view.likes_radio);
    }
    if changed(changed::CURRENT | changed::LIKES) {
        window.set_liked(view.liked);
    }
    if changed(changed::LIKES) {
        let rows = view.likes.iter().map(|t| LikedRow {
            id: t.id.as_str().into(),
            title: t.title.as_str().into(),
            artist: t.artist.as_str().into(),
            length: length(t),
        });
        window.set_likes(model(rows.collect()));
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
                window.set_cover(image(&cover.rgba, cover.side, cover.side));
                window.set_has_cover(true);
            }
            None => {
                window.set_has_cover(false);
                window.set_cover(slint::Image::default());
            }
        }
    }
    if all {
        window.set_upcoming(model(Vec::new()));
    }
    if changed(changed::UPCOMING | changed::LIKES | changed::ROW_COVERS)
        && let Some(shown) = window.get_upcoming().as_any().downcast_ref::<VecModel<UpRow>>()
    {
        // The rows stay in place as covers and likes come, so the buttons under the mouse do too.
        let rows = up_rows(view, shown);
        let moves = moves(shown, &rows);
        sync(shown, rows);
        if moves {
            window.invoke_queue_moved();
        }
    }
    // A window just built doesn't offer what the user did before it.
    if !all && view.changed(changed::UNDO) {
        if let Some(undo) = &view.undo {
            window.set_undo_text(undo_text(&window.global::<Tr>(), undo));
            window.invoke_show_undo();
        } else {
            window.invoke_hide_undo();
        }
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

#[cfg(test)]
mod tests {
    use drift_radio::Cover;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent, update_timers_and_animations};
    use slint::{LogicalPosition, PhysicalSize, PlatformError};

    use super::*;

    /// Windows that are never on a screen, and a clock the test moves.
    struct OffScreen {
        window: Rc<MinimalSoftwareWindow>,
        clock: Rc<Cell<Duration>>,
    }

    impl Platform for OffScreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.window.clone())
        }

        fn duration_since_start(&self) -> Duration {
            self.clock.get()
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
        let drawn = VecModel::from(up_rows(&view, &VecModel::default()));
        view.row_covers = Arc::new([cover("a"), cover("b")].into());
        let rows = up_rows(&view, &drawn);
        assert!(drawn.row_data(0).is_some_and(|row| row.has_cover && row == rows[0]));
        assert!(drawn.row_data(1).is_some_and(|row| !row.has_cover));
        assert!(rows[1].has_cover);
        assert_eq!((rows[0].liked, rows[1].liked), (false, true));
    }

    // The middles of the buttons on Up next's rows and of the undo bar's, in a Screen's window.
    const FIRST: f32 = 436.0;
    const HEART: f32 = 468.0;
    const CROSS: f32 = 500.0;
    const UNDO: (f32, f32) = (520.0, 524.0);

    /// The middle of a row in Up next.
    fn row(row: u8) -> f32 {
        293.0 + 48.0 * f32::from(row) + 24.0
    }

    /// The window off screen, 600 px wide, and what its callbacks heard.
    struct Screen {
        window: MainWindow,
        clock: Rc<Cell<Duration>>,
        heard: Rc<RefCell<Vec<String>>>,
    }

    impl Screen {
        /// One for each test: Slint keeps a platform per thread.
        fn new() -> Self {
            let clock = Rc::new(Cell::new(Duration::ZERO));
            let adapter = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            let platform = OffScreen { window: Rc::clone(&adapter), clock: Rc::clone(&clock) };
            slint::platform::set_platform(Box::new(platform)).expect("the thread's only platform");
            let window = MainWindow::new().expect("a window off screen");
            adapter.set_size(PhysicalSize::new(600, 560));
            window.show().expect("shown off screen");
            window.invoke_focus_content();

            let heard = Rc::new(RefCell::new(Vec::new()));
            let hears = |what: &'static str| {
                let heard = Rc::clone(&heard);
                move |id: SharedString| heard.borrow_mut().push(format!("{what} {id}"))
            };
            let (first, heart, cross, play) = (hears("first"), hears("heart"), hears("cross"), hears("play"));
            window.on_play_next(move |id, _| first(id));
            window.on_like_queued(heart);
            window.on_remove_queued(move |id, _| cross(id));
            window.on_play_queued(move |row| play(row.to_string().into()));
            let undo = Rc::clone(&heard);
            window.on_undo(move || undo.borrow_mut().push("undo".to_owned()));
            window.on_latin(|text| latin(&text));
            let tr = window.global::<Tr>();
            tr.on_translate(|text, _| text);
            tr.on_translate_arg(|text, value, _| arg(&text, &[&value]).into());
            Self { window, clock, heard }
        }

        fn click(&self, x: f32, y: f32) -> String {
            let (position, button) = (LogicalPosition::new(x, y), PointerEventButton::Left);
            let window = self.window.window();
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
            self.heard.take().join(", ")
        }

        fn key(&self, text: &str) -> String {
            let text = SharedString::from(text);
            self.window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            self.window.window().dispatch_event(WindowEvent::KeyReleased { text });
            self.heard.take().join(", ")
        }

        fn wait(&self, ms: u64) {
            self.clock.set(self.clock.get() + Duration::from_millis(ms));
            update_timers_and_animations();
        }

        fn hear(&self, view: &Snapshot) {
            copy(&self.window, view, false);
            update_timers_and_animations();
        }
    }

    /// A song was taken out of Up next, or disliked.
    fn undoable(title: &str, disliked: bool) -> Snapshot {
        let undo = Some(Undo { title: title.to_owned(), disliked });
        Snapshot { upcoming: songs("abcdefgh"), undo, changed: changed::UNDO, ..Snapshot::default() }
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
        assert_eq!(click(CROSS, row(4)), "cross m");
        queue("efghijkl");
        assert_eq!(click(CROSS, row(4)), "");
        wait(301);
        assert_eq!(click(CROSS, row(4)), "cross l");
    }

    #[test]
    fn the_undo_bar_shows_for_eight_seconds() {
        let screen = Screen::new();
        let undone = Snapshot { undo: None, ..undoable("", false) };

        // A window just built shows no old one.
        copy(&screen.window, &undoable("Song", false), true);
        assert_eq!((screen.key("z"), screen.click(UNDO.0, UNDO.1)), (String::new(), "play 4".to_owned()));

        screen.hear(&undoable("Song", false));
        screen.wait(7900);
        assert_eq!((screen.key("z"), screen.click(UNDO.0, UNDO.1)), ("undo".to_owned(), "undo".to_owned()));
        screen.wait(200);
        assert_eq!((screen.key("z"), screen.click(UNDO.0, UNDO.1)), (String::new(), "play 4".to_owned()));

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
        assert_eq!((screen.key("z"), screen.click(UNDO.0, UNDO.1)), (String::new(), "play 4".to_owned()));
    }

    #[test]
    fn the_undo_bar_keeps_its_clicks_and_the_list_the_rest() {
        let screen = Screen::new();
        copy(&screen.window, &undoable("", false), true);
        assert_eq!(screen.click(CROSS, row(4)), "cross e");

        // It comes up under the mouse: the second press of a double click on the cross undoes nothing.
        screen.hear(&Snapshot {
            upcoming: songs("abcdfgh"),
            changed: changed::UNDO | changed::UPCOMING,
            ..undoable(&"A long title ".repeat(20), false)
        });
        assert_eq!(screen.click(CROSS, row(4)), "");
        screen.wait(301);
        assert_eq!(screen.click(CROSS, row(4)), "undo");
        assert_eq!(screen.click(100.0, row(4)), "");
        assert_eq!(screen.click(100.0, row(3)), "play 3");
        assert_eq!(screen.click(CROSS, row(3)), "cross d");

        // The panels lie over it.
        screen.window.set_appearance(true);
        assert_eq!(screen.click(UNDO.0, UNDO.1), "");
    }

    #[test]
    fn z_undoes_on_any_layout_but_not_while_typing() {
        let screen = Screen::new();
        screen.hear(&undoable("Song", true));
        assert_eq!((screen.key("Z"), screen.key("я")), ("undo".to_owned(), "undo".to_owned()));
        screen.window.window().dispatch_event(WindowEvent::KeyPressed { text: "z".into() });
        screen.window.window().dispatch_event(WindowEvent::KeyPressRepeated { text: "z".into() });
        screen.window.window().dispatch_event(WindowEvent::KeyReleased { text: "z".into() });
        assert_eq!(screen.heard.take(), ["undo"]);

        screen.click(100.0, 42.0);
        assert_eq!(screen.key("z"), "");
        assert_eq!(screen.window.get_field_text(), "z");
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
}
