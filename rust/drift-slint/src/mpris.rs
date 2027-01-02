//! MPRIS on the session bus, as `mpris.cpp` registers it for the C++ app:
//! `org.mpris.MediaPlayer2.drift` with the root and Player interfaces, so
//! media keys and Omarchy's bar drive the radio. Clients cache properties and
//! only hear of the changes announced here; the position isn't announced as
//! it ticks, only `Seeked` when it jumps.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc;

use drift_radio::engine::changed;
use drift_radio::net::cover_url;
use drift_radio::{Command, CommandSender, Snapshot};
use zbus::blocking::Connection;
use zbus::blocking::object_server::InterfaceRef;
use zbus::interface;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use crate::app::Others;

const PATH: &str = "/org/mpris/MediaPlayer2";
/// MPRIS counts microseconds.
const SECOND: i64 = 1_000_000;

/// Brings up Drift's window.
pub type Raise = Box<dyn Fn() + Send + Sync>;

struct Root {
    /// None in a terminal, which Drift can't bring up.
    raise: Option<Raise>,
    quit: Box<dyn Fn() + Send + Sync>,
}

#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {
        if let Some(raise) = &self.raise {
            raise();
        }
    }

    fn quit(&self) {
        (self.quit)();
    }

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        self.raise.is_some()
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &str {
        "Drift"
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        "drift"
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player {
    engine: CommandSender,
}

impl Player {
    fn view(&self) -> Arc<Snapshot> {
        self.engine.snapshot()
    }
}

/// Object paths allow only letters, digits and "_"; YouTube ids also use "-".
fn track_id(view: &Snapshot) -> OwnedObjectPath {
    let path = if view.current.id.is_empty() {
        "/org/mpris/MediaPlayer2/TrackList/NoTrack".to_owned()
    } else {
        let id: String = view.current.id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        format!("/org/drift/track/{id}")
    };
    ObjectPath::try_from(path).map_or_else(|_| OwnedObjectPath::default(), OwnedObjectPath::from)
}

fn owned(value: Value<'_>) -> OwnedValue {
    value.try_to_owned().unwrap_or_else(|_| OwnedValue::from(0u8))
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        self.engine.send(Command::Next);
    }

    fn previous(&self) {
        self.engine.send(Command::Previous);
    }

    fn pause(&self) {
        self.engine.send(Command::Pause);
    }

    fn play_pause(&self) {
        self.engine.send(Command::TogglePause);
    }

    fn play(&self) {
        self.engine.send(Command::Play);
    }

    fn seek(&self, offset: i64) {
        self.engine.send(Command::Seek(offset / SECOND));
    }

    fn set_position(&self, track: ObjectPath<'_>, position: i64) {
        if track.as_str() == track_id(&self.view()).as_str() {
            self.engine.send(Command::SeekTo(position / SECOND));
        }
    }

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        let view = self.view();
        if view.current.id.is_empty() {
            "Stopped"
        } else if view.playing {
            "Playing"
        } else {
            "Paused"
        }
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let view = self.view();
        let mut map = HashMap::new();
        map.insert("mpris:trackid".to_owned(), owned(Value::from(track_id(&view))));
        if view.current.id.is_empty() {
            return map;
        }
        let track = &view.current;
        map.insert("xesam:title".to_owned(), owned(Value::from(track.title.as_str())));
        map.insert("xesam:artist".to_owned(), owned(Value::from(vec![track.artist.as_str()])));
        map.insert("mpris:artUrl".to_owned(), owned(Value::from(cover_url(&track.id))));
        if view.duration > 0 {
            map.insert("mpris:length".to_owned(), owned(Value::from(view.duration * SECOND)));
        }
        map
    }

    /// "Track" while the track repeats; the radio never ends, so there is no "Playlist".
    #[zbus(property)]
    fn loop_status(&self) -> &str {
        if self.view().repeat { "Track" } else { "None" }
    }

    #[zbus(property)]
    fn set_loop_status(&self, status: &str) {
        self.engine.send(Command::SetRepeat(status == "Track"));
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.view().volume as f64 / 100.0
    }

    #[zbus(property)]
    fn set_volume(&self, volume: f64) {
        self.engine.send(Command::SetVolume((volume * 100.0).round() as i64));
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.view().position * SECOND
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        !self.view().current.id.is_empty()
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.view().has_previous
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        !self.view().current.id.is_empty()
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        !self.view().current.id.is_empty()
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }

    #[zbus(signal)]
    async fn seeked(emitter: &zbus::object_server::SignalEmitter<'_>, position: i64) -> zbus::Result<()>;
}

/// Registers Drift on the session bus; `raise` shows the window, if there is one, `quit` ends Drift.
/// Without a session bus there is nothing to register with, and nothing happens.
pub fn start(engine: CommandSender, others: &Others, raise: Option<Raise>, quit: impl Fn() + Send + Sync + 'static) {
    let windowed = raise.is_some();
    let connection = (|| -> zbus::Result<Connection> {
        let connection = Connection::session()?;
        connection.object_server().at(PATH, Root { raise, quit: Box::new(quit) })?;
        connection.object_server().at(PATH, Player { engine })?;
        connection.request_name("org.mpris.MediaPlayer2.drift")?;
        Ok(connection)
    })();
    let connection = match connection {
        Ok(connection) => connection,
        Err(e) => {
            // Without a window the screen Drift draws is where this would be printed.
            if windowed {
                crate::complain(&format!("couldn't register on the session bus: {e}"));
            }
            drift_radio::log::note("mpris", &format!("couldn't register on the session bus: {e}"));
            return;
        }
    };
    let Ok(player) = connection.object_server().interface::<_, Player>(PATH) else { return };
    // Announced from a thread of its own, so the engine never waits on the bus.
    let (send, receive) = mpsc::channel::<Arc<Snapshot>>();
    let _ = std::thread::Builder::new().name("mpris".into()).spawn(move || {
        let _connection = connection;
        let mut last = 0;
        for view in receive {
            announce(&player, &view, &mut last);
        }
    });
    others.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Arc::new(move |view: &Arc<Snapshot>| {
        let _ = send.send(Arc::clone(view));
    }));
}

fn announce(player: &InterfaceRef<Player>, view: &Snapshot, last: &mut i64) {
    let emitter = player.signal_emitter();
    let iface = player.get();
    zbus::block_on(async {
        if view.changed(changed::CURRENT) {
            let _ = iface.metadata_changed(emitter).await;
            let _ = iface.playback_status_changed(emitter).await;
            let _ = iface.can_go_next_changed(emitter).await;
            let _ = iface.can_go_previous_changed(emitter).await;
            let _ = iface.can_pause_changed(emitter).await;
            let _ = iface.can_seek_changed(emitter).await;
        } else {
            if view.changed(changed::DURATION) {
                let _ = iface.metadata_changed(emitter).await;
            }
            if view.changed(changed::PLAYING) {
                let _ = iface.playback_status_changed(emitter).await;
            }
        }
        if view.changed(changed::VOLUME) {
            let _ = iface.volume_changed(emitter).await;
        }
        if view.changed(changed::REPEAT) {
            let _ = iface.loop_status_changed(emitter).await;
        }
        // Clients extrapolate the position, and only need telling when it jumps, which is a seek.
        if view.changed(changed::POSITION) {
            if (view.position - *last).abs() > 1 {
                let _ = Player::seeked(emitter, view.position * SECOND).await;
            }
            *last = view.position;
        }
    });
}
