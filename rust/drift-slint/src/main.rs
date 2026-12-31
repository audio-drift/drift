//! Drift in Rust: the radio of `drift-radio` behind a Slint window, drawn by
//! Slint's software renderer on winit, with what `main.cpp` sets up around
//! the C++ one: one instance at a time and `drift://` links, translations,
//! Omarchy's accent and rounding, Discord, the updater, and the system's
//! media controls (MPRIS on Linux; the tray, SMTC and global hotkeys on
//! Windows; Now Playing on macOS).
//!
//! `--demo [cover.jpg]` fills the window with made-up tracks and plays
//! nothing; `--hide-after <seconds>` closes the window; `--play <file or URL>`
//! plays one thing in mpv, outside the radio. A `drift://play/<id>` argument
//! plays that track.
// deny rather than forbid: the code Slint generates from `ui/main.slint` allows unsafe for its vtables.
#![deny(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod glass;
mod instance;
#[cfg(target_os = "macos")]
mod links;
#[cfg(target_os = "linux")]
mod mpris;
#[cfg(target_os = "macos")]
mod nowplaying;
mod palette;
#[cfg(windows)]
mod smtc;
mod terminal;
#[cfg(windows)]
mod tray;

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use drift_core::link_id;
use drift_radio::discord::Discord;
use drift_radio::engine::Options as EngineOptions;
use drift_radio::i18n::{self, I18n};
use drift_radio::settings::{Settings, Shared};
use drift_radio::updater::Updater;
use drift_radio::{Command, Cover, Handle, theme, themes, watch};

use app::{App, post};

slint::include_modules!();

/// Drift's version, which the updater compares releases with.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Startup choices from the command line.
#[derive(Default)]
struct Options {
    link: String,
    demo: Option<Option<Arc<Cover>>>,
    hide_after: Option<Duration>,
    play: Option<String>,
    from_setup: bool,
}

fn options() -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = std::env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => {
                let cover = args.next_if(|a| !a.starts_with("--"));
                let image = match cover {
                    Some(path) => {
                        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
                        Some(drift_radio::net::decode_cover(&bytes).ok_or_else(|| format!("{path}: not a JPEG"))?)
                    }
                    None => None,
                };
                options.demo = Some(image);
            }
            "--hide-after" => {
                let seconds = args.next().and_then(|s| s.parse::<f64>().ok()).ok_or("--hide-after <seconds>")?;
                options.hide_after = Some(Duration::from_secs_f64(seconds));
            }
            "--play" => options.play = Some(args.next().ok_or("--play <file or URL>")?),
            "--from-setup" => options.from_setup = true,
            link if !link.starts_with("--") => link.clone_into(&mut options.link),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(options)
}

fn main() {
    let options = options().unwrap_or_else(|e| {
        eprintln!("drift: {e}");
        std::process::exit(2);
    });
    // A panic leaves crash.txt for the next launch to offer as a report.
    drift_radio::log::catch_panics(VERSION);
    #[cfg(windows)]
    if !options.from_setup && smtc::setup_running() {
        // drift.iss's SetupMutex: the installer is replacing Drift's files right now.
        return;
    }
    let listener = match instance::claim(&options.link) {
        Ok(instance::Claim::First(listener)) => Some(listener),
        Ok(instance::Claim::Handed) => return,
        // Without the socket Drift still runs, only alone.
        Err(_) => None,
    };
    if let Err(e) = run(options, listener) {
        eprintln!("drift: {e}");
        drift_radio::log::note("drift", &e.to_string());
        std::process::exit(1);
    }
    instance::release();
}

