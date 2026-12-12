//! `drift.log` beside the settings: what went wrong with mpv, yt-dlp,
//! YouTube Music and Discord, as a window app on Windows has no console.
//! Each run starts it afresh and keeps the run before as `drift.old.log`.
//! A panic leaves `crash.txt` there too, for the next launch to offer as a
//! report. Nothing here leaves the machine: [`crate::report`] only puts it
//! in a GitHub issue the user reads and sends themself.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::settings;

/// This run's log.
pub const FILE: &str = "drift.log";
/// The run before's, or this run's first part once it grew past [`LIMIT`].
pub const OLD: &str = "drift.old.log";
/// What the last panic left.
const CRASH: &str = "crash.txt";
/// The size at which the log moves to [`OLD`] and starts again.
const LIMIT: u64 = 256 * 1024;
/// Where [`tail`] puts the line between the run before and this one.
pub const RUN_BREAK: &str = "-- this run --";

/// A log in a folder, opened at its first line.
#[derive(Debug)]
pub struct Log {
    dir: PathBuf,
    file: Option<File>,
    written: u64,
}

impl Log {
    /// A log in `dir`; nothing happens to the files before the first [`Log::note`].
    pub fn at(dir: &Path) -> Self {
        Self { dir: dir.to_owned(), file: None, written: 0 }
    }

    /// Adds `line`, each of its lines stamped and tagged with `topic`.
    pub fn note(&mut self, topic: &str, line: &str) {
        if self.file.is_none() || self.written > LIMIT {
            self.rotate();
        }
        let Some(file) = &mut self.file else { return };
        let stamp = stamp();
        let mut text = String::new();
        for line in line.trim_end().lines() {
            text.push_str(&format!("{stamp}  [{topic}] {line}\n"));
        }
        if file.write_all(text.as_bytes()).is_ok() {
            self.written += text.len() as u64;
        }
    }

    fn rotate(&mut self) {
        self.file = None;
        let _ = std::fs::create_dir_all(&self.dir);
        let path = self.dir.join(FILE);
        if path.exists() {
            let _ = std::fs::rename(&path, self.dir.join(OLD));
        }
        self.file = File::create(&path).ok();
        self.written = 0;
    }
}

/// The last `count` lines of the logs in `dir`, the run before's first.
pub fn tail_in(dir: &Path, count: usize) -> Vec<String> {
    let read = |name| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let (old, new) = (read(OLD), read(FILE));
    let mut lines: Vec<String> = old.lines().map(str::to_owned).collect();
    if !lines.is_empty() && !new.is_empty() {
        lines.push(RUN_BREAK.to_owned());
    }
    lines.extend(new.lines().map(str::to_owned));
    let skip = lines.len().saturating_sub(count);
    // An older Drift logged stream links whole.
    lines.split_off(skip).iter().map(|line| cut_stream_links(line)).collect()
}

/// Where the log goes: the settings folder, nowhere, or (in tests) memory.
#[cfg_attr(test, allow(dead_code))]
enum Sink {
    Off,
    File(Log),
    #[cfg(test)]
    Memory(Vec<String>),
}

fn sink() -> &'static Mutex<Sink> {
    static SINK: OnceLock<Mutex<Sink>> = OnceLock::new();
    SINK.get_or_init(|| {
        #[cfg(test)]
        return Mutex::new(Sink::Memory(Vec::new()));
        #[cfg(not(test))]
        Mutex::new(settings::config_dir().map_or(Sink::Off, |dir| Sink::File(Log::at(&dir))))
    })
}

/// `text` with YouTube's stream links cut to their host: the rest of one holds the user's IP
/// address, and the log ends up in public issues. yt-dlp names such a link without its host,
/// as "videoplayback?expire=…".
fn cut_stream_links(text: &str) -> String {
    let cut = |word: &str| {
        let host = word.find("googlevideo.com/").map(|at| at + "googlevideo.com/".len());
        let end = host.or_else(|| word.find("videoplayback?").map(|at| at + "videoplayback?".len()))?;
        let link = word.trim_end();
        // "…&dur=173: Unable to download webpage", and the space or line end after the link.
        let colon = if link.ends_with(':') { ":" } else { "" };
        Some(format!("{}…{colon}{}", &word[..end], &word[link.len()..]))
    };
    text.split_inclusive(char::is_whitespace).map(|word| cut(word).unwrap_or_else(|| word.to_owned())).collect()
}

