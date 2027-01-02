//! Drift in the terminal it was started from (`--tui`): what `run` in `main.rs` sets up, with the terminal in the
//! window's place. The main thread waits for keys, snapshots and signals on one channel, `tui_state.rs` says what they
//! do and `tui_draw.rs` draws it. While the screen is up nothing else may write to it, to stdout or stderr.

use std::io::{self, IsTerminal, Write};
use std::mem::ManuallyDrop;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::clipboard::CopyToClipboard;
use crossterm::event::{self, Event as Input};
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use drift_radio::discord::Discord;
use drift_radio::engine::{CommandSender, Options as EngineOptions};
use drift_radio::i18n::{self, I18n};
use drift_radio::settings::Shared;
use drift_radio::{Command, Handle, Snapshot, watch};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::terminal::now;
use crate::tui_state::{Act, State};
use crate::{Options, Section, app, asked, first_command, instance, language_paths, open_settings, tui_draw};

/// The other screen, pastes told from keys, no cursor. The last two keep the mouse wheel from coming as arrow keys,
/// which are the volume here, and remember whether it did.
const ENTER: &str = "\x1b[?1049h\x1b[?2004h\x1b[?25l\x1b[?1007s\x1b[?1007l";
/// The same backwards. The wheel is put on first, for the terminals that can't remember: there it was on.
const LEAVE: &str = "\x1b[?1007h\x1b[?1007r\x1b[?25h\x1b[?2004l\x1b[?1049l";

/// How long the terminal may take to be given back. One whose output is stopped takes nothing at all.
const LEAVES: Duration = Duration::from_millis(500);
/// How long the main thread has to end Drift after a signal, and a panic to be told.
const ENDS: Duration = Duration::from_secs(3);

/// Drift has the screen. Locked until the terminal is given back, so that nobody ends Drift halfway.
static UP: Mutex<bool> = Mutex::new(false);
/// The engine, once it runs, for the thread that ends Drift without the main one.
static ENGINE: OnceLock<CommandSender> = OnceLock::new();

/// What the main thread waits for.
enum Event {
    /// A key or another size, and when it came.
    Input(Input, Instant),
    Snapshot(Arc<Snapshot>),
    /// Another launch's line.
    Launched(String),
    /// Omarchy's language changed, or may have.
    Language,
    Quit,
}

/// Whether there is a terminal to draw in and to take keys from.
pub fn in_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// Says that the Drift that runs was asked instead.
pub fn say_handed(link: bool) {
    let i18n = I18n::new(&i18n::current_language());
    let text = if link {
        i18n.tr("Drift is already running and has the link now.")
    } else {
        i18n.tr("Drift is already running.")
    };
    let _ = writeln!(io::stdout(), "{text}");
}

/// Why `--tui` can't start without one.
pub fn no_terminal() -> String {
    let i18n = I18n::new(&i18n::current_language());
    i18n.tr("--tui draws in a terminal, so its input and output can't be a file or a pipe")
}

/// Why `--tui` doesn't start with what it was given.
pub fn no_such_link() -> String {
    let i18n = I18n::new(&i18n::current_language());
    i18n.tr("--tui takes only a link to a song or a playlist on YouTube or YouTube Music")
}

fn write(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

fn up() -> MutexGuard<'static, bool> {
    UP.lock().unwrap_or_else(PoisonError::into_inner)
}

fn enter() -> io::Result<()> {
    let mut up = up();
    enable_raw_mode()?;
    *up = true;
    drop(up);
    write(ENTER).inspect_err(|_| drop(leave()))
}

