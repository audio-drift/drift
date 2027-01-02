//! Drift in Rust: the radio of `drift-radio` behind a Slint window, or in the
//! terminal it is started from with `--tui`. The window is drawn by Slint's
//! software renderer on winit, with what `main.cpp` sets up around
//! the C++ one: one instance at a time and `drift://` links, translations,
//! Omarchy's accent and rounding, Discord, the updater, and the system's
//! media controls (MPRIS on Linux; the tray, SMTC and global hotkeys on
//! Windows; Now Playing on macOS).
//!
//! `--tui` opens no window and needs no display (`tui.rs`; Linux and macOS);
//! `--demo [cover.jpg]` fills Drift with made-up tracks and plays
//! nothing; `--hide-after <seconds>` closes the window; `--play <file or URL>`
//! plays one thing in mpv, outside the radio. A `drift://play/<id>` argument
//! plays that track; `--tui`, or a Drift that runs already, also takes a link
//! to a song or a playlist on YouTube or YouTube Music.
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
#[cfg(unix)]
mod tui;
#[cfg(unix)]
mod tui_draw;
#[cfg(unix)]
mod tui_field;
#[cfg(unix)]
mod tui_state;

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use drift_core::{link_id, video_link_id};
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
    /// The last one given.
    link: Option<String>,
    /// There was one before it.
    #[cfg(unix)]
    several: bool,
    demo: Option<Option<Arc<Cover>>>,
    hide_after: Option<Duration>,
    play: Option<String>,
    from_setup: bool,
    #[cfg(unix)]
    tui: bool,
}

/// Reads the arguments after the program's name.
fn options(args: impl Iterator<Item = OsString>) -> Result<Options, String> {
    let mut options = Options::default();
    // Lossy: a file's name may be no UTF-8, which `std::env::args` would panic about.
    let mut args = args.map(|arg| arg.to_string_lossy().into_owned()).peekable();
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
                let seconds = args.next().and_then(|s| s.parse().ok());
                let after = seconds.and_then(|s| Duration::try_from_secs_f64(s).ok());
                options.hide_after = Some(after.ok_or("--hide-after <seconds>")?);
            }
            "--play" => options.play = Some(args.next().ok_or("--play <file or URL>")?),
            "--from-setup" => options.from_setup = true,
            #[cfg(unix)]
            "--tui" => options.tui = true,
            #[cfg(not(unix))]
            "--tui" => return Err("--tui works on Linux and macOS only".into()),
            link if !link.starts_with("--") => {
                #[cfg(unix)]
                {
                    options.several |= options.link.is_some();
                }
                options.link = Some(link.to_owned());
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    #[cfg(unix)]
    if options.tui && options.hide_after.is_some() {
        return Err("--hide-after is the window's".into());
    }
    Ok(options)
}

/// Says what went wrong. The terminal may be gone by then, which `eprintln!` would panic about.
fn complain(why: &str) {
    let _ = writeln!(std::io::stderr(), "drift: {why}");
}

fn main() {
    let options = options(std::env::args_os().skip(1)).unwrap_or_else(|e| {
        complain(&e);
        std::process::exit(2);
    });
    // Before another Drift is given the link.
    #[cfg(unix)]
    if refused(&options) {
        complain(&tui::no_such_link());
        std::process::exit(2);
    }
    #[cfg(unix)]
    if options.tui && !tui::in_terminal() {
        complain(&tui::no_terminal());
        std::process::exit(1);
    }
    // A panic leaves crash.txt for the next launch to offer as a report.
    drift_radio::log::catch_panics(VERSION);
    #[cfg(windows)]
    if !options.from_setup && smtc::setup_running() {
        // drift.iss's SetupMutex: the installer is replacing Drift's files right now.
        return;
    }
    let link = options.link.clone().unwrap_or_default();
    #[cfg(unix)]
    let link = if options.tui { handed(&link) } else { link };
    let listener = match instance::claim(&link) {
        Ok(instance::Claim::First(listener)) => Some(listener),
        Ok(instance::Claim::Handed) => {
            #[cfg(unix)]
            if options.tui {
                tui::say_handed(options.link.is_some());
            }
            return;
        }
        // Without the socket Drift still runs, only alone.
        Err(_) => None,
    };
    #[cfg(unix)]
    let ended = if options.tui {
        tui::run(options, listener).map_err(|e| e.to_string())
    } else {
        run(options, listener).map_err(|e| e.to_string())
    };
    #[cfg(not(unix))]
    let ended = run(options, listener).map_err(|e| e.to_string());
    if let Err(e) = ended {
        complain(&e);
        drift_radio::log::note("drift", &e);
        std::process::exit(1);
    }
    instance::release();
}

