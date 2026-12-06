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
    /// mpv can't be started or went away.
    Gone(String),
}

/// The running mpv. Dropping it ends the process.
pub struct Mpv {
    child: Child,
    commands: Sender<Value>,
    #[cfg(unix)]
    socket: PathBuf,
}

const POLL: Duration = Duration::from_millis(250);

impl Mpv {
    /// Starts mpv and connects to it on a thread that calls `events` for each event.
    pub fn start(events: impl Fn(Event) + Send + 'static) -> Result<Self, String> {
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
        let child = tools::command(&tools::find("mpv"))
            .args(&args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "mpv isn't installed".to_owned())?;
        let (commands, receive) = mpsc::channel::<Value>();
        let path = socket.clone();
        thread::Builder::new()
            .name("mpv-ipc".into())
            .spawn(move || {
                let reason = match connect(&path) {
                    Some(stream) => run(stream, &receive, &events),
                    None => "couldn't connect to mpv".into(),
                };
                events(Event::Gone(reason));
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            child,
            commands,
            #[cfg(unix)]
            socket,
        })
    }

    /// Sends an IPC command, e.g. `["loadfile", url, "replace"]`.
    pub fn command(&self, args: Value) {
        let _ = self.commands.send(args);
    }

    /// Plays `url` from the start.
    pub fn load(&self, url: &str) {
        self.command(json!(["loadfile", url, "replace"]));
        self.command(json!(["set_property", "pause", false]));
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn socket_path() -> PathBuf {
    let name = format!("drift-proto-mpv-{}", std::process::id());
    if cfg!(windows) {
        PathBuf::from(format!(r"\\.\pipe\{name}"))
    } else {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        dir.join(format!("{name}.sock"))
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
                    Some("duration") => events(Event::Duration(data.as_f64().unwrap_or(0.0))),
                    Some("pause") => events(Event::Paused(data.as_bool().unwrap_or(false))),
                    Some("volume") => events(Event::Volume(data.as_f64().unwrap_or(100.0))),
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
                // The old track's position mustn't land on the next one.
                position = None;
                events(Event::Ended { error });
            }
            _ => {}
        }
    }
    if let Some(seconds) = position {
        events(Event::Position(seconds));
    }
    Ok(())
}
