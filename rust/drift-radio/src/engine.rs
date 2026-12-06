//! The radio, on a thread of its own so it keeps going while the window is
//! hidden: what `Backend` does in the C++ app, on drift-core's queue.
//!
//! The window sends [`Command`]s and reads the latest [`Snapshot`]; network
//! requests, yt-dlp and mpv run on worker threads that post their results
//! back here as messages, so nothing on this thread ever waits on I/O.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use drift_core::{Mode, RadioQueue, SplitMix64, Track, is_link};

use crate::mpv::{self, Mpv};
use crate::{net, tools};

/// Asks the window to redraw with this new state; called from the engine's thread.
pub type Repaint = Arc<dyn Fn(&Arc<Snapshot>) + Send + Sync>;

/// A cover, square, as RGBA bytes (not premultiplied), row by row.
#[derive(Debug)]
pub struct Cover {
    /// Its width and height in pixels.
    pub side: u32,
    /// `side * side * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Refill the queue below this many tracks (`kLowWater`).
const LOW_WATER: usize = 5;
/// Streams resolved ahead of play (`kPrefetch`).
const PREFETCH: usize = 3;
/// `previous()` goes back this far.
const HISTORY: usize = 20;

/// What the window asks for.
#[derive(Debug)]
pub enum Command {
    /// A playlist link or a search.
    Submit(String),
    /// Endless radio like this search result.
    PlayResult(usize),
    /// Hide the search results.
    ClearResults,
    /// Pause or play.
    TogglePause,
    /// Skip to the next track.
    Next,
    /// Back to the previous track.
    Previous,
    /// Never play this track again.
    Dislike,
    /// Jump by this many seconds.
    Seek(f64),
    /// Jump to this second.
    SeekTo(f64),
    /// Change the volume by this much.
    Volume(f64),
    /// Play a file or URL straight in mpv, outside the radio (`--play`).
    PlayUrl(String),
}

/// What the window shows: a copy, swapped whole on each change.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The track playing, empty before the first.
    pub current: Track,
    /// Seconds into it.
    pub position: f64,
    /// Its length.
    pub duration: f64,
    /// Paused.
    pub paused: bool,
    /// mpv's volume, 0–130.
    pub volume: f64,
    /// The next tracks.
    pub upcoming: Vec<Track>,
    /// Search results, empty when none are shown.
    pub results: Vec<Track>,
    /// "Searching…", "Loading…".
    pub status: String,
    /// The last thing that went wrong, empty if nothing.
    pub error: String,
    /// The current track's cover and its id.
    pub cover: Option<(String, Arc<Cover>)>,
    /// A playlist's radio rather than one song's.
    pub from_playlist: bool,
}

enum Message {
    Ui(Command),
    Searched(String, Result<Vec<Track>, String>),
    Playlist(u64, Result<Vec<Track>, String>),
    Mix(u64, Track, Result<Vec<Track>, String>),
    Retry(u64),
    Resolved(String, Result<String, String>),
    Cover(String, Option<Arc<Cover>>),
    Mpv(mpv::Event),
    Tick,
    Quit(Sender<()>),
}

/// The window's handle on the engine. Dropping it stops the engine and mpv.
pub struct Handle {
    send: Sender<Message>,
    hidden: Arc<AtomicBool>,
    snapshot: Arc<Mutex<Arc<Snapshot>>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Handle {
    /// Starts the engine; it calls `repaint` after each change, unless hidden. `demo` fills
    /// it with made-up tracks and plays nothing, for measuring the window alone.
    pub fn start(repaint: Repaint, demo: Option<Option<Arc<Cover>>>) -> Self {
        let (send, receive) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(Arc::new(Snapshot { volume: 100.0, ..Snapshot::default() })));
        let hidden = Arc::new(AtomicBool::new(false));
        let mut engine = Engine::new(repaint, send.clone(), Arc::clone(&snapshot), Arc::clone(&hidden));
        if let Some(cover) = demo {
            engine.demo(cover);
        }
        let thread = thread::Builder::new()
            .name("engine".into())
            .spawn(move || engine.run(&receive))
            .expect("the engine thread starts");
        Self { send, hidden, snapshot, thread: Some(thread) }
    }

    /// Asks the engine for something.
    pub fn send(&self, command: Command) {
        let _ = self.send.send(Message::Ui(command));
    }

    /// A sender for other threads (the tray).
    pub fn sender(&self) -> CommandSender {
        CommandSender(self.send.clone(), Arc::clone(&self.hidden), Arc::clone(&self.snapshot))
    }

    /// While the window is hidden the engine stops asking it to repaint: a
    /// toolkit can't always tell (eframe on X11), and would paint each second
    /// for nobody.
    pub fn set_hidden(&self, hidden: bool) {
        self.hidden.store(hidden, Ordering::Relaxed);
    }

