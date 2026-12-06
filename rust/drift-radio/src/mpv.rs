//! A separate `mpv --idle` process, driven over its JSON IPC: a Unix socket,
//! or a named pipe on Windows. Same flags as `src/mpv.cpp`.
//!
//! One thread owns the connection and never reads and writes at once: a
//! Windows pipe opened as a plain file serializes the two, so a read waiting
//! for an event would hold up every command. Instead the thread writes what
//! the engine sent, then a numbered request, and reads up to its reply,
//! taking the events that came in meanwhile, every quarter of a second.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::tools;

/// What mpv reports.
#[derive(Debug)]
pub enum Event {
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

/// The running mpv. Dropping it ends the process.
pub struct Mpv {
    child: Child,
    commands: Sender<Value>,
    /// Set while the connection lives; [`Self::alive`] reads it.
    alive: Arc<AtomicBool>,
    /// Set when this side ends mpv, so its going isn't reported as a failure.
    quitting: Arc<AtomicBool>,
    #[cfg(unix)]
    socket: PathBuf,
}

const POLL: Duration = Duration::from_millis(250);

impl Mpv {
    /// Starts mpv and connects to it on a thread that calls `events` for each event.
    pub fn start(events: impl Fn(Event) + Send + 'static) -> Result<Self, Failure> {
        let socket = socket_path();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&socket);
        let mut args = vec![
            "--idle=yes".to_owned(),
            "--no-video".into(),
            "--force-window=no".into(),
            "--audio-display=no".into(),
            "--no-terminal".into(),
            "--ytdl-format=bestaudio/best".into(),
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
        let mut command = tools::command(&tools::find("mpv"));
        command.args(&args).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(target_os = "linux")]
        end_with_parent(&mut command);
        let child = command.spawn().map_err(|_| Failure::NotInstalled)?;
        let (commands, receive) = mpsc::channel::<Value>();
        let path = socket.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let quitting = Arc::new(AtomicBool::new(false));
        let (alive_flag, quitting_flag) = (Arc::clone(&alive), Arc::clone(&quitting));
        thread::Builder::new()
            .name("mpv-ipc".into())
            .spawn(move || {
                let failure = match connect(&path) {
                    Some(stream) => {
                        let why = run(stream, &receive, &events);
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

    /// Sends an IPC command, e.g. `["loadfile", url, "replace"]`.
    pub fn command(&self, args: Value) {
        let _ = self.commands.send(args);
    }

    /// False once mpv has gone, so the next load starts it again.
    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    /// Plays `url` from the start.
    pub fn load(&self, url: &str) {
        self.command(json!(["loadfile", url, "replace"]));
        self.command(json!(["set_property", "pause", false]));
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

fn connect(path: &PathBuf) -> Option<Stream> {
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

fn run(stream: Stream, commands: &mpsc::Receiver<Value>, events: &impl Fn(Event)) -> String {
    let mut reader = BufReader::new(stream);
    for (id, name) in ["time-pos", "duration", "pause", "volume"].iter().enumerate() {
        if let Err(e) = send(reader.get_mut(), &json!({"command": ["observe_property", id + 1, name]})) {
            return e;
        }
    }
    // mpv's own errors come over the socket as log-message events, for drift.log.
    if let Err(e) = send(reader.get_mut(), &json!({"command": ["request_log_messages", "error"]})) {
        return e;
    }
    let mut request = 0u64;
    loop {
        match commands.recv_timeout(POLL) {
            Ok(args) => {
                if let Err(e) = send(reader.get_mut(), &json!({ "command": args })) {
                    return e;
                }
                // Send the rest of what queued up before reading.
                while let Ok(args) = commands.try_recv() {
                    if let Err(e) = send(reader.get_mut(), &json!({ "command": args })) {
                        return e;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return "closed".into(),
        }
        request += 1;
        let ping = json!({"command": ["get_property", "pid"], "request_id": request});
        if let Err(e) = send(reader.get_mut(), &ping) {
            return e;
        }
        if let Err(e) = read_until(&mut reader, request, events) {
            return e;
        }
    }
}

fn send(stream: &mut impl Write, message: &Value) -> Result<(), String> {
    let mut line = message.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).and_then(|()| stream.flush()).map_err(|e| e.to_string())
}

/// Reads lines up to the reply to `request`, passing on the events among them.
fn read_until<R: Read>(reader: &mut BufReader<R>, request: u64, events: &impl Fn(Event)) -> Result<(), String> {
    let mut line = String::new();
    // time-pos changes many times a second; only the last of a batch matters.
    let mut position = None;
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("mpv quit".into());
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        if message["request_id"].as_u64() == Some(request) {
            break;
        }
        match message["event"].as_str() {
            Some("property-change") => {
                let data = &message["data"];
                match message["name"].as_str() {
                    Some("time-pos") => position = data.as_f64().or(position),
                    Some("duration") => data.as_f64().into_iter().for_each(|d| events(Event::Duration(d))),
                    Some("pause") => data.as_bool().into_iter().for_each(|p| events(Event::Paused(p))),
                    Some("volume") => data.as_f64().into_iter().for_each(|v| events(Event::Volume(v))),
                    _ => {}
                }
            }
            // "stop" and "redirect" come from our own loads replacing a track.
            Some("end-file") => {
                let error = match message["reason"].as_str() {
                    Some("eof") => false,
                    Some("error") => true,
                    _ => continue,
                };
                if let Some(why) = message["file_error"].as_str().filter(|_| error) {
                    crate::log::note("mpv", &format!("couldn't play: {why}"));
                }
                // The old track's position mustn't land on the next one.
                position = None;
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
