//! The playing track on the user's Discord profile ("Listening to Drift"),
//! over the local IPC socket Discord's client listens on, as `discord.cpp`
//! does for the C++ app. Nothing here polls: Discord is looked for when a
//! track starts or resumes, and it draws the progress bar itself from the
//! start and end times, so a track costs one message. Changes are collected
//! for a second into one, as Discord drops updates past 5 in 20 seconds.
//!
//! It runs on a thread of its own that hears every snapshot. A message
//! there is a frame: an 8-byte little-endian opcode and length, then JSON.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::engine::{Snapshot, changed};
use crate::settings;

/// Drift's application in Discord's developer portal; its name is what
/// "Listening to …" shows. The id is public.
const CLIENT_ID: &str = "1569436736373657762";

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// One message on Discord's socket.
pub fn frame(opcode: u32, payload: &Value) -> Vec<u8> {
    let json = payload.to_string();
    let mut bytes = Vec::with_capacity(8 + json.len());
    bytes.extend_from_slice(&opcode.to_le_bytes());
    bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(json.as_bytes());
    bytes
}

/// Discord refuses an activity whose text is under 2 or over 128 characters.
fn text(value: &str) -> String {
    let mut text: String = value.chars().take(128).collect();
    while text.chars().count() < 2 {
        text.push('\u{200B}');
    }
    text
}

/// What Discord shows for a track `position` seconds in, `now` in milliseconds since 1970.
pub fn activity(id: &str, title: &str, artist: &str, position: i64, duration: i64, now: i64) -> Value {
    let mut activity = json!({
        "type": 2, // Listening
        "status_display_type": 2, // the member list names the song rather than "Drift"
        "details": text(title),
        "assets": {"large_image": format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")},
        // Discord takes two buttons at most, and only web links: the first is docs/index.html,
        // which passes the track on to the viewer's own Drift as drift://play/<id>.
        "buttons": [
            {"label": "Listen in Drift", "url": format!("https://audio-drift.github.io/drift/?v={id}")},
            {"label": "Listen on YouTube Music", "url": format!("https://music.youtube.com/watch?v={id}")},
        ],
    });
    if !artist.is_empty() {
        activity["state"] = json!(text(artist));
    }
    if duration > 0 {
        let start = now - position * 1000;
        activity["timestamps"] = json!({"start": start, "end": start + duration * 1000});
    }
    activity
}

/// Where Discord's client listens: its named pipes on Windows, its sockets
/// in the runtime folder elsewhere, Flatpak's and Snap's included.
pub fn socket_paths() -> Vec<PathBuf> {
    if cfg!(windows) {
        return (0..10).map(|i| PathBuf::from(format!(r"\\.\pipe\discord-ipc-{i}"))).collect();
    }
    let base = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| std::env::var_os(name).filter(|v| !v.is_empty()))
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let mut paths = Vec::new();
    for folder in ["", "app/com.discordapp.Discord", "snap.discord"] {
        for i in 0..10 {
            let path = base.join(folder).join(format!("discord-ipc-{i}"));
            if path.exists() {
                paths.push(path);
            }
        }
    }
    paths
}

/// A connection to Discord: a Unix socket, or a named pipe opened as a file.
struct Connection(Box<dyn ReadWrite>);

trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

impl Connection {
    fn open(path: &PathBuf) -> Option<Self> {
        #[cfg(unix)]
        {
            let stream = std::os::unix::net::UnixStream::connect(path).ok()?;
            // Discord answers at once; a hung client mustn't hang this thread for good.
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            Some(Self(Box::new(stream)))
        }
        #[cfg(not(unix))]
        {
            let file = std::fs::OpenOptions::new().read(true).write(true).open(path).ok()?;
            Some(Self(Box::new(file)))
        }
    }

    fn send(&mut self, opcode: u32, payload: &Value) -> std::io::Result<()> {
        self.0.write_all(&frame(opcode, payload))?;
        self.0.flush()
    }

    fn receive(&mut self) -> std::io::Result<(u32, Value)> {
        let mut header = [0u8; 8];
        self.0.read_exact(&mut header)?;
        let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        if length > 1 << 20 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let mut body = vec![0; length];
        self.0.read_exact(&mut body)?;
        Ok((opcode, serde_json::from_slice(&body).unwrap_or(Value::Null)))
    }

    /// Reads up to the message `done` accepts, answering pings on the way; a close is an error.
    fn until(&mut self, done: impl Fn(&Value) -> bool) -> std::io::Result<()> {
        loop {
            match self.receive()? {
                (PING, message) => self.send(PONG, &message)?,
                (CLOSE, _) => return Err(std::io::ErrorKind::ConnectionAborted.into()),
                (FRAME, message) if done(&message) => return Ok(()),
                _ => {}
            }
        }
    }

    /// Connects and says hello; ready once Discord answers READY. An unknown client id is a close.
    fn handshake(path: &PathBuf) -> Option<Self> {
        let mut connection = Self::open(path)?;
        connection.send(HANDSHAKE, &json!({"v": 1, "client_id": CLIENT_ID})).ok()?;
        connection.until(|message| message["evt"] == "READY").ok()?;
        Some(connection)
    }
}

enum Message {
    Snapshot(Arc<Snapshot>),
    Enabled,
    Quit,
}

