//! A separate `mpv --idle` process, driven over its JSON IPC: a Unix socket,
//! or a named pipe on Windows. Same flags as `src/mpv.cpp`.
//!
//! One thread owns the connection and never reads and writes at once: a
//! Windows pipe opened as a plain file serializes the two, so a read waiting
//! for an event would hold up every command. Instead the thread writes what
//! the engine sent, then a numbered request, and reads up to its reply,
//! taking the events that came in meanwhile, every quarter of a second.

use std::convert::Infallible;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::tools;

/// What mpv reports.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// The file of the load with this number ([`Mpv::load`]) has started: positions from now on are its own.
    Started(u64),
    /// Seconds into the track.
    Position(f64),
    /// The track's length in seconds.
    Duration(f64),
    /// Paused or playing.
    Paused(bool),
    /// 0–130.
    Volume(f64),
    /// The track finished, by itself or failing.
    Ended {
        /// It failed to play.
        error: bool,
    },
    /// mpv can't be started, or went away.
    Failed(Failure),
}

/// Why mpv isn't there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// It wouldn't start.
    NotInstalled,
    /// Its socket never came up.
    NoConnection,
    /// It quit on its own.
    Stopped,
}

/// What the connection's thread is asked to send.
enum Order {
    Command(Value),
    /// A `loadfile`, with the load's number.
    Load(u64, Value),
}

/// The running mpv. Dropping it ends the process.
pub struct Mpv {
    child: Child,
    commands: Sender<Order>,
    /// Set while the connection lives; [`Self::alive`] reads it.
    alive: Arc<AtomicBool>,
    /// Set when this side ends mpv, so its going isn't reported as a failure.
    quitting: Arc<AtomicBool>,
    #[cfg(unix)]
    socket: PathBuf,
}

const POLL: Duration = Duration::from_millis(250);

impl Mpv {
    /// What mpv is started with.
    fn arguments(socket: &Path) -> Vec<String> {
        let mut args = vec![
            "--idle=yes".to_owned(),
            // Kept open, as mpv.conf may ask, a track pauses at its end and the next one never comes.
            "--keep-open=no".into(),
            "--no-video".into(),
            "--force-window=no".into(),
            "--audio-display=no".into(),
            "--no-terminal".into(),
            "--ytdl-format=bestaudio/best".into(),
            // A stream link that fails is no page for yt-dlp: running it anyway held the next try up by seconds.
            "--script-opts=ytdl_hook-exclude=googlevideo.com/videoplayback".into(),
            "--demuxer-max-bytes=1MiB".into(),
            "--demuxer-max-back-bytes=256KiB".into(),
            "--load-scripts=no".into(),
            "--osc=no".into(),
            "--load-stats-overlay=no".into(),
            "--load-auto-profiles=no".into(),
            format!("--input-ipc-server={}", socket.display()),
        ];
        if cfg!(target_os = "macos") {
            args.push("--input-media-keys=no".into());
        }
        if let Some(ytdlp) = tools::own_ytdlp() {
            // In a folder of its own, where mpv doesn't look. Appended, a path with a comma stays whole.
            args.push(format!("--script-opts-append=ytdl_hook-ytdl_path={}", ytdlp.display()));
        }
        args
    }