/// Gives the terminal back as it was, once, from whichever thread is first; another one waits until it is. The terminal
/// may be gone, and then nothing is left to put back. Or it takes no output, which blocks the writer and, by stdout's
/// lock, everyone after it: so the writing has a thread of its own, which is waited for only so long. If that was too
/// short, what comes back says when it is done.
fn leave() -> Option<Receiver<()>> {
    let mut up = up();
    let mut late = None;
    if std::mem::replace(&mut *up, false) {
        let (done, written) = mpsc::channel();
        let _ = thread::Builder::new().name("leave".into()).spawn(move || {
            let _ = write(LEAVE);
            let _ = done.send(());
        });
        if written.recv_timeout(LEAVES) == Err(RecvTimeoutError::Timeout) {
            late = Some(written);
        }
        let _ = disable_raw_mode();
    }
    late
}

/// What is drawn, kept until it is flushed. Written bit by bit, it would let `leave` in between, and what is left of it
/// would land on the screen given back.
struct Whole(Vec<u8>);

impl Write for Whole {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        pass(&mut self.0, &mut io::stdout().lock(), &UP)
    }
}

/// Writes what was drawn in one piece, or drops it if the terminal is being given back or has been. `out` is locked
/// before `up` is asked, so `leave` writes before it asks or after it has written. It only tries `up`: `leave` holds
/// that while it waits for `out`.
fn pass(drawn: &mut Vec<u8>, out: &mut impl Write, up: &Mutex<bool>) -> io::Result<()> {
    let up = up.try_lock().is_ok_and(|up| *up);
    let written = if up { out.write_all(drawn).and_then(|()| out.flush()) } else { Ok(()) };
    drawn.clear();
    written
}

/// Ends Drift without the main thread, which may be stuck writing to the terminal.
fn end(code: i32) -> ! {
    leave();
    // Saves where the track is and ends mpv.
    if let Some(engine) = ENGINE.get() {
        engine.stop();
    }
    instance::release();
    std::process::exit(code)
}

/// Gives the terminal back before a panic is told in it: nothing is dropped after one in a release build. If its output
/// is stopped, the writer of `leave` has to be through before Rust aborts, wherever the panic is told: on the terminal
/// that waits too, in a file it doesn't. If the output never goes on, Drift ends all the same.
fn leave_on_panic() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let late = leave();
        // Where a panic ends only its thread, Drift lives on.
        if cfg!(panic = "abort") {
            let _ = thread::Builder::new().name("abort".into()).spawn(|| {
                thread::sleep(ENDS);
                std::process::abort();
            });
        }
        before(info);
        if let Some(written) = late {
            let _ = written.recv_timeout(ENDS);
        }
    }));
}

/// The first signal ends Drift as Q does, or without the main thread if that doesn't get to it; one after it at once.
fn follow_signals(send: Sender<Event>) -> io::Result<()> {
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    thread::Builder::new().name("signals".into()).spawn(move || {
        let mut asked = false;
        for signal in signals.forever() {
            if !std::mem::replace(&mut asked, true) {
                let _ = send.send(Event::Quit);
                let _ = thread::Builder::new().name("end".into()).spawn(|| {
                    thread::sleep(ENDS);
                    end(0);
                });
            } else if signal != SIGHUP {
                // A window that closes sends SIGHUP more than once, from the system and the shell, and nobody is in a
                // hurry there.
                end(1);
            }
        }
    })?;
    Ok(())
}

fn read_keys(send: Sender<Event>) -> io::Result<()> {
    thread::Builder::new().name("keys".into()).spawn(move || {
        while let Ok(input) = event::read() {
            if send.send(Event::Input(input, Instant::now())).is_err() {
                return;
            }
        }
        let _ = send.send(Event::Quit);
    })?;
    Ok(())
}

/// The page Drift opens on: Up next if something plays at once, with `first` or in the demo, which has none, and else
/// Home, which says what to do.
fn opens_on(first: Option<&Command>, settings: &Shared) -> Section {
    let resumes = matches!(first, Some(Command::Resume));
    // As the engine reads it.
    let saved = settings.lock().strings("last/track");
    let plays = !resumes || (saved.len() == 3 && !saved[0].is_empty());
    if plays { Section::UpNext } else { Section::Home }
}

type Screen = Terminal<CrosstermBackend<Whole>>;

