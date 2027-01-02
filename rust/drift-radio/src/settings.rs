//! What Drift remembers between runs, as `QSettings` keeps it for the C++
//! app: the playlist, the volume, the dislikes, the last track. Kept as one
//! JSON object in the user's config folder (`drift/settings.json`), written
//! whole on every change, by a temporary file and a rename.
//!
//! The first run reads what the Qt app saved, so a user keeps their
//! dislikes and last track: its INI file on Linux, the registry on Windows,
//! its preferences domain on macOS.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Map, Value};

use crate::log;

/// The settings, shared by the threads that read and write them.
#[derive(Clone)]
pub struct Shared(Arc<Mutex<Settings>>);

impl Shared {
    /// Wraps `settings` for sharing.
    pub fn new(settings: Settings) -> Self {
        Self(Arc::new(Mutex::new(settings)))
    }

    /// Locks them for a read or a change.
    pub fn lock(&self) -> MutexGuard<'_, Settings> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Keys and values, as `QSettings` names them ("volume", "last/track").
#[derive(Debug, Default)]
pub struct Settings {
    path: Option<PathBuf>,
    values: BTreeMap<String, Value>,
}

/// The folder Drift keeps its settings in: `~/.config/drift` on Linux,
/// `%APPDATA%\drift` on Windows, `~/Library/Application Support/drift` on macOS.
pub fn config_dir() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().map(|home| home.join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| home().map(|h| h.join(".config")))
    };
    base.map(|base| base.join("drift"))
}

impl Settings {
    /// The user's settings; on the first run, what the Qt app saved.
    pub fn open() -> Self {
        let Some(dir) = config_dir() else { return Self::default() };
        let path = dir.join("settings.json");
        // Asked before they are read, as that may set a broken file aside.
        let first_run = matches!(path.try_exists(), Ok(false));
        let mut settings = Self::at(&path);
        if first_run {
            settings.values = import_qt(&dir);
            settings.save();
        }
        settings
    }

    /// Settings kept in this file, empty if it doesn't exist yet. One that
    /// can't be parsed is set aside as `settings.json.broken`, not written over.
    pub fn at(path: &Path) -> Self {
        let values = match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Map<String, Value>>(&bytes) {
                Ok(map) => map.into_iter().collect(),
                Err(e) => {
                    let line = format!("settings.json is broken, starting afresh; kept as settings.json.broken: {e}");
                    log::note("settings", &line);
                    if let Err(e) = std::fs::rename(path, path.with_extension("json.broken")) {
                        return Self::unsaved(&e);
                    }
                    BTreeMap::new()
                }
            },
            Err(e) if e.kind() == ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Self::unsaved(&e),
        };
        Self { path: Some(path.to_owned()), values }
    }

    /// Settings that are never saved, for tests.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The file is there but out of reach: this run's settings must not replace it.
    fn unsaved(error: &std::io::Error) -> Self {
        log::note("settings", &format!("can't open settings.json, so settings won't be saved: {error}"));
        Self::default()
    }

    /// True if the key is set.
    pub fn contains(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    /// A string; empty if unset.
    pub fn string(&self, key: &str) -> String {
        match self.values.get(key) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        }
    }

    /// A flag, `default` if unset.
    pub fn bool(&self, key: &str, default: bool) -> bool {
        match self.values.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s == "true",
            Some(Value::Number(n)) => n.as_i64().is_some_and(|n| n != 0),
            _ => default,
        }
    }

    /// A whole number, `default` if unset.
    pub fn int(&self, key: &str, default: i64) -> i64 {
        match self.values.get(key) {
            Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(default),
            Some(Value::String(s)) => s.trim().parse().unwrap_or(default),
            _ => default,
        }
    }

    /// A list of strings; a single string reads as a list of one, as `toStringList` does.
    pub fn strings(&self, key: &str) -> Vec<String> {
        match self.values.get(key) {
            Some(Value::Array(items)) => items.iter().map(|v| v.as_str().unwrap_or_default().to_owned()).collect(),
            Some(Value::String(s)) => vec![s.clone()],
            _ => Vec::new(),
        }
    }

    /// Sets a value and saves.
    pub fn set(&mut self, key: &str, value: impl Into<Value>) {
        self.values.insert(key.to_owned(), value.into());
        self.save();
    }

    /// Removes a key, or every key under `key/` too, as `QSettings::remove` does, and saves.
    pub fn remove(&mut self, key: &str) {
        self.forget(key);
        self.save();
    }

    /// Sets and removes several values, and saves once: a skip changes five, and each save writes the whole file.
    pub fn update(&mut self, set: Vec<(&str, Value)>, remove: &[&str]) {
        for (key, value) in set {
            self.values.insert(key.to_owned(), value);
        }
        for key in remove {
            self.forget(key);
        }
        self.save();
    }

    fn forget(&mut self, key: &str) {
        let prefix = format!("{key}/");
        self.values.retain(|k, _| k != key && !k.starts_with(&prefix));
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let json = serde_json::to_vec_pretty(&self.values).map_err(Into::into);
        if let Err(e) = json.and_then(|json| write_whole(path, &json)) {
            log::note("settings", &format!("couldn't save settings.json: {e}"));
        }
    }
}