    /// Starts mpv and connects to it on a thread that calls `events` for each event.
    pub fn start(events: impl Fn(Event) + Send + 'static) -> Result<Self, Failure> {
        let socket = socket_path();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&socket);
        let mut command = tools::command(&tools::find("mpv"));
        command.args(Self::arguments(&socket)).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(target_os = "linux")]
        end_with_parent(&mut command);
        let child = command.spawn().map_err(|_| Failure::NotInstalled)?;
        let (commands, receive) = mpsc::channel::<Order>();
        let path = socket.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let quitting = Arc::new(AtomicBool::new(false));
        let (alive_flag, quitting_flag) = (Arc::clone(&alive), Arc::clone(&quitting));
        thread::Builder::new()
            .name("mpv-ipc".into())
            .spawn(move || {
                let failure = match connect(&path) {
                    Some(stream) => {
                        let Err(why) = run(stream, &receive, &events);
                        if !quitting_flag.load(Ordering::Relaxed) {
                            crate::log::note("mpv", &format!("lost mpv: {why}"));
                        }
                        Failure::Stopped
                    }
                    None => Failure::NoConnection,
                };
                alive_flag.store(false, Ordering::Relaxed);
                if !quitting_flag.load(Ordering::Relaxed) {
                    events(Event::Failed(failure));
                }
            })
            .map_err(|_| Failure::NotInstalled)?;
        Ok(Self {
            child,
            commands,
            alive,
            quitting,
            #[cfg(unix)]
            socket,
        })
    }

    /// Sends an IPC command, e.g. `["set_property", "volume", 80]`.
    pub fn command(&self, args: Value) {
        let _ = self.commands.send(Order::Command(args));
    }

    /// False once mpv has gone, so the next load starts it again.
    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    /// Loads `url` from the start, to play at once or to wait `paused`. [`Event::Started`] names
    /// the load by its `number`.
    pub fn load(&self, number: u64, url: &str, paused: bool) {
        let _ = self.commands.send(Order::Load(number, json!(["loadfile", url, "replace"])));
        self.command(json!(["set_property", "pause", paused]));
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        self.quitting.store(true, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn socket_path() -> PathBuf {
    let name = format!("drift-mpv-{}", std::process::id());
    if cfg!(windows) {
        PathBuf::from(format!(r"\\.\pipe\{name}"))
    } else {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        dir.join(format!("{name}.sock"))
    }
}

/// An idle mpv would outlive a crashed or killed Drift forever; the kernel ends it with us.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn end_with_parent(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: prctl is async-signal-safe and touches nothing of the parent's.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
}

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = std::fs::File;

fn connect(path: &Path) -> Option<Stream> {
    // mpv takes a moment to create its socket; src/mpv.cpp retries every 50 ms too.
    for _ in 0..200 {
        #[cfg(unix)]
        let stream = Stream::connect(path);
        #[cfg(windows)]
        let stream = std::fs::OpenOptions::new().read(true).write(true).open(path);
        if let Ok(stream) = stream {
            return Some(stream);
        }
        thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Drives the connection until it ends; the error says why.
fn run(stream: Stream, commands: &mpsc::Receiver<Order>, events: &impl Fn(Event)) -> Result<Infallible, String> {
    let mut reader = BufReader::new(stream);
    for (id, name) in ["time-pos", "duration", "pause", "volume"].iter().enumerate() {
        send(reader.get_mut(), &json!({"command": ["observe_property", id + 1, name]}))?;
    }
    // mpv's own errors come over the socket as log-message events, for drift.log.
    send(reader.get_mut(), &json!({"command": ["request_log_messages", "error"]}))?;
    let mut request = 0u64;
    let mut playback = Playback::default();
    loop {
        match commands.recv_timeout(POLL) {
            Ok(order) => {
                // Send the rest of what queued up before reading.
                for order in std::iter::once(order).chain(commands.try_iter()) {
                    send_order(reader.get_mut(), order, &mut request, &mut playback)?;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("closed".into()),
        }
        request += 1;
        send(reader.get_mut(), &json!({"command": ["get_property", "pid"], "request_id": request}))?;
        read_until(&mut reader, request, &mut playback, events)?;
    }
}

/// Which of mpv's files the engine last loaded, so what the files before it
/// still report (their end, their position, their length) is dropped: on a
/// quick run of skips those arrive after the next load and would land on it.
#[derive(Debug, Default)]
struct Playback {
    /// The engine's number for the last load.
    load: u64,
    /// The request id of the last `loadfile`, until its reply names its playlist entry.
    load_request: Option<u64>,
    /// That entry; `None` before the first load, or from an mpv too old to name it.
    entry: Option<i64>,
    /// Its file has started, so `time-pos` and `duration` are its own.
    started: bool,
}

impl Playback {
    /// The `loadfile` of this load went out with this request id.
    fn loading(&mut self, load: u64, request: u64) {
        self.load = load;
        self.load_request = Some(request);
        self.entry = None;
        self.started = false;
    }

    /// Its reply, with the entry mpv added for it (mpv 0.33 and later).
    fn loaded(&mut self, entry: Option<i64>) {
        self.load_request = None;
        self.entry = entry;
        // An mpv that doesn't say isn't filtered.
        self.started = entry.is_none();
    }

    /// The event is about the file last loaded; one that names no entry is taken as such.
    fn current(&self, message: &Value) -> bool {
        let named = message["playlist_entry_id"].as_i64();
        self.load_request.is_none() && (self.entry.is_none() || named.is_none() || named == self.entry)
    }

    /// Positions and lengths now are the last loaded file's.
    fn playing(&self) -> bool {
        self.load_request.is_none() && self.started
    }
}

/// Sends a command; a `loadfile` with a request id, whose reply names the file's entry.
fn send_order(stream: &mut impl Write, order: Order, request: &mut u64, playback: &mut Playback) -> Result<(), String> {
    match order {
        Order::Command(args) => send(stream, &json!({ "command": args })),
        Order::Load(number, args) => {
            *request += 1;
            playback.loading(number, *request);
            send(stream, &json!({ "command": args, "request_id": *request }))
        }
    }
}

fn send(stream: &mut impl Write, message: &Value) -> Result<(), String> {
    let mut line = message.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).and_then(|()| stream.flush()).map_err(|e| e.to_string())
}

/// Reads lines up to the reply to `request`, passing on the events among them.
fn read_until<R: Read>(
    reader: &mut BufReader<R>,
    request: u64,
    playback: &mut Playback,
    events: &impl Fn(Event),
) -> Result<(), String> {
    let mut line = Vec::new();
    // time-pos changes many times a second; only the last of a batch matters.
    let mut position = None;
    loop {
        line.clear();
        // Bytes rather than a String: mpv passes on what its yt-dlp prints as it is, on Windows in
        // the system's code page at times, and one such error mustn't cost the connection.
        if reader.read_until(b'\n', &mut line).map_err(|e| e.to_string())? == 0 {
            return Err("mpv quit".into());
        }
        let Ok(message) = serde_json::from_str::<Value>(&String::from_utf8_lossy(&line)) else { continue };
        let reply = message["request_id"].as_u64();
        if reply.is_some() && reply == playback.load_request {
            playback.loaded(message["data"]["playlist_entry_id"].as_i64());
            if playback.started {
                events(Event::Started(playback.load));
            }
            continue;
        }
        if reply == Some(request) {
            break;
        }
        match message["event"].as_str() {
            Some("property-change") => {
                let data = &message["data"];
                match message["name"].as_str() {
                    Some("time-pos") if playback.playing() => position = data.as_f64().or(position),
                    Some("duration") if playback.playing() => {
                        data.as_f64().into_iter().for_each(|d| events(Event::Duration(d)));
                    }
                    Some("pause") => data.as_bool().into_iter().for_each(|p| events(Event::Paused(p))),
                    Some("volume") => data.as_f64().into_iter().for_each(|v| events(Event::Volume(v))),
                    _ => {}
                }
            }
            Some("start-file") if playback.current(&message) => {
                playback.started = true;
                events(Event::Started(playback.load));
            }
            Some("end-file") => {
                // The old track's position mustn't land on the next one.
                position = None;
                if !playback.current(&message) {
                    continue;
                }
                // "stop" and "redirect" come from our own loads replacing a track.
                let error = match message["reason"].as_str() {
                    Some("eof") => false,
                    Some("error") => true,
                    _ => continue,
                };
                if let Some(why) = message["file_error"].as_str().filter(|_| error) {
                    crate::log::note("mpv", &format!("couldn't play: {why}"));
                }
                events(Event::Ended { error });
            }
            Some("log-message") => {
                let (prefix, text) =
                    (message["prefix"].as_str().unwrap_or("mpv"), message["text"].as_str().unwrap_or(""));
                crate::log::note("mpv", &format!("{prefix}: {}", text.trim_end()));
            }
            _ => {}
        }
    }
    if let Some(seconds) = position {
        events(Event::Position(seconds));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// What mpv says in reply to a ping with `request`, after `lines`, as the events passed on.
    fn read(lines: &[Value], request: u64, playback: &mut Playback) -> Vec<Event> {
        let mut text = String::new();
        for line in lines {
            text.push_str(&line.to_string());
            text.push('\n');
        }
        text.push_str(&json!({"request_id": request, "error": "success", "data": 1}).to_string());
        text.push('\n');
        let seen = RefCell::new(Vec::new());
        read_until(&mut BufReader::new(text.as_bytes()), request, playback, &|e| seen.borrow_mut().push(e))
            .expect("the ping's reply");
        seen.into_inner()
    }

    fn time(seconds: f64) -> Value {
        json!({"event": "property-change", "name": "time-pos", "data": seconds})
    }

    fn duration(seconds: f64) -> Value {
        json!({"event": "property-change", "name": "duration", "data": seconds})
    }

    fn end(entry: i64, reason: &str) -> Value {
        json!({"event": "end-file", "reason": reason, "playlist_entry_id": entry})
    }

    fn start(entry: i64) -> Value {
        json!({"event": "start-file", "playlist_entry_id": entry})
    }

    fn reply(request: u64, entry: i64) -> Value {
        json!({"request_id": request, "error": "success", "data": {"playlist_entry_id": entry}})
    }

    /// Entry 1 playing, as after its load.
    fn playing_first() -> Playback {
        let mut playback = Playback::default();
        playback.loading(7, 1);
        let events = read(&[reply(1, 1), start(1), duration(200.0)], 2, &mut playback);
        assert_eq!(events, [Event::Started(7), Event::Duration(200.0)]);
        playback
    }

    #[test]
    fn tracks_end_whatever_mpv_conf_says() {
        assert!(Mpv::arguments(Path::new("socket")).contains(&"--keep-open=no".to_owned()));
    }

    #[test]
    fn passes_on_the_current_track() {
        let mut playback = playing_first();
        assert_eq!(read(&[time(1.0), time(2.0)], 3, &mut playback), [Event::Position(2.0)]);
        assert_eq!(read(&[end(1, "eof")], 4, &mut playback), [Event::Ended { error: false }]);
    }

    #[test]
    fn drops_what_the_track_before_says_after_a_load() {
        let mut playback = playing_first();
        playback.loading(8, 3);
        // Before mpv took the load: the old track's position, length and failure.
        let events = read(
            &[time(80.0), duration(240.0), end(1, "error"), reply(3, 2), end(1, "stop"), start(2)],
            4,
            &mut playback,
        );
        assert_eq!(events, [Event::Started(8)]);
        assert_eq!(
            read(&[duration(180.0), time(0.5)], 5, &mut playback),
            [Event::Duration(180.0), Event::Position(0.5)]
        );
    }

    #[test]
    fn an_old_tracks_end_after_the_reply_is_dropped() {
        let mut playback = playing_first();
        playback.loading(8, 3);
        assert_eq!(read(&[reply(3, 2), end(1, "error"), time(80.0)], 4, &mut playback), []);
        assert_eq!(
            read(&[start(2), end(2, "error")], 5, &mut playback),
            [Event::Started(8), Event::Ended { error: true }]
        );
    }

    #[test]
    fn a_replaced_tracks_position_is_not_sent() {
        let mut playback = playing_first();
        // The new load's reply came in an earlier batch; this one ends the old track.
        playback.loading(8, 3);
        read(&[reply(3, 2)], 4, &mut playback);
        assert_eq!(read(&[time(80.0), end(1, "stop"), start(2)], 5, &mut playback), [Event::Started(8)]);
    }

    #[test]
    fn an_mpv_without_entry_ids_is_not_filtered() {
        let mut playback = Playback::default();
        playback.loading(7, 1);
        let events = read(
            &[json!({"request_id": 1, "error": "success"}), time(3.0), json!({"event": "end-file", "reason": "eof"})],
            2,
            &mut playback,
        );
        assert_eq!(events, [Event::Started(7), Event::Ended { error: false }]);
        assert_eq!(read(&[time(4.0)], 3, &mut playback), [Event::Position(4.0)]);
    }

    #[test]
    fn a_line_that_is_not_utf8_does_not_end_the_connection() {
        let mut playback = playing_first();
        // A Russian Windows' own error, in its code page.
        let mut text = br#"{"event":"log-message","prefix":"ytdl_hook","level":"error","text":"ERROR: "#.to_vec();
        text.extend(b"\xcd\xe5\xe2\xee\xe7\xec\xee\xe6\xed\xee\"}\n");
        text.extend(format!("{}\n{}\n", end(1, "error"), json!({"request_id": 3, "data": 1})).bytes());
        let seen = RefCell::new(Vec::new());
        read_until(&mut BufReader::new(&text[..]), 3, &mut playback, &|e| seen.borrow_mut().push(e))
            .expect("the ping's reply");
        assert_eq!(seen.into_inner(), [Event::Ended { error: true }]);
        assert!(crate::log::captured().iter().any(|line| line.starts_with("[mpv] ytdl_hook: ERROR: \u{fffd}")));
    }

    #[test]
    fn pause_and_volume_always_pass() {
        let mut playback = playing_first();
        playback.loading(8, 3);
        let lines = [
            json!({"event": "property-change", "name": "pause", "data": true}),
            json!({"event": "property-change", "name": "volume", "data": 70.0}),
        ];
        assert_eq!(read(&lines, 4, &mut playback), [Event::Paused(true), Event::Volume(70.0)]);
    }
}