pub fn run(options: Options, listener: Option<interprocess::local_socket::Listener>) -> io::Result<()> {
    let demo = options.demo.is_some();
    let settings = open_settings(demo);
    let i18n = I18n::new(&i18n::current_language());
    let (send, events) = mpsc::channel();

    leave_on_panic();
    follow_signals(send.clone())?;
    // Dropped, it would show the cursor again and panic if the terminal is gone by then; `leave` does it instead.
    let mut screen = ManuallyDrop::new(Terminal::new(CrosstermBackend::new(Whole(Vec::new())))?);
    enter()?;
    read_keys(send.clone()).inspect_err(|_| drop(leave()))?;

    let discord = Discord::start(settings.clone());
    let first = first_command(options.link.as_deref().and_then(asked), options.play, demo);
    let page = opens_on(first.as_ref(), &settings);
    let others = app::Others::default();
    let shows = send.clone();
    let engine = Handle::start(
        i18n.clone(),
        settings,
        app::observer(discord.clone(), Arc::clone(&others), move |view| drop(shows.send(Event::Snapshot(view)))),
        EngineOptions { demo: options.demo },
    );
    let _ = ENGINE.set(engine.sender());
    engine.send(Command::SetLanguage(i18n.language()));
    if let Some(listener) = listener {
        let send = send.clone();
        instance::serve(listener, move |line| drop(send.send(Event::Launched(line))));
    }
    let changed = send.clone();
    watch::watch(language_paths, move || drop(changed.send(Event::Language)));
    #[cfg(target_os = "linux")]
    crate::mpris::start(engine.sender(), &others, None, move || drop(send.send(Event::Quit)));
    if let Some(command) = first {
        engine.send(command);
    }
    if page == Section::Home {
        engine.send(Command::OpenHome);
    }

    let mut state = State::new(i18n.clone(), discord.enabled(), page);
    follow(&events, &mut state, &mut screen, &engine, &i18n, &discord);
    leave();
    discord.stop();
    // Saves where the track is and ends mpv.
    drop(engine);
    Ok(())
}

/// What there is to do after `event`, once `state` has it.
fn acts(event: Event, state: &mut State, i18n: &I18n) -> Vec<Act> {
    match event {
        Event::Input(Input::Key(key), at) => return state.key(key, at),
        Event::Input(Input::Resize(..), _) => state.resized(),
        Event::Input(Input::Paste(text), _) => state.paste(&text),
        Event::Input(..) => {}
        Event::Snapshot(view) => return state.hear(view, Instant::now(), now()),
        Event::Launched(line) => return asked(&line).map(Act::Send).into_iter().collect(),
        Event::Language => {
            if i18n.set_language(&i18n::current_language()) {
                state.translated(Instant::now(), now());
                return vec![Act::Send(Command::SetLanguage(i18n.language()))];
            }
        }
        Event::Quit => return vec![Act::Quit],
    }
    Vec::new()
}