/// Writes a file by a temporary one and a rename, so a crash midway leaves the old one whole.
pub(crate) fn write_whole(path: &Path, json: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("json.new");
    let mut file = File::create(&temporary)?;
    file.write_all(json)?;
    // On the disk before the rename is, or a power cut could leave an empty file under the real name.
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)
}

/// The keys the Qt app saved and how to read them; `update/` is left out, as
/// its installer path belongs to the Qt app.
const QT_KEYS: &[(&str, Kind)] = &[
    ("playlistUrl", Kind::String),
    ("volume", Kind::Int),
    ("normalize", Kind::Bool),
    ("discord", Kind::Bool),
    ("disliked", Kind::List),
    ("last/track", Kind::List),
    ("last/fromPlaylist", Kind::Bool),
    ("last/chain", Kind::Bool),
    ("last/genre", Kind::List),
    ("last/position", Kind::Int),
];

#[derive(Clone, Copy)]
enum Kind {
    String,
    Int,
    Bool,
    List,
}

fn typed(kind: Kind, raw: Vec<String>) -> Option<Value> {
    let first = raw.first().map_or("", String::as_str);
    Some(match kind {
        Kind::String => Value::String(raw.join(", ")),
        Kind::Int => Value::from(first.trim().parse::<i64>().ok()?),
        Kind::Bool => Value::Bool(first == "true"),
        Kind::List => Value::Array(raw.into_iter().map(Value::String).collect()),
    })
}

/// What the Qt app saved, in this app's keys.
fn import_qt(dir: &Path) -> BTreeMap<String, Value> {
    #[cfg(any(windows, target_os = "macos"))]
    let _ = dir;
    #[cfg(windows)]
    let raw = read_registry();
    #[cfg(target_os = "macos")]
    let raw = read_defaults();
    #[cfg(not(any(windows, target_os = "macos")))]
    let raw = std::fs::read_to_string(dir.join("drift.conf")).map(|text| parse_ini(&text)).unwrap_or_default();
    typed_all(&raw)
}