    /// As set by [`Self::set_hidden`] or the tray.
    pub fn is_hidden(&self) -> bool {
        self.hidden.load(Ordering::Relaxed)
    }

    /// The latest state.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.snapshot.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        stop(&self.send);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Sends commands from any thread.
#[derive(Clone)]
pub struct CommandSender(Sender<Message>, Arc<AtomicBool>, Arc<Mutex<Arc<Snapshot>>>);

impl CommandSender {
    /// Asks the engine for something.
    pub fn send(&self, command: Command) {
        let _ = self.0.send(Message::Ui(command));
    }

    /// As [`Handle::set_hidden`].
    pub fn set_hidden(&self, hidden: bool) {
        self.1.store(hidden, Ordering::Relaxed);
    }

    /// The latest state, as [`Handle::snapshot`].
    pub fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.2.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// Stops the engine and mpv, waiting until they are.
    pub fn stop(&self) {
        stop(&self.0);
    }
}

fn stop(send: &Sender<Message>) {
    let (done, wait) = mpsc::channel();
    if send.send(Message::Quit(done)).is_ok() {
        let _ = wait.recv_timeout(Duration::from_secs(2));
    }
}

struct Engine {
    repaint: Repaint,
    hidden: Arc<AtomicBool>,
    send: Sender<Message>,
    shared: Arc<Mutex<Arc<Snapshot>>>,
    view: Snapshot,
    radio: RadioQueue<SplitMix64>,
    /// Bumped by each new radio, so a late answer for an old one is dropped.
    generation: u64,
    radio_on: bool,
    mix_pending: bool,
    failures: u32,
    /// Play as soon as a track is queued.
    waiting: bool,
    history: Vec<Track>,
    streams: HashMap<String, String>,
    resolving: Option<String>,
    /// The current track waits for its stream.
    awaiting: bool,
    mpv: Option<Mpv>,
    demo: bool,
}

impl Engine {
    fn new(
        repaint: Repaint,
        send: Sender<Message>,
        shared: Arc<Mutex<Arc<Snapshot>>>,
        hidden: Arc<AtomicBool>,
    ) -> Self {
        Self {
            repaint,
            hidden,
            send,
            shared,
            view: Snapshot { volume: 100.0, ..Snapshot::default() },
            radio: RadioQueue::new(Mode::Chain, SplitMix64::from_entropy()),
            generation: 0,
            radio_on: false,
            mix_pending: false,
            failures: 0,
            waiting: false,
            history: Vec::new(),
            streams: HashMap::new(),
            resolving: None,
            awaiting: false,
            mpv: None,
            demo: false,
        }
    }

    fn run(mut self, receive: &Receiver<Message>) {
        loop {
            let message = match receive.recv_timeout(Duration::from_secs(1)) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) if self.demo => Message::Tick,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if let Message::Quit(done) = message {
                self.mpv = None;
                let _ = done.send(());
                return;
            }
            self.handle(message);
        }
    }

    /// Runs `work` on a thread and posts its result back.
    fn spawn(&self, work: impl FnOnce() -> Message + Send + 'static) {
        let send = self.send.clone();
        thread::spawn(move || {
            let _ = send.send(work());
        });
    }

