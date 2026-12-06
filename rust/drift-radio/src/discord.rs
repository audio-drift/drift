//! The playing track on the user's Discord profile ("Listening to Drift"),
//! over the local IPC socket Discord's client listens on, as `discord.cpp`
//! does for the C++ app. Clients that serve the same socket, Yapfast among
//! them, are spoken to the same way. Discord is looked for when a track
//! starts or resumes, and again every 30 seconds while one plays and it
//! isn't found; it draws the progress bar itself from the start and end
//! times, so a track costs one message. Changes are collected for a second
//! into one, as Discord drops updates past 5 in 20 seconds.
//!
//! It runs on a thread of its own that hears every snapshot. A message
//! there is a frame: an 8-byte little-endian opcode and length, then JSON.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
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

/// How long Discord may take to answer before the connection is given up.
/// Yapfast asks Discord's API before it answers the handshake, and again
/// for the cover before it answers an activity, waiting up to 15 seconds each.
const TIMEOUT: Duration = Duration::from_secs(20);

/// How often Discord is looked for again while a track plays and it isn't there.
const RETRY: Duration = Duration::from_secs(30);

/// A connection to Discord: a Unix socket, or a named pipe on Windows.
struct Connection(Box<dyn ReadWrite>);

trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

/// Discord's named pipe, read with a time limit as `QLocalSocket` never blocks.
/// The handle is synchronous, so a read can't run beside a write: one thread
/// does both in turn, and a read waits only for bytes that have arrived.
#[cfg(windows)]
struct Pipe(std::fs::File);