/// The Qt app's values as this app keeps them.
fn typed_all(raw: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, Value> {
    QT_KEYS.iter().filter_map(|&(key, kind)| Some((key.to_owned(), typed(kind, raw.get(key)?.clone())?))).collect()
}

/// `com.drift.drift`, the preferences domain `QSettings` makes of the Qt
/// app's organization and name, as JSON by way of `defaults` (which asks
/// cfprefsd, so nothing unsaved is missed) and `plutil`.
#[cfg(target_os = "macos")]
fn read_defaults() -> BTreeMap<String, Vec<String>> {
    std::process::Command::new("/bin/sh")
        .args(["-c", "defaults export com.drift.drift - | plutil -convert json -o - -"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| parse_defaults(&output.stdout))
        .unwrap_or_default()
}

/// Reads a macOS preferences domain as JSON: `QSettings` writes "last/track"
/// as "last.track", and keeps numbers, flags and lists as themselves.
pub fn parse_defaults(json: &[u8]) -> BTreeMap<String, Vec<String>> {
    let Ok(Value::Object(object)) = serde_json::from_slice::<Value>(json) else { return BTreeMap::new() };
    let text = |value: &Value| match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    };
    object
        .iter()
        .filter_map(|(key, value)| {
            let values = match value {
                Value::Array(items) => items.iter().filter_map(text).collect(),
                other => vec![text(other)?],
            };
            Some((key.replace('.', "/"), values))
        })
        .collect()
}

/// `HKEY_CURRENT_USER\Software\drift\drift`, where `QSettings` keeps them on Windows.
#[cfg(windows)]
fn read_registry() -> BTreeMap<String, Vec<String>> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, RegType};
    let mut found = BTreeMap::new();
    let Ok(root) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\drift\drift") else { return found };
    for &(key, _) in QT_KEYS {
        let (folder, name) = key.rsplit_once('/').unwrap_or(("", key));
        let Ok(parent) = root.open_subkey(folder) else { continue };
        let Ok(value) = parent.get_raw_value(name) else { continue };
        let values = match value.vtype {
            RegType::REG_DWORD => parent.get_value::<u32, _>(name).map(|n| vec![n.to_string()]).ok(),
            RegType::REG_QWORD => parent.get_value::<u64, _>(name).map(|n| vec![n.to_string()]).ok(),
            RegType::REG_MULTI_SZ => parent.get_value::<Vec<String>, _>(name).ok(),
            _ => parent.get_value::<String, _>(name).map(|s| vec![s]).ok(),
        };
        if let Some(values) = values {
            found.insert(key.to_owned(), values);
        }
    }
    found
}

/// Reads a `QSettings` INI file into "section/key" and the comma-separated
/// values Qt writes for lists; quoted values keep their commas.
pub fn parse_ini(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut values = BTreeMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = if name == "General" { String::new() } else { unescape_key(name) };
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = unescape_key(key.trim());
        let full = if section.is_empty() { key } else { format!("{section}/{key}") };
        values.insert(full, split_ini_list(value.trim()));
    }
    values
}

