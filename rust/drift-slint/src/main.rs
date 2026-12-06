//! A prototype of Drift's window in Slint, on drift-core and drift-radio,
//! drawn by Slint's software renderer on winit: to see what it costs in
//! memory against the Qt one and drift-egui. `--demo [cover.jpg]` fills it
//! with made-up tracks and plays nothing; `--hide-after <seconds>` hides it;
//! `--play <file or URL>` plays one thing in mpv, outside the radio.
//!
//! The window is `ui/main.slint`. This side only copies the engine's
//! snapshots into its properties, on Slint's thread, and turns its callbacks
//! into commands.
// deny rather than forbid: the code Slint generates from `ui/main.slint` allows unsafe for its vtables.
#![deny(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod tray;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use drift_core::{Track, is_link};
use drift_radio::{Command, Cover, Handle, Snapshot};
use slint::{ComponentHandle, Model, SharedString, VecModel};

slint::include_modules!();

/// Startup choices from the command line.
#[derive(Default)]
struct Options {
    demo: Option<Option<Arc<Cover>>>,
    hide_after: Option<Duration>,
    play: Option<String>,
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
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(options)
}

/// What was last copied into the window, so a snapshot that only moves the
/// clock leaves the cover and the list alone.
#[derive(Default)]
struct Shown {
    cover: String,
    rows: Vec<String>,
    picking: bool,
}

thread_local! {
    static SHOWN: RefCell<Shown> = RefCell::default();
}

fn clock(seconds: f64) -> SharedString {
    let s = seconds.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60).into()
}

fn row(track: &Track) -> Row {
    Row {
        title: track.title.as_str().into(),
        artist: track.artist.as_str().into(),
        length: if track.duration > 0.0 { clock(track.duration) } else { SharedString::new() },
    }
}

/// Copies a snapshot into the window. Slint redraws only what changed.
fn show(window: &MainWindow, view: &Snapshot) {
    let has_track = !view.current.id.is_empty();
    window.set_track_title(view.current.title.as_str().into());
    window.set_artist(view.current.artist.as_str().into());
    window.set_origin(if view.from_playlist { "From your playlist" } else { "Radio" }.into());
    window.set_status(view.status.as_str().into());
    window.set_error(view.error.as_str().into());
    window.set_has_track(has_track);
    window.set_playing(has_track && !view.paused);
    window.set_position(view.position as f32);
    window.set_duration(view.duration as f32);
    window.set_volume(view.volume as f32);

    SHOWN.with_borrow_mut(|shown| {
        let cover_id = view.cover.as_ref().map(|(id, _)| id.as_str()).unwrap_or_default();
        if shown.cover != cover_id {
            shown.cover = cover_id.to_owned();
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

        let picking = !view.results.is_empty();
        let tracks = if picking { &view.results } else { &view.upcoming };
        let ids = tracks.iter().map(|t| t.id.as_str());
        if shown.picking != picking || !shown.rows.iter().map(String::as_str).eq(ids) {
            shown.picking = picking;
            shown.rows = tracks.iter().map(|t| t.id.clone()).collect();
            let rows = window.get_rows();
            match rows.as_any().downcast_ref::<VecModel<Row>>() {
                Some(model) => model.set_vec(tracks.iter().map(row).collect::<Vec<_>>()),
                None => window.set_rows(Rc::new(VecModel::from(tracks.iter().map(row).collect::<Vec<_>>())).into()),
            }
            window.set_picking(picking);
        }
    });
}

fn main() {
    let options = options().unwrap_or_else(|e| {
        eprintln!("drift-slint: {e}");
        std::process::exit(2);
    });
    if let Err(e) = run(options) {
        eprintln!("drift-slint: {e}");
        std::process::exit(1);
    }
}

fn run(options: Options) -> Result<(), slint::PlatformError> {
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select()?;
    let window = MainWindow::new()?;
    window.set_rows(Rc::new(VecModel::<Row>::default()).into());

    // Each change reaches the window through Slint's event loop, never while hidden.
    let weak = window.as_weak();
    let engine = Rc::new(Handle::start(
        Arc::new(move |view: &Arc<Snapshot>| {
            let view = Arc::clone(view);
            let _ = weak.upgrade_in_event_loop(move |window| show(&window, &view));
        }),
        options.demo,
    ));
    if let Some(url) = options.play {
        engine.send(Command::PlayUrl(url));
    }
    show(&window, &engine.snapshot());

    let send = |make: fn() -> Command| {
        let engine = Rc::clone(&engine);
        move || engine.send(make())
    };
    window.on_toggle_pause(send(|| Command::TogglePause));
    window.on_next(send(|| Command::Next));
    window.on_previous(send(|| Command::Previous));
    window.on_dislike(send(|| Command::Dislike));
    window.on_clear_results(send(|| Command::ClearResults));
    window.on_is_link(|text| is_link(&text));
    {
        let engine = Rc::clone(&engine);
        window.on_submit(move |text| {
            if !text.trim().is_empty() {
                engine.send(Command::Submit(text.into()));
            }
        });
    }
    {
        let engine = Rc::clone(&engine);
        window.on_play_result(move |index| engine.send(Command::PlayResult(index.max(0) as usize)));
    }
    {
        let engine = Rc::clone(&engine);
        window.on_seek(move |by| engine.send(Command::Seek(f64::from(by))));
    }
    {
        let engine = Rc::clone(&engine);
        window.on_seek_to(move |at| engine.send(Command::SeekTo(f64::from(at))));
    }
    {
        let engine = Rc::clone(&engine);
        window.on_change_volume(move |by| engine.send(Command::Volume(f64::from(by))));
    }
    window.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    #[cfg(windows)]
    let _tray = tray::Tray::new(window.as_weak(), engine.sender());
    {
        let engine = Rc::clone(&engine);
        window.window().on_close_requested(move || {
            // On Windows the radio keeps playing from the tray, as the C++ app does.
            if cfg!(windows) && !engine.snapshot().current.id.is_empty() {
                engine.set_hidden(true);
            } else {
                let _ = slint::quit_event_loop();
            }
            slint::CloseRequestResponse::HideWindow
        });
    }

    let hide = slint::Timer::default();
    if let Some(after) = options.hide_after {
        let engine = Rc::clone(&engine);
        let weak = window.as_weak();
        hide.start(slint::TimerMode::SingleShot, after, move || {
            engine.set_hidden(true);
            if let Some(window) = weak.upgrade() {
                let _ = window.hide();
            }
        });
    }

    window.show()?;
    slint::run_event_loop_until_quit()?;
    // Dropping the last handle stops the engine and mpv.
    drop(window);
    Ok(())
}