fn write(mut sink: MutexGuard<'_, Sink>, topic: &str, line: &str) {
    let line = &cut_stream_links(line);
    match &mut *sink {
        Sink::Off => {}
        Sink::File(log) => log.note(topic, line),
        #[cfg(test)]
        Sink::Memory(lines) => lines.push(format!("[{topic}] {line}")),
    }
}

/// Adds a line to `drift.log`, tagged with what it is about ("mpv", "yt-dlp").
pub fn note(topic: &str, line: &str) {
    write(sink().lock().unwrap_or_else(PoisonError::into_inner), topic, line);
}

/// Writes no log for the rest of the run, as `--demo` must not push the real run before out.
pub fn off() {
    *sink().lock().unwrap_or_else(PoisonError::into_inner) = Sink::Off;
}

/// The last `count` lines of `drift.log` and the run before's.
pub fn tail(count: usize) -> Vec<String> {
    match &*sink().lock().unwrap_or_else(PoisonError::into_inner) {
        Sink::Off => Vec::new(),
        Sink::File(log) => tail_in(&log.dir, count),
        #[cfg(test)]
        Sink::Memory(lines) => lines[lines.len().saturating_sub(count)..].to_vec(),
    }
}

/// Where the full log is, for the report to point at.
pub fn path() -> Option<PathBuf> {
    settings::config_dir().map(|dir| dir.join(FILE))
}

/// Everything noted in this test binary.
#[cfg(test)]
pub fn captured() -> Vec<String> {
    tail(usize::MAX)
}

/// Leaves `crash.txt` and a line in the log when anything panics, then does what Rust would.
pub fn catch_panics(version: &'static str) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let message = info.payload_as_str().unwrap_or("(no message)");
        let at = info.location().map_or_else(String::new, |l| format!(" at {}:{}:{}", l.file(), l.line(), l.column()));
        let head = format!("Drift {version}: thread '{}' panicked{at}: {message}", thread.name().unwrap_or("unnamed"));
        // A panic while the log is locked must not wait for itself.
        if let Ok(sink) = sink().try_lock() {
            write(sink, "panic", &head);
        }
        let backtrace = std::backtrace::Backtrace::force_capture();
        if let Some(dir) = settings::config_dir() {
            write_crash_in(&dir, &format!("{head}\n\n{}", from_the_panic(&backtrace.to_string())));
        }
        previous(info);
    }));
}

/// A backtrace from the frame that panicked: the hook's own frames and
/// Rust's panic machinery above it say nothing about the bug.
pub fn from_the_panic(backtrace: &str) -> String {
    let lines: Vec<&str> = backtrace.lines().collect();
    let frame = |line: &str| {
        let line = line.trim_start();
        line.split_once(": ").is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let machinery = ["catch_panics", "std::panicking", "core::panicking", "rust_begin_unwind", "PanicHookInfo"];
    // The last frame of the machinery, looked for among the first ones only.
    let last = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| frame(line))
        .take(20)
        .filter(|(_, line)| machinery.iter().any(|m| line.contains(m)))
        .map(|(i, _)| i)
        .last();
    let Some(last) = last else { return backtrace.to_owned() };
    let start = lines.iter().enumerate().skip(last + 1).find(|(_, line)| frame(line)).map_or(lines.len(), |(i, _)| i);
    lines[start..].join("\n")
}

/// Keeps a crash for the next launch.
pub fn write_crash_in(dir: &Path, text: &str) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(CRASH), text);
}

/// The crash the last run left in `dir`, which is then gone.
pub fn take_crash_in(dir: &Path) -> Option<String> {
    let path = dir.join(CRASH);
    let text = std::fs::read_to_string(&path).ok();
    let _ = std::fs::remove_file(&path);
    text.filter(|text| !text.trim().is_empty())
}