/// Qt writes "/" in a key as "\" and other characters as %XX.
fn unescape_key(key: &str) -> String {
    let mut out = Vec::new();
    let bytes = key.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => out.push(b'/'),
            b'%' if i + 2 < bytes.len() => {
                // No such slice if it would end inside a letter.
                if let Some(Ok(byte)) = key.get(i + 1..i + 3).map(|hex| u8::from_str_radix(hex, 16)) {
                    out.push(byte);
                    i += 2;
                } else {
                    out.push(b'%');
                }
            }
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// "a, \"b, c\", d" → ["a", "b, c", "d"]; "@Invalid()" (an empty list) → [].
fn split_ini_list(value: &str) -> Vec<String> {
    if value == "@Invalid()" {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut item = String::new();
    let mut quoted = false;
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                items.push(std::mem::take(&mut item).trim_end().to_owned());
                while chars.peek() == Some(&' ') {
                    chars.next();
                }
            }
            '\\' => match chars.next() {
                Some('n') => item.push('\n'),
                Some('t') => item.push('\t'),
                Some('r') => item.push('\r'),
                Some('x') => {
                    let hex: String = std::iter::from_fn(|| chars.next_if(char::is_ascii_hexdigit)).take(4).collect();
                    if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        item.push(c);
                    }
                }
                Some(other) => item.push(other),
                None => {}
            },
            c => item.push(c),
        }
    }
    items.push(item.trim_end().to_owned());
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_qt_app_saved_on_a_mac() {
        let json = br#"{"playlistUrl": "https://music.youtube.com/playlist?list=PLx", "volume": 65,
            "normalize": false, "disliked": ["aaaaaaaaaaa"], "last.track": ["a", "Song, A", "X"],
            "last.position": 42, "NSWindow Frame drift": "0 0 720 560"}"#;
        let values = typed_all(&parse_defaults(json));
        assert_eq!(values["volume"], 65);
        assert_eq!(values["normalize"], false);
        assert_eq!(values["disliked"], serde_json::json!(["aaaaaaaaaaa"]));
        assert_eq!(values["last/track"], serde_json::json!(["a", "Song, A", "X"]));
        assert_eq!(values["last/position"], 42);
        assert!(parse_defaults(b"").is_empty());
    }

    #[test]
    fn reads_what_the_qt_app_saved() {
        let ini = "[General]\nplaylistUrl=https://music.youtube.com/playlist?list=PLx\nvolume=65\nnormalize=false\n\
                   disliked=aaaaaaaaaaa, bbbbbbbbbbb\n\n[last]\ntrack=a, \"Song, A\", X\nchain=true\nposition=42\n\
                   genre=Chill, chill, , , \n";
        let raw = parse_ini(ini);
        assert_eq!(raw["last/track"], ["a", "Song, A", "X"]);
        assert_eq!(raw["last/genre"], ["Chill", "chill", "", "", ""]);
        let values = typed_all(&raw);
        assert_eq!(values["volume"], 65);
        assert_eq!(values["normalize"], false);
        assert_eq!(values["playlistUrl"], "https://music.youtube.com/playlist?list=PLx");
        assert_eq!(values["disliked"], serde_json::json!(["aaaaaaaaaaa", "bbbbbbbbbbb"]));
        assert_eq!(values["last/position"], 42);
    }

    #[test]
    fn a_percent_before_a_letter_of_two_bytes_is_kept() {
        let raw = parse_ini("[General]\n%aé=1\nvolume=65\n");
        assert_eq!(raw["%aé"], ["1"]);
        assert_eq!(raw["volume"], ["65"]);
    }

    #[test]
    fn an_empty_list_and_escapes() {
        assert!(split_ini_list("@Invalid()").is_empty());
        assert_eq!(split_ini_list(r#""a \"quoted\" one""#), ["a \"quoted\" one"]);
        assert_eq!(split_ini_list(r"caf\x00e9"), ["café"]);
        assert_eq!(unescape_key(r"last\track"), "last/track");
    }

    #[test]
    fn saves_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("drift-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        let mut settings = Settings::at(&path);
        settings.set("volume", 30);
        settings.set("last/track", vec!["a", "Song", "X"]);
        settings.set("last/chain", false);
        let again = Settings::at(&path);
        assert_eq!(again.int("volume", 80), 30);
        assert_eq!(again.strings("last/track"), ["a", "Song", "X"]);
        assert!(!again.bool("last/chain", true));
        let mut again = again;
        again.remove("last");
        assert!(!Settings::at(&path).contains("last/track"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_broken_file_is_set_aside() {
        let dir = std::env::temp_dir().join(format!("drift-settings-broken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("settings.json");
        let broken = br#"{"disliked": ["aaaaaaaaaaa"], "volume": 3"#;
        std::fs::write(&path, broken).expect("a file");
        let mut settings = Settings::at(&path);
        assert_eq!(settings.int("volume", 80), 80);
        settings.set("volume", 40);
        assert_eq!(std::fs::read(dir.join("settings.json.broken")).expect("the old file"), broken);
        assert_eq!(Settings::at(&path).int("volume", 80), 40);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_out_of_reach_is_left_alone() {
        // A folder in its place can't be read as a file, nor written over.
        let dir = std::env::temp_dir().join(format!("drift-settings-unreadable-{}", std::process::id()));
        let path = dir.join("settings.json");
        std::fs::create_dir_all(&path).expect("a folder");
        let mut settings = Settings::at(&path);
        settings.set("volume", 40);
        // Kept for this run, and nothing is written, not even beside it.
        assert_eq!(settings.int("volume", 80), 40);
        assert!(path.is_dir());
        assert_eq!(std::fs::read_dir(&dir).expect("the folder").count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn updates_several_at_once() {
        let dir = std::env::temp_dir().join(format!("drift-settings-update-{}", std::process::id()));
        let path = dir.join("settings.json");
        let mut settings = Settings::at(&path);
        settings.set("last/genre", vec!["Chill", "p", "", "", ""]);
        settings.update(
            vec![("last/track", Value::from(vec!["b", "Other", "Y"])), ("last/position", 0.into())],
            &["last/genre"],
        );
        let again = Settings::at(&path);
        assert_eq!(again.strings("last/track"), ["b", "Other", "Y"]);
        assert_eq!(again.int("last/position", 9), 0);
        assert!(!again.contains("last/genre"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