/// Starts the log and opens the settings, neither of them the user's in the demo.
fn open_settings(demo: bool) -> Shared {
    if demo {
        // Made-up tracks mustn't push the real run before out of the log.
        drift_radio::log::off();
        return Shared::new(Settings::in_memory());
    }
    drift_radio::log::note("drift", &format!("Drift {VERSION} started"));
    Shared::new(Settings::open())
}

/// What a link asks for, from the command line or another launch: a song or a playlist, and nothing else. Any web page
/// can open a `drift://` address, so what goes on to yt-dlp is only what `is_playlist` knows, not all `is_link` takes.
fn asked(link: &str) -> Option<Command> {
    let (id, link) = (video_link_id(link), link.trim());
    if id.is_empty() { is_playlist(link).then(|| Command::Submit(link.to_owned())) } else { Some(Command::PlayId(id)) }
}

/// Whether this is the address of a playlist or an album on YouTube or YouTube Music.
fn is_playlist(link: &str) -> bool {
    let Some(rest) = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://")) else { return false };
    if rest.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let rest = rest.split('#').next().unwrap_or(rest);
    let (address, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = address.split_once('/').unwrap_or((address, ""));
    let hosts = ["youtu.be", "youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com"];
    // As YouTube Music's address bar shows them.
    let page = path.strip_prefix("browse/VL").or_else(|| path.strip_prefix("browse/MPRE"));
    hosts.iter().any(|known| host.eq_ignore_ascii_case(known))
        && (query.split('&').any(|pair| pair.strip_prefix("list=").is_some_and(|list| !list.is_empty()))
            || page.is_some_and(|id| !id.trim_end_matches('/').is_empty()))
}

/// What the engine is to play first.
fn first_command(link: Option<Command>, play: Option<String>, demo: bool) -> Option<Command> {
    play.map(Command::PlayUrl).or(link).or_else(|| (!demo).then_some(Command::Resume))
}

/// What a `drift://play/<id>` link asks for, the only kind the window takes as it starts.
fn drift_link(link: &str) -> Option<Command> {
    asked(link).filter(|_| !link_id(link).is_empty())
}

/// Whether `--tui` was given something it can't play, or more than one thing.
#[cfg(unix)]
fn refused(options: &Options) -> bool {
    options.tui && (options.several || options.link.as_deref().is_some_and(|link| asked(link).is_none()))
}

/// What `--tui` hands the Drift that runs: a song as a link that an older one takes too.
#[cfg(unix)]
fn handed(link: &str) -> String {
    match asked(link) {
        Some(Command::PlayId(id)) => format!("drift://play/{id}"),
        _ => link.trim().to_owned(),
    }
}

/// Where Omarchy's language is, for `watch`.
fn language_paths() -> Vec<PathBuf> {
    i18n::language_file().map(|f| vec![f.parent().map(Path::to_path_buf).unwrap_or_default(), f]).unwrap_or_default()
}

fn run(options: Options, listener: Option<interprocess::local_socket::Listener>) -> Result<(), slint::PlatformError> {
    let demo = options.demo.is_some();
    let settings = open_settings(demo);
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
        app::observer(discord.clone(), Arc::clone(&others), |view| post(move |app| app.apply(&view))),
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
            let mut paths = language_paths();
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
    mpris::start(app.sender(), &others, Some(Box::new(|| post(|app| app.show()))), || {
        post(|_| drop(slint::quit_event_loop()))
    });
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
    if let Some(command) = first_command(options.link.as_deref().and_then(drift_link), options.play, demo) {
        app.engine.send(command);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &str) -> Result<Options, String> {
        options(args.split_whitespace().map(OsString::from))
    }

    #[cfg(unix)]
    #[test]
    fn the_terminal_goes_with_the_other_options_but_the_window_s() {
        let options = read("--tui --demo").expect("options");
        assert!(options.tui && options.demo.is_some());
        let options = read("drift://play/dQw4w9WgXcQ --tui").expect("options");
        assert!(options.tui && options.link.as_deref() == Some("drift://play/dQw4w9WgXcQ"));
        let options = read("--play song.opus --tui").expect("options");
        assert!(options.tui && options.play.as_deref() == Some("song.opus"));
        assert!(!read("--demo").expect("options").tui);
        for args in ["--tui --hide-after 5", "--hide-after 5 --tui"] {
            assert_eq!(read(args).err().as_deref(), Some("--hide-after is the window's"));
        }
    }

    #[test]
    fn only_a_time_that_can_be_waited_hides_the_window() {
        assert_eq!(read("--hide-after 1.5").expect("options").hide_after, Some(Duration::from_millis(1500)));
        for seconds in ["", "soon", "-1", "nan", "1e30"] {
            let said = read(&format!("--hide-after {seconds}")).err();
            assert_eq!(said.as_deref(), Some("--hide-after <seconds>"), "{seconds:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_no_utf_8_is_complained_about() {
        use std::os::unix::ffi::OsStringExt;
        let name = OsString::from_vec(b"/nowhere/\xff.jpg".to_vec());
        let said = options(["--demo".into(), name].into_iter()).err().expect("an error");
        assert!(said.starts_with("/nowhere/\u{fffd}.jpg: "), "{said}");
    }

    #[cfg(not(unix))]
    #[test]
    fn there_is_no_terminal_on_windows() {
        assert_eq!(read("--tui").err().as_deref(), Some("--tui works on Linux and macOS only"));
    }

    #[test]
    fn a_link_asks_for_a_song_or_a_playlist_and_nothing_else_does() {
        const ID: &str = "dQw4w9WgXcQ";
        for song in [
            "drift://play/dQw4w9WgXcQ",
            // As it comes through the socket.
            "drift://play/dQw4w9WgXcQ\n",
            "DRIFT://play/dQw4w9WgXcQ/",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=AbC-_1",
            "http://m.youtube.com/watch?v=dQw4w9WgXcQ&list=",
            "https://youtu.be/dQw4w9WgXcQ?si=AbC",
            "  https://youtube.com/shorts/dQw4w9WgXcQ \n",
            "https://audio-drift.github.io/drift/?v=dQw4w9WgXcQ",
        ] {
            assert!(matches!(asked(song), Some(Command::PlayId(id)) if id == ID), "{song:?}");
        }
        for playlist in [
            "https://www.youtube.com/playlist?list=PL1",
            "https://music.youtube.com/playlist?list=LM",
            "http://music.youtube.com/playlist?si=x&list=PL1#top",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PL1",
            "https://youtu.be/dQw4w9WgXcQ?list=PL1",
            "https://music.youtube.com/browse/VLPL1",
            "https://music.youtube.com/browse/MPREb_1-a",
            "https://music.youtube.com/browse/MPREb_1/?si=x",
            " \thttps://m.youtube.com/playlist?list=PL1\r\n",
            "https://Music.YouTube.COM/playlist?list=PL1",
        ] {
            assert!(matches!(asked(playlist), Some(Command::Submit(link)) if link == playlist.trim()), "{playlist:?}");
        }
        for other in [
            "",
            "\n",
            "q",
            "abba",
            "city pop list=1",
            "list=PL1",
            "\u{fffd}\u{1b}[2J",
            "dQw4w9WgXcQ",
            "drift://play/short",
            "drift://quit/dQw4w9WgXcQ",
            // Any web page can open these, and none may reach yt-dlp.
            "drift://play/?list=PL1",
            "drift://https://youtube.com/playlist?list=PL1",
            "https://example.com/",
            "https://example.com/?list=PL1",
            "https://youtube.com.example.com/playlist?list=PL1",
            "https://youtube.com@example.com/?list=PL1",
            "https://example.com/youtube.com/playlist?list=PL1",
            "https://example.com?https://youtube.com/playlist?list=PL1",
            "https://audio-drift.github.io/drift/?list=PL1",
            "ftp://youtube.com/playlist?list=PL1",
            "--config https://youtube.com/playlist?list=PL1",
            "youtube.com/playlist?list=PL1",
            "https://youtube.com/",
            "https://youtube.com/playlist?list=",
            "https://youtube.com/playlist?blacklist=PL1",
            "https://youtube.com/playlist#?list=PL1",
            "https://music.youtube.com/browse/VL",
            "https://music.youtube.com/browse/UC1",
            "https://music.youtube.com/watch?v=short",
            "https://youtube.com/playlist?list=PL1 --exec",
            "https://youtube.com/playlist?list=PL1\nhttps://youtube.com/",
            "https://youtube.com/playlist?list=PL1\u{1b}[2J",
            "https://youtube.com/watch?v=dQw4w9WgXcQ abba",
        ] {
            assert!(asked(other).is_none(), "{other:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_terminal_refuses_what_it_can_t_play() {
        let refused = |args: &[&str]| refused(&options(args.iter().map(OsString::from)).expect("options"));
        for args in [&["--tui", "abba"][..], &["--tui", ""], &["https://example.com/?list=PL1", "--tui", "--demo"]] {
            assert!(refused(args), "{args:?}");
        }
        assert!(refused(&["--tui", "--play", "a.opus", "drift://play/short"]));
        // Only one can play, and none is dropped without a word.
        let (song, playlist) = ("https://youtu.be/dQw4w9WgXcQ", "https://youtube.com/playlist?list=PL1");
        for args in [&["--tui", "abba", song][..], &[song, "--tui", "abba"], &[song, playlist, "--tui", "--demo"]] {
            assert!(refused(args), "{args:?}");
        }
        assert!(!refused(&["abba", song]));
        for args in [&["--tui"][..], &["--tui", "--demo"], &["--tui", "--play", "abba"], &["abba"], &[]] {
            assert!(!refused(args), "{args:?}");
        }
        assert!(!refused(&["--tui", song]));
        assert!(!refused(&["--tui", playlist]));
    }

    #[cfg(unix)]
    #[test]
    fn a_song_is_handed_over_as_every_drift_takes_it() {
        assert_eq!(handed("https://youtu.be/dQw4w9WgXcQ?si=x"), "drift://play/dQw4w9WgXcQ");
        assert_eq!(handed(" https://youtube.com/playlist?list=PL1\n"), "https://youtube.com/playlist?list=PL1");
        assert_eq!(handed(""), "");
    }

    #[test]
    fn what_plays_first_is_what_was_asked_for() {
        let first = |link: Option<Command>, play: Option<&str>, demo| {
            format!("{:?}", first_command(link, play.map(str::to_owned), demo))
        };
        assert_eq!(first(None, None, false), "Some(Resume)");
        assert_eq!(first(None, None, true), "None");
        let (song, web) = ("drift://play/dQw4w9WgXcQ", "https://youtu.be/dQw4w9WgXcQ");
        let playlist = "https://youtube.com/playlist?list=PL1";
        // The terminal plays any link it takes, the window only Drift's own.
        for link in [song, web] {
            assert_eq!(first(asked(link), None, false), "Some(PlayId(\"dQw4w9WgXcQ\"))");
        }
        assert_eq!(first(asked(playlist), None, false), format!("Some(Submit({playlist:?}))"));
        assert_eq!(first(drift_link(song), None, false), "Some(PlayId(\"dQw4w9WgXcQ\"))");
        for link in [web, playlist, "abba", ""] {
            assert_eq!(first(drift_link(link), None, false), "Some(Resume)");
        }
        assert_eq!(first(asked(playlist), Some("a.opus"), true), "Some(PlayUrl(\"a.opus\"))");
    }
}