/// Takes what comes and draws, until Drift is to end or there is no terminal to draw in.
fn follow(
    events: &Receiver<Event>,
    state: &mut State,
    screen: &mut Screen,
    engine: &Handle,
    i18n: &I18n,
    discord: &Discord,
) {
    loop {
        if state.take_stale()
            && let Err(e) = screen.draw(|frame| tui_draw::draw(frame, state))
        {
            drift_radio::log::note("drift", &format!("couldn't draw in the terminal: {e}"));
            return;
        }
        let first = match state.next() {
            Some(at) => events.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => events.recv().map_err(RecvTimeoutError::from),
        };
        if matches!(first, Err(RecvTimeoutError::Disconnected)) {
            return;
        }
        // All that waits is taken before one drawing of it.
        for event in first.into_iter().chain(events.try_iter()) {
            for act in acts(event, state, i18n) {
                match act {
                    Act::Send(command) => engine.send(command),
                    Act::Discord(on) => discord.set_enabled(on),
                    // Whether it was taken nobody says, and a terminal that is gone the next drawing finds out.
                    Act::Copy(text) => {
                        let _ = execute!(screen.backend_mut(), CopyToClipboard::to_clipboard_from(text));
                    }
                    Act::Quit => return,
                }
            }
        }
        state.pass(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use drift_radio::settings::Settings;

    use super::*;

    #[test]
    fn it_opens_on_home_only_with_nothing_to_play() {
        let settings = Shared::new(Settings::in_memory());
        let first = |link: &str, demo| first_command(asked(link), None, demo);
        assert_eq!(opens_on(first("", false).as_ref(), &settings), Section::Home);
        assert_eq!(opens_on(first("", true).as_ref(), &settings), Section::UpNext);
        assert_eq!(opens_on(first("drift://play/dQw4w9WgXcQ", false).as_ref(), &settings), Section::UpNext);
        let playlist = "https://youtube.com/playlist?list=PL1";
        assert_eq!(opens_on(first(playlist, false).as_ref(), &settings), Section::UpNext);
        assert_eq!(opens_on(Some(&Command::PlayUrl("song.opus".into())), &settings), Section::UpNext);
        settings.lock().set("last/track", vec!["", "", ""]);
        assert_eq!(opens_on(first("", false).as_ref(), &settings), Section::Home);
        settings.lock().set("last/track", vec!["a", "Song", "Artist"]);
        assert_eq!(opens_on(first("", false).as_ref(), &settings), Section::UpNext);
    }

    #[test]
    fn another_launch_asks_for_a_link_and_for_nothing_else() {
        let i18n = I18n::new("en");
        let mut state = State::new(i18n.clone(), false, Section::Home);
        let mut asks = |line: &str| format!("{:?}", acts(Event::Launched(line.to_owned()), &mut state, &i18n));
        for line in ["abba\n", "\n", "", "drift://play/?list=PL1\n"] {
            assert_eq!(asks(line), "[]", "{line:?}");
        }
        assert_eq!(asks("drift://play/dQw4w9WgXcQ\n"), r#"[Send(PlayId("dQw4w9WgXcQ"))]"#);
        let playlist = "https://youtube.com/playlist?list=PL1";
        assert_eq!(asks(&format!("{playlist}\n")), format!("[Send(Submit({playlist:?}))]"));
    }

    #[test]
    fn what_is_drawn_comes_whole_and_not_once_the_terminal_is_given_back() {
        /// Notes each write.
        #[derive(Default)]
        struct Out(Vec<String>);
        impl Write for Out {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.push(String::from_utf8_lossy(bytes).into_owned());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (up, mut out) = (Mutex::new(true), Out::default());
        let mut draw = |up: &Mutex<bool>| {
            let mut whole = Whole(Vec::new());
            for bit in ["a", "page", "\x1b[?25l"] {
                write!(whole, "{bit}").unwrap();
            }
            pass(&mut whole.0, &mut out, up).unwrap();
            // Neither comes again with the next one.
            assert!(whole.0.is_empty());
            std::mem::take(&mut out.0)
        };
        assert_eq!(draw(&up), ["apage\x1b[?25l"]);
        // `leave` is waiting for the output.
        let mut leaving = up.lock().unwrap();
        assert!(draw(&up).is_empty());
        *leaving = false;
        drop(leaving);
        assert!(draw(&up).is_empty());
    }

    #[test]
    fn leaving_undoes_what_entering_did() {
        let modes = |text: &str| -> Vec<(String, char)> {
            let modes = text.split("\x1b[?").skip(1);
            modes.map(|mode| (mode[..mode.len() - 1].to_owned(), mode.chars().last().unwrap_or(' '))).collect()
        };
        let back: Vec<_> = modes(ENTER)
            .into_iter()
            .rev()
            .map(|(mode, set)| {
                let back = match set {
                    'h' => 'l',
                    'l' => 'h',
                    's' => 'r',
                    other => panic!("{mode}{other} isn't undone"),
                };
                (mode, back)
            })
            .collect();
        assert_eq!(modes(LEAVE), back);
    }
}