fn run(options: Options, listener: Option<interprocess::local_socket::Listener>) -> Result<(), slint::PlatformError> {
    let demo = options.demo.is_some();
    if demo {
        // Made-up tracks mustn't push the real run before out of the log.
        drift_radio::log::off();
    } else {
        drift_radio::log::note("drift", &format!("Drift {VERSION} started"));
    }
    let settings = Shared::new(if demo { Settings::in_memory() } else { Settings::open() });
    #[cfg(windows)]
    smtc::register_scheme();

    // An update downloaded last time goes in now, while nothing is playing.
    let updater = Updater::new(VERSION, settings.clone(), |offer| {
        let offer = offer.clone();
        post(move |app| app.set_offer(offer));
    });
    if !demo && updater.install_pending() {
        return Ok(());
    }

    let backend = slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into());
    // Drift's icon in the title bar and the taskbar, from drift.exe. It goes in with the window's
    // attributes: at launch the winit window is only created once the event loop runs, after show().
    #[cfg(windows)]
    let backend = backend.with_winit_window_attributes_hook(|attributes| {
        use slint::winit_030::winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
        use slint::winit_030::winit::window::Icon;
        let icon = || Icon::from_resource(tray::ICON, None).ok();
        attributes.with_window_icon(icon()).with_taskbar_icon(icon())
    });
    backend.select()?;
    // Matches the window to drift.desktop, so the compositor and the launcher pick up the installed icon.
    #[cfg(target_os = "linux")]
    slint::set_xdg_app_id("drift")?;

    let i18n = I18n::new(&i18n::current_language());
    let discord = Discord::start(settings.clone());
    let others = app::Others::default();
    let engine = Handle::start(
        i18n.clone(),
        settings.clone(),
        app::observer(discord.clone(), Arc::clone(&others)),
        EngineOptions { demo: options.demo },
    );
    // Moods and genres are named in the window's language. Home asks for them as it shows, so the engine is told
    // before that, or they would be fetched twice.
    engine.send(Command::SetLanguage(i18n.language()));
    let app = Rc::new(App::new(engine, i18n, discord.clone(), updater.clone(), settings));
    app::install(Rc::clone(&app));
    if !demo {
        app.set_crash(drift_radio::log::take_crash());
    }

    if let Some(listener) = listener {
        instance::serve(listener, |line| post(move |app| app.launched(&line)));
    }
    watch::watch(
        || {
            let mut paths: Vec<_> = i18n::language_file()
                .map(|f| vec![f.parent().map(Path::to_path_buf).unwrap_or_default(), f])
                .unwrap_or_default();
            paths.extend(theme::current_dir().map(|dir| theme::watched_paths(&dir)).unwrap_or_default());
            paths
        },
        || {
            post(|app| {
                app.language_changed();
                app.accent_changed();
            });
        },
    );
    // The user's themes, followed live where files can be watched (Linux); elsewhere Appearance reads them when it opens.
    if !demo && let Some(dir) = themes::themes_dir() {
        let _ = std::fs::create_dir_all(&dir);
    }
    watch::watch(
        || themes::themes_dir().map(|dir| themes::watched_paths(&dir)).unwrap_or_default(),
        || post(|app| app.reload_themes()),
    );
    // Hyprland's rounding comes from hyprctl, which may take a moment; the window doesn't wait.
    let rounding = || {
        let look =
            theme::Look { accent: theme::accent(), radius: theme::rounding().unwrap_or_else(theme::default_radius) };
        post(move |app| app.set_look(look));
    };
    std::thread::spawn(rounding);
    theme::on_hyprland_reload(rounding);

    #[cfg(target_os = "linux")]
    mpris::start(app.sender(), &others, || post(|app| app.show()), || post(|_| drop(slint::quit_event_loop())));
    #[cfg(windows)]
    smtc::start(app.sender(), &others);
    #[cfg(windows)]
    tray::start(&app);
    #[cfg(target_os = "macos")]
    nowplaying::start(&app);
    #[cfg(target_os = "macos")]
    links::start();

    app.show();
    if app.window().is_none() {
        return Err(slint::PlatformError::Other("the window couldn't be created".into()));
    }
    let id = link_id(&options.link);
    if let Some(url) = options.play {
        app.engine.send(Command::PlayUrl(url));
    } else if !id.is_empty() {
        app.engine.send(Command::PlayId(id));
    } else if !demo {
        app.engine.send(Command::Resume);
    }
    if !demo {
        updater.start();
    }

    let close = slint::Timer::default();
    if let Some(after) = options.hide_after {
        close.start(slint::TimerMode::SingleShot, after, || {
            app::with_app(|app| app.close());
        });
    }

    slint::run_event_loop_until_quit()?;
    discord.stop();
    app.keep_place();
    // The window first, then the engine, which saves where the track is and ends mpv.
    drop(app);
    drop(app::uninstall());
    Ok(())
}