/// The crash the last run left, which is then gone.
pub fn take_crash() -> Option<String> {
    settings::config_dir().and_then(|dir| take_crash_in(&dir))
}

/// "14:03:22 UTC", without a calendar crate.
fn stamp() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (h, m, s) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    format!("{h:02}:{m:02}:{s:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("drift-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_new_run_keeps_the_one_before() {
        let dir = temp("runs");
        let mut first = Log::at(&dir);
        first.note("mpv", "one");
        first.note("yt-dlp", "two\nthree");
        drop(first);
        let mut second = Log::at(&dir);
        second.note("net", "four");
        let lines = tail_in(&dir, 100);
        assert_eq!(lines.len(), 5);
        assert!(lines[0].ends_with("[mpv] one"));
        assert!(lines[2].ends_with("[yt-dlp] three"));
        assert_eq!(lines[3], RUN_BREAK);
        assert!(lines[4].ends_with("[net] four"));
        assert_eq!(tail_in(&dir, 1).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_log_moves_aside() {
        let dir = temp("limit");
        let mut log = Log::at(&dir);
        let line = "x".repeat(1000);
        for _ in 0..300 {
            log.note("t", &line);
        }
        let size = std::fs::metadata(dir.join(FILE)).unwrap().len();
        assert!(size < 300 * 1000);
        assert!(dir.join(OLD).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_backtrace_starts_where_it_panicked() {
        let backtrace = "   0: drift_radio::log::catch_panics::{closure#0}
             at ./drift-radio/src/log.rs:153:25
   1: std::panicking::panic_with_hook
   2: core::panicking::panic_fmt
             at /rustc/library/core/src/panicking.rs:80:14
   3: drift::app::App::show
             at ./drift-slint/src/app.rs:42:7
   4: main";
        assert_eq!(
            from_the_panic(backtrace),
            "   3: drift::app::App::show\n             at ./drift-slint/src/app.rs:42:7\n   4: main"
        );
        assert_eq!(from_the_panic("disabled backtrace"), "disabled backtrace");
    }

    #[test]
    fn stream_links_lose_the_ip_address() {
        let host = "https://rr1---sn-5ah5u8-unxel.googlevideo.com/";
        assert_eq!(
            cut_stream_links(&format!(
                "stream: Failed to open {host}videoplayback?expire=1&ip=192.0.2.7&lsig=x%3D.\nnext"
            )),
            format!("stream: Failed to open {host}…\nnext")
        );
        assert_eq!(
            cut_stream_links(
                "ytdl_hook: ERROR: [generic] videoplayback?expire=1&ip=192.0.2.7&dur=173: Unable to download"
            ),
            "ytdl_hook: ERROR: [generic] videoplayback?…: Unable to download"
        );
        // A playlist of streams has it in its path.
        assert_eq!(
            cut_stream_links("at https://manifest.googlevideo.com/api/manifest/hls_playlist/ip/192.0.2.7/x"),
            "at https://manifest.googlevideo.com/…"
        );
        let other = "ERROR: [youtube] a: Video unavailable  https://music.youtube.com/playlist?list=PL1";
        assert_eq!(cut_stream_links(other), other);
    }

    #[test]
    fn an_older_drift_s_log_is_read_without_its_links() {
        let dir = temp("links");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(OLD), "[mpv] https://a.googlevideo.com/videoplayback?ip=192.0.2.7\n").unwrap();
        assert_eq!(tail_in(&dir, 5), ["[mpv] https://a.googlevideo.com/…"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_note_is_written_without_its_links() {
        note("links", "https://a.googlevideo.com/videoplayback?ip=192.0.2.7");
        assert!(captured().contains(&"[links] https://a.googlevideo.com/…".to_owned()));
    }

    #[test]
    fn a_crash_is_taken_once() {
        let dir = temp("crash");
        assert_eq!(take_crash_in(&dir), None);
        write_crash_in(&dir, "boom");
        assert_eq!(take_crash_in(&dir).as_deref(), Some("boom"));
        assert_eq!(take_crash_in(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