/// Rich Presence, on and off with D.
#[derive(Clone)]
pub struct Discord {
    enabled: Arc<AtomicBool>,
    send: Sender<Message>,
    settings: settings::Shared,
}

impl Discord {
    /// Starts the thread; it shows nothing until a track plays.
    pub fn start(settings: settings::Shared) -> Self {
        let enabled = Arc::new(AtomicBool::new(settings.lock().bool("discord", true)));
        let (send, receive) = mpsc::channel();
        let state = Arc::clone(&enabled);
        let _ = thread::Builder::new().name("discord".into()).spawn(move || {
            let mut presence = Presence::default();
            let mut due: Option<Instant> = None;
            loop {
                let message = match due {
                    Some(at) => match receive.recv_timeout(at.saturating_duration_since(Instant::now())) {
                        Ok(message) => Some(message),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    },
                    None => match receive.recv() {
                        Ok(message) => Some(message),
                        Err(_) => return,
                    },
                };
                let enabled = state.load(Ordering::Relaxed);
                match message {
                    None => {
                        due = None;
                        presence.update(enabled);
                    }
                    Some(Message::Snapshot(view)) => {
                        if presence.heard(&view) && due.is_none() {
                            due = Some(Instant::now() + Duration::from_secs(1));
                        }
                    }
                    Some(Message::Enabled) => presence.update(enabled),
                    Some(Message::Quit) => {
                        presence.update(false);
                        return;
                    }
                }
            }
        });
        Self { enabled, send, settings }
    }

    /// Shows the track on Discord, or stops.
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Turns it on or off, and remembers.
    pub fn set_enabled(&self, enabled: bool) {
        if self.enabled.swap(enabled, Ordering::Relaxed) != enabled {
            self.settings.lock().set("discord", enabled);
            let _ = self.send.send(Message::Enabled);
        }
    }

    /// Hears a snapshot of the engine; call it for each.
    pub fn notify(&self, view: &Arc<Snapshot>) {
        if view.changed(changed::CURRENT | changed::PLAYING | changed::DURATION | changed::POSITION) {
            let _ = self.send.send(Message::Snapshot(Arc::clone(view)));
        }
    }

    /// Clears the activity and ends the thread.
    pub fn stop(&self) {
        let _ = self.send.send(Message::Quit);
    }
}

/// The thread's side.
#[derive(Default)]
struct Presence {
    connection: Option<Connection>,
    view: Arc<Snapshot>,
    /// What Discord is extrapolating the progress bar from, to notice when playback left it.
    shown: Option<(i64, Instant)>,
}

impl Presence {
    /// Takes a snapshot in; true if Discord should hear of it.
    fn heard(&mut self, view: &Arc<Snapshot>) -> bool {
        self.view = Arc::clone(view);
        if view.changed(changed::CURRENT | changed::PLAYING | changed::DURATION) {
            return true;
        }
        // A seek, or a track that took a while to load, leaves Discord's progress bar wrong.
        self.shown.is_some_and(|(position, at)| (view.position - (position + at.elapsed().as_secs() as i64)).abs() > 2)
    }

    fn update(&mut self, enabled: bool) {
        let view = Arc::clone(&self.view);
        let show = enabled && view.playing;
        if self.connection.is_none() {
            // Only a track to show is worth looking for Discord.
            if !show {
                return;
            }
            self.connection = socket_paths().iter().find_map(Connection::handshake);
            self.shown = None;
        }
        let Some(connection) = self.connection.as_mut() else { return };
        if !show && self.shown.is_none() {
            return;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let activity = if show {
            let track = &view.current;
            activity(&track.id, &track.title, &track.artist, view.position, view.duration, now)
        } else {
            Value::Null
        };
        let nonce = format!("{now:x}-{}", std::process::id());
        let message = json!({
            "cmd": "SET_ACTIVITY",
            "args": {"pid": std::process::id(), "activity": activity},
            "nonce": nonce,
        });
        let sent = connection.send(FRAME, &message).and_then(|()| connection.until(|reply| reply["nonce"] == nonce));
        if sent.is_err() {
            self.connection = None;
            self.shown = None;
            return;
        }
        self.shown = show.then(|| (view.position, Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_carry_opcode_and_length() {
        let bytes = frame(1, &json!({"a": 1}));
        assert_eq!(&bytes[..8], &[1, 0, 0, 0, 7, 0, 0, 0]);
        assert_eq!(&bytes[8..], br#"{"a":1}"#);
    }

    #[test]
    fn activity_shows_the_track_and_its_progress() {
        let activity = activity("pRpeEdMmmQ0", "W", "Shakira", 30, 200, 1_000_000);
        assert_eq!(activity["details"], "W\u{200B}");
        assert_eq!(activity["state"], "Shakira");
        assert_eq!(activity["timestamps"]["start"], 970_000);
        assert_eq!(activity["timestamps"]["end"], 1_170_000);
        assert_eq!(activity["buttons"][0]["url"], "https://audio-drift.github.io/drift/?v=pRpeEdMmmQ0");
        let unknown = super::activity("x", &"t".repeat(200), "", 0, 0, 0);
        assert_eq!(unknown["details"].as_str().unwrap().chars().count(), 128);
        assert!(unknown.get("state").is_none() && unknown.get("timestamps").is_none());
    }
}