#[cfg(windows)]
impl Pipe {
    fn open(path: &Path) -> std::io::Result<Self> {
        // ERROR_PIPE_BUSY: every instance is taken for the moment; QLocalSocket waits for one too.
        const BUSY: i32 = 231;
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match std::fs::OpenOptions::new().read(true).write(true).open(path) {
                Ok(file) => return Ok(Self(file)),
                Err(e) if e.raw_os_error() == Some(BUSY) && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Bytes waiting in the pipe.
    #[allow(unsafe_code)]
    fn available(&self) -> std::io::Result<usize> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Pipes::PeekNamedPipe;
        let mut available = 0u32;
        // SAFETY: the handle is the pipe this File owns and keeps open; with no buffer
        // PeekNamedPipe only writes the count, into a local that outlives the call.
        let ok = unsafe {
            PeekNamedPipe(
                self.0.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &raw mut available,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(available as usize) }
    }
}

#[cfg(windows)]
impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let available = self.available()?;
            if available > 0 {
                let n = available.min(buf.len());
                return self.0.read(&mut buf[..n]);
            }
            if Instant::now() >= deadline {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

#[cfg(windows)]
impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Connection {
    fn over(stream: impl ReadWrite + 'static) -> Self {
        Self(Box::new(stream))
    }

    fn open(path: &Path) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            let stream = std::os::unix::net::UnixStream::connect(path)?;
            // Discord answers at once; a hung client mustn't hang this thread for good.
            stream.set_read_timeout(Some(TIMEOUT))?;
            Ok(Self::over(stream))
        }
        #[cfg(windows)]
        {
            Ok(Self::over(Pipe::open(path)?))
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

    /// Reads up to the message `done` accepts, answering pings on the way; a close
    /// is an error that carries Discord's reason ("Invalid Client ID").
    fn until(&mut self, done: impl Fn(&Value) -> bool) -> std::io::Result<Value> {
        loop {
            match self.receive()? {
                (PING, message) => self.send(PONG, &message)?,
                (CLOSE, message) => {
                    let reason = format!("closed by Discord: {} {}", message["code"], message["message"]);
                    return Err(std::io::Error::new(std::io::ErrorKind::ConnectionAborted, reason));
                }
                (FRAME, message) if done(&message) => return Ok(message),
                _ => {}
            }
        }
    }

    /// Says hello; ready once Discord answers READY, which it returns.
    fn hello(&mut self) -> std::io::Result<Value> {
        self.send(HANDSHAKE, &json!({"v": 1, "client_id": CLIENT_ID}))?;
        self.until(|message| message["evt"] == "READY")
    }

    /// Connects to Discord at the first of `paths` that answers, or says why none did.
    fn find(paths: &[PathBuf]) -> Result<Self, String> {
        let mut failures = Vec::new();
        for path in paths {
            let mut connection = match Self::open(path) {
                Ok(connection) => connection,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    failures.push(format!("{}: couldn't connect: {e}", path.display()));
                    continue;
                }
            };
            match connection.hello() {
                Ok(ready) => {
                    let user = &ready["data"]["user"];
                    let name = user["global_name"].as_str().or_else(|| user["username"].as_str()).unwrap_or("?");
                    log(&format!("{}: connected, signed in as {name}", path.display()));
                    return Ok(connection);
                }
                // Yapfast hangs up here while it's offline, or with game activity sharing off.
                Err(e) => failures.push(format!("{}: no handshake: {e}", path.display())),
            }
        }
        if failures.is_empty() {
            failures.push("Discord isn't running: no discord-ipc socket".into());
        }
        Err(failures.join("\n"))
    }

    /// Shows `activity` as [`set_activity`](Self::set_activity) does, but if
    /// Discord refuses it, tries once more without the cover: Yapfast refuses
    /// the whole activity when Discord's media proxy won't take the image.
    fn show(&mut self, activity: Value, nonce: &str) -> std::io::Result<Value> {
        let mut bare = activity.clone();
        let had_cover = bare.as_object_mut().is_some_and(|object| object.remove("assets").is_some());
        let reply = self.set_activity(activity, nonce)?;
        if reply["evt"] != "ERROR" || !had_cover {
            return Ok(reply);
        }
        log(&format!("Discord refused the activity with its cover ({}), trying without", reply["data"]["message"]));
        self.set_activity(bare, &format!("{nonce}-bare"))
    }

    /// Shows `activity`, or clears it if null; returns Discord's reply.
    fn set_activity(&mut self, activity: Value, nonce: &str) -> std::io::Result<Value> {
        let message = json!({
            "cmd": "SET_ACTIVITY",
            "args": {"pid": std::process::id(), "activity": activity},
            "nonce": nonce,
        });
        self.send(FRAME, &message)?;
        self.until(|reply| reply["nonce"] == nonce)
    }
}

/// Notes what happened with Discord in `discord.log` beside the settings, as a
/// window app on Windows has no console; started afresh on each run.
fn log(line: &str) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if cfg!(test) {
        return;
    }
    let Some(dir) = settings::config_dir() else { return };
    let path = dir.join("discord.log");
    let fresh =
        !STARTED.swap(true, Ordering::Relaxed) || std::fs::metadata(&path).is_ok_and(|meta| meta.len() > 64 * 1024);
    let _ = std::fs::create_dir_all(&dir);
    let file = std::fs::OpenOptions::new().create(true).write(true).append(!fresh).truncate(fresh).open(&path);
    if let Ok(mut file) = file {
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (h, m, s) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
        let _ = writeln!(file, "{h:02}:{m:02}:{s:02} UTC  {line}");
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
                        if presence.update(enabled) {
                            due = Some(Instant::now() + RETRY);
                        }
                    }
                    Some(Message::Snapshot(view)) => {
                        if presence.heard(&view) && due.is_none() {
                            due = Some(Instant::now() + Duration::from_secs(1));
                        }
                    }
                    Some(Message::Enabled) => {
                        if presence.update(enabled) && due.is_none() {
                            due = Some(Instant::now() + RETRY);
                        }
                    }
                    Some(Message::Quit) => {
                        let _ = presence.update(false);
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
    /// Discord took an activity on this connection; logged once.
    confirmed: bool,
    /// Why Discord wasn't found last time, so a retry that fails the same way isn't logged again.
    missing: String,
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

    /// Tells Discord what plays; true if it wasn't reached and should be looked for again.
    #[must_use]
    fn update(&mut self, enabled: bool) -> bool {
        let view = Arc::clone(&self.view);
        let show = enabled && view.playing;
        if self.connection.is_none() {
            // Only a track to show is worth looking for Discord.
            if !show {
                return false;
            }
            self.shown = None;
            self.confirmed = false;
            match Connection::find(&socket_paths()) {
                Ok(connection) => {
                    self.connection = Some(connection);
                    self.missing.clear();
                }
                Err(why) => {
                    if why != self.missing {
                        log(&why);
                        self.missing = why;
                    }
                    return true;
                }
            }
        }
        let Some(connection) = self.connection.as_mut() else { return false };
        if !show && self.shown.is_none() {
            return false;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let activity = if show {
            let track = &view.current;
            activity(&track.id, &track.title, &track.artist, view.position, view.duration, now)
        } else {
            Value::Null
        };
        let nonce = format!("{now:x}-{}", std::process::id());
        match connection.show(activity, &nonce) {
            Ok(reply) if reply["evt"] == "ERROR" => {
                log(&format!("Discord refused the activity: {} {}", reply["data"]["code"], reply["data"]["message"]));
            }
            Ok(_) => {
                if !self.confirmed && show {
                    self.confirmed = true;
                    log(&format!("showing \"{}\"", view.current.title));
                }
            }
            Err(e) => {
                log(&format!("lost Discord: {e}"));
                self.connection = None;
                self.shown = None;
                return show;
            }
        }
        self.shown = show.then(|| (view.position, Instant::now()));
        false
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

    /// Drift's end and a fake Discord's, joined.
    #[cfg(unix)]
    fn pair(timeout: Duration) -> (Connection, Connection) {
        let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        client.set_read_timeout(Some(timeout)).unwrap();
        server.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        (Connection::over(client), Connection::over(server))
    }

    #[cfg(unix)]
    #[test]
    fn shows_and_clears_the_track_as_discord_answers() {
        let (mut drift, mut discord) = pair(Duration::from_secs(5));
        let server = thread::spawn(move || {
            let (opcode, hello) = discord.receive().unwrap();
            assert_eq!((opcode, hello["client_id"].as_str()), (HANDSHAKE, Some(CLIENT_ID)));
            let ready = json!({"cmd": "DISPATCH", "evt": "READY", "data": {"user": {"username": "u"}}});
            discord.send(FRAME, &ready).unwrap();
            let mut activities = Vec::new();
            for _ in 0..2 {
                let (opcode, set) = discord.receive().unwrap();
                assert_eq!((opcode, &set["cmd"]), (FRAME, &json!("SET_ACTIVITY")));
                // A ping on the way is answered with a pong.
                discord.send(PING, &json!({"p": 1})).unwrap();
                assert_eq!(discord.receive().unwrap(), (PONG, json!({"p": 1})));
                discord.send(FRAME, &json!({"cmd": "SET_ACTIVITY", "evt": null, "nonce": set["nonce"]})).unwrap();
                activities.push(set["args"]["activity"].clone());
            }
            activities
        });
        assert_eq!(drift.hello().unwrap()["data"]["user"]["username"], "u");
        drift.set_activity(activity("pRpeEdMmmQ0", "Song", "Artist", 0, 100, 0), "a").unwrap();
        drift.set_activity(Value::Null, "b").unwrap();
        let activities = server.join().unwrap();
        assert_eq!(activities[0]["details"], "Song");
        assert_eq!(activities[0]["timestamps"]["end"], 100_000);
        assert!(activities[1].is_null());
    }

    #[cfg(unix)]
    #[test]
    fn a_close_says_why() {
        let (mut drift, mut discord) = pair(Duration::from_secs(5));
        let server = thread::spawn(move || {
            discord.receive().unwrap();
            discord.send(CLOSE, &json!({"code": 4000, "message": "Invalid Client ID"})).unwrap();
        });
        let error = drift.hello().unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("Invalid Client ID"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_silent_discord_is_given_up() {
        let (mut drift, discord) = pair(Duration::from_millis(100));
        let started = Instant::now();
        assert!(drift.hello().is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(discord);
    }

    /// A Discord that, like Yapfast without the media proxy, refuses every
    /// activity with a cover, and the bare ones too if `refuse_bare`; returns what it was sent.
    #[cfg(unix)]
    fn refusing(mut discord: Connection, refuse_bare: bool) -> thread::JoinHandle<Vec<Value>> {
        thread::spawn(move || {
            let mut sent = Vec::new();
            while let Ok((FRAME, set)) = discord.receive() {
                let activity = set["args"]["activity"].clone();
                let refuse = activity.get("assets").is_some() || refuse_bare;
                let reply = if refuse {
                    json!({"cmd": "SET_ACTIVITY", "evt": "ERROR", "nonce": set["nonce"],
                        "data": {"code": 4000, "message": "Discord didn't take the image's address"}})
                } else {
                    json!({"cmd": "SET_ACTIVITY", "evt": null, "nonce": set["nonce"], "data": activity})
                };
                discord.send(FRAME, &reply).unwrap();
                sent.push(activity);
            }
            sent
        })
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_cover_is_left_out() {
        let (mut drift, discord) = pair(Duration::from_secs(5));
        let server = refusing(discord, false);
        let reply = drift.show(activity("pRpeEdMmmQ0", "Song", "Artist", 0, 100, 0), "a").unwrap();
        assert!(reply["evt"].is_null(), "{reply}");
        drop(drift);
        let sent = server.join().unwrap();
        assert_eq!(sent.len(), 2);
        assert!(sent[1].get("assets").is_none());
        assert_eq!(sent[1]["details"], "Song");
        assert_eq!(sent[1]["buttons"], sent[0]["buttons"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_activity_is_tried_once_more_at_most() {
        let (mut drift, discord) = pair(Duration::from_secs(5));
        let server = refusing(discord, true);
        assert_eq!(drift.show(activity("x", "Song", "", 0, 0, 0), "a").unwrap()["evt"], "ERROR");
        drop(drift);
        assert_eq!(server.join().unwrap().len(), 2);
    }
}