    fn publish(&mut self) {
        self.view.upcoming = self.radio.queue().iter().take(50).cloned().collect();
        let snapshot = Arc::new(self.view.clone());
        *self.shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::clone(&snapshot);
        if !self.hidden.load(Ordering::Relaxed) {
            (self.repaint)(&snapshot);
        }
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Ui(command) => self.command(command),
            Message::Searched(query, result) => {
                self.view.status.clear();
                match result {
                    Ok(tracks) if tracks.is_empty() => {
                        self.view.error = format!("Nothing found for \u{201c}{query}\u{201d}.")
                    }
                    Ok(tracks) => self.view.results = tracks,
                    Err(e) => self.view.error = e,
                }
            }
            Message::Playlist(generation, result) if generation == self.generation => {
                self.view.status.clear();
                match result {
                    Ok(seeds) if !seeds.is_empty() => {
                        self.view.status = format!("{} tracks in playlist", seeds.len());
                        self.radio.set_seeds(seeds);
                        self.radio_on = true;
                        self.refill();
                    }
                    Ok(_) => self.view.error = "That playlist has no playable tracks.".into(),
                    Err(e) => self.view.error = format!("Couldn't load the playlist: {e}"),
                }
            }
            Message::Mix(generation, seed, result) if generation == self.generation => {
                self.mix_pending = false;
                match result {
                    Ok(mix) => {
                        self.failures = 0;
                        self.view.error.clear();
                        self.radio.add_radio(&seed, &mix);
                        self.queue_changed();
                        self.refill();
                    }
                    Err(e) => {
                        self.failures += 1;
                        if self.failures >= 3 {
                            self.view.error = e;
                        }
                        // Offline, retrying at once fails at once; waiting rides out a reconnect.
                        let wait = Duration::from_secs(5 * u64::from(self.failures.min(6)));
                        self.spawn(move || {
                            thread::sleep(wait);
                            Message::Retry(generation)
                        });
                    }
                }
            }
            Message::Retry(generation) if generation == self.generation => self.refill(),
            Message::Resolved(id, result) => {
                self.resolving = None;
                let current = id == self.view.current.id;
                match result {
                    Ok(url) => {
                        if current && self.awaiting {
                            self.awaiting = false;
                            self.load(&url);
                        }
                        self.streams.insert(id, url);
                    }
                    // The watch page is the fallback: mpv's ytdl_hook resolves it itself.
                    Err(_) if current && self.awaiting => {
                        self.awaiting = false;
                        self.load(&tools::watch_url(&id));
                    }
                    Err(_) => {}
                }
                self.resolve_next();
            }
            Message::Cover(id, image) if id == self.view.current.id => self.view.cover = image.map(|i| (id, i)),
            // The clock shows whole seconds: a repaint for each of mpv's position ticks would show nothing new.
            Message::Mpv(mpv::Event::Position(seconds)) => {
                let shown = self.view.position.floor();
                self.view.position = seconds;
                if seconds.floor() == shown {
                    return;
                }
            }
            Message::Mpv(event) => self.mpv_event(event),
            Message::Tick => {
                self.view.position = (self.view.position + 1.0) % self.view.duration.max(1.0);
            }
            _ => return,
        }
        self.publish();
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Submit(text) => {
                let text = text.trim().to_owned();
                if text.is_empty() || self.demo {
                    return;
                }
                self.view.error.clear();
                if is_link(&text) {
                    self.new_radio(Mode::Playlist);
                    self.view.status = "Loading the playlist…".into();
                    let generation = self.generation;
                    self.spawn(move || Message::Playlist(generation, tools::playlist(&text)));
                } else {
                    self.view.status = "Searching…".into();
                    self.spawn(move || {
                        let result = net::search(&text);
                        Message::Searched(text, result)
                    });
                }
            }
            Command::PlayResult(index) => {
                let Some(song) = self.view.results.get(index).cloned() else { return };
                self.view.results.clear();
                if self.demo {
                    return;
                }
                self.new_radio(Mode::Chain);
                self.radio.set_seeds(vec![song.clone()]);
                self.radio.set_chain_seed(song);
                self.radio_on = true;
                self.refill();
            }
            Command::ClearResults => self.view.results.clear(),
            Command::TogglePause => self.mpv_command(serde_json::json!(["cycle", "pause"])),
            Command::Next => self.play_next(),
            Command::Previous => {
                if let Some(track) = self.history.pop() {
                    let current = std::mem::take(&mut self.view.current);
                    if !current.id.is_empty() {
                        self.radio.push_front(current);
                    }
                    self.play(track, false);
                }
            }
            Command::Dislike => {
                let id = self.view.current.id.clone();
                if !id.is_empty() {
                    self.radio.dislike(id);
                    self.play_next();
                }
            }
            Command::Seek(by) => self.mpv_command(serde_json::json!(["seek", by, "relative"])),
            Command::SeekTo(at) => self.mpv_command(serde_json::json!(["seek", at, "absolute"])),
            Command::PlayUrl(url) => {
                self.view.current = Track::new("direct", url.clone(), "");
                self.view.position = 0.0;
                self.load(&url);
            }
            Command::Volume(by) => {
                let volume = (self.view.volume + by).clamp(0.0, 130.0);
                self.mpv_command(serde_json::json!(["set_property", "volume", volume]));
            }
        }
    }

    fn new_radio(&mut self, mode: Mode) {
        self.generation += 1;
        self.radio = RadioQueue::new(mode, SplitMix64::from_entropy());
        self.view.from_playlist = mode == Mode::Playlist;
        self.radio_on = false;
        self.mix_pending = false;
        self.failures = 0;
        self.waiting = true;
    }

    /// Asks for the next seed's mix once the queue runs low (`Backend::refill`).
    fn refill(&mut self) {
        if !self.radio_on || self.mix_pending || self.radio.queue().len() >= LOW_WATER {
            return;
        }
        let seed = if self.radio.mode() == Mode::Chain {
            self.radio.chain_seed().clone()
        } else {
            match self.radio.next_seed() {
                Some(seed) => seed.clone(),
                None => return,
            }
        };
        self.mix_pending = true;
        let generation = self.generation;
        let for_mix = seed.clone();
        self.spawn(move || {
            let result = net::mix(&for_mix);
            Message::Mix(generation, for_mix, result)
        });
        if self.radio.queue_seed(&seed) {
            self.queue_changed();
        }
    }

    fn queue_changed(&mut self) {
        if self.waiting && !self.radio.queue().is_empty() {
            self.play_next();
        } else {
            self.resolve_next();
        }
    }

    fn play_next(&mut self) {
        match self.radio.pop_next() {
            Some(track) => self.play(track, true),
            None => self.waiting = true,
        }
        self.refill();
    }

    fn play(&mut self, track: Track, remember: bool) {
        let previous = std::mem::replace(&mut self.view.current, track.clone());
        if remember && !previous.id.is_empty() {
            self.history.push(previous);
            if self.history.len() > HISTORY {
                self.history.remove(0);
            }
        }
        self.radio.set_current(track.clone());
        self.waiting = false;
        self.view.position = 0.0;
        self.view.duration = track.duration;
        self.view.cover = None;
        let id = track.id.clone();
        self.spawn(move || {
            let image = net::cover(&id);
            Message::Cover(id, image)
        });
        if let Some(url) = self.streams.get(&track.id).cloned() {
            self.awaiting = false;
            self.load(&url);
        } else {
            self.awaiting = true;
        }
        self.resolve_next();
    }

    /// One yt-dlp at a time: the current track's stream first, then the next few.
    fn resolve_next(&mut self) {
        if self.resolving.is_some() || self.demo {
            return;
        }
        let current = (!self.view.current.id.is_empty()).then_some(&self.view.current);
        let next = current
            .into_iter()
            .chain(self.radio.queue().iter().take(PREFETCH))
            .find(|t| !self.streams.contains_key(&t.id))
            .map(|t| t.id.clone());
        if let Some(id) = next {
            self.resolving = Some(id.clone());
            self.spawn(move || {
                let result = tools::resolve(&id);
                Message::Resolved(id, result)
            });
        }
    }

    fn load(&mut self, url: &str) {
        if self.mpv.is_none() {
            let send = self.send.clone();
            match Mpv::start(move |event| {
                let _ = send.send(Message::Mpv(event));
            }) {
                Ok(mpv) => self.mpv = Some(mpv),
                Err(e) => {
                    self.view.error = e;
                    return;
                }
            }
        }
        if let Some(mpv) = &self.mpv {
            mpv.load(url);
        }
    }

    fn mpv_command(&self, args: serde_json::Value) {
        if let Some(mpv) = &self.mpv {
            mpv.command(args);
        }
    }

    fn mpv_event(&mut self, event: mpv::Event) {
        match event {
            mpv::Event::Position(_) => {}
            mpv::Event::Duration(seconds) if seconds > 0.0 => self.view.duration = seconds,
            mpv::Event::Duration(_) => {}
            mpv::Event::Paused(paused) => self.view.paused = paused,
            mpv::Event::Volume(volume) => self.view.volume = volume,
            mpv::Event::Ended { error } => {
                if error {
                    // An expired or bad link: forget it so a replay resolves afresh.
                    self.streams.remove(&self.view.current.id);
                }
                self.play_next();
            }
            mpv::Event::Gone(reason) => {
                self.mpv = None;
                self.view.error = format!("mpv stopped: {reason}");
            }
        }
    }

    /// Made-up tracks in several scripts and a fake clock, with no mpv and no network.
    fn demo(&mut self, cover: Option<Arc<Cover>>) {
        self.demo = true;
        let titles = [
            ("Waka Waka (This Time for Africa)", "Shakira"),
            ("Группа крови", "Кино"),
            ("夜に駆ける", "YOASOBI"),
            ("Dynamite", "BTS"),
            ("밤편지", "아이유"),
            ("月亮代表我的心", "邓丽君"),
            ("Plastic Love", "竹内まりや"),
            ("Ojitos Lindos", "Bad Bunny"),
            ("Kun Faya Kun", "A.R. Rahman"),
            ("Ya Lili", "Balti"),
        ];
        let track = |i: usize| {
            let (title, artist) = titles[i % titles.len()];
            let title = if i < titles.len() { title.to_owned() } else { format!("{title} {}", i / titles.len() + 1) };
            let mut t = Track::new(format!("demo{i:07}"), title, artist);
            t.duration = 180.0 + (i * 17 % 120) as f64;
            t
        };
        self.radio = RadioQueue::new(Mode::Chain, SplitMix64::new(1));
        for i in 1..=30 {
            let _ = self.radio.queue_seed(&track(i));
        }
        self.view.current = track(0);
        self.view.duration = self.view.current.duration;
        self.view.results = (0..20).map(|i| track(i + 3)).collect();
        self.view.cover = cover.map(|c| (self.view.current.id.clone(), c));
        self.view.status = "Demo: no network, no mpv".into();
        self.publish();
    }
}
