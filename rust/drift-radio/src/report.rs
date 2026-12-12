//! "Report a bug": a GitHub issue in Drift's repository, filled in with
//! what helps find the bug (versions, the track and mode, the last error,
//! a crash, the end of `drift.log`) and opened in the browser. Drift sends
//! nothing itself: the user reads it all and decides whether to submit.

use std::io::Read;
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

use crate::engine::Snapshot;
use crate::tools;

/// Where a new issue is filed.
pub const NEW_ISSUE: &str = "https://github.com/audio-drift/drift/issues/new";
/// GitHub turns away longer links to a new issue (it allows about 8 KB).
pub const MAX_URL: usize = 7500;
/// Longer log lines are cut, so one can't push the rest out.
const MAX_LINE: usize = 300;
/// A crash keeps at most this much at first, so the log still fits beside it.
const MAX_CRASH: usize = 2500;
/// How long `--version` may take: yt-dlp.exe unpacks itself first.
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// What goes into a report.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Drift's version.
    pub version: String,
    /// "Arch Linux, Hyprland (x86_64)".
    pub os: String,
    /// mpv's version line, or why there is none.
    pub mpv: String,
    /// yt-dlp's version, or why there is none.
    pub ytdlp: String,
    /// The UI language's code.
    pub language: String,
    /// The playing track: "id · title — artist", empty if none.
    pub track: String,
    /// What the radio plays: a genre, a playlist, a song's radio.
    pub mode: String,
    /// The error the window shows, if any.
    pub error: String,
    /// What the last panic left, if this report is for it.
    pub crash: Option<String>,
    /// The end of the log, oldest first.
    pub log: Vec<String>,
    /// Where the whole log is, with the home folder as `~`.
    pub log_path: String,
}

/// The system and the tools Drift runs.
#[derive(Clone, Debug, Default)]
pub struct Environment {
    /// The system, its desktop and architecture.
    pub os: String,
    /// `mpv --version`'s first line.
    pub mpv: String,
    /// `yt-dlp --version`.
    pub ytdlp: String,
}

/// Asks the system and both tools; takes up to a few seconds, so not on the window's thread.
pub fn environment() -> Environment {
    let mpv = thread::spawn(|| version("mpv"));
    let ytdlp = version("yt-dlp");
    Environment { os: os(), mpv: mpv.join().unwrap_or_default(), ytdlp }
}

fn version(tool: &str) -> String {
    let spawned =
        tools::command(&tools::find(tool)).arg("--version").stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = spawned else { return "not found".into() };
    let stdout = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_string(&mut text);
        }
        text
    });
    let deadline = Instant::now() + VERSION_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return "didn't answer".into();
            }
        }
    }
    let text = reader.join().unwrap_or_default();
    let line = text.lines().next().unwrap_or_default();
    // "mpv v0.39.0 Copyright © 2000-2024 mpv/MPlayer/mplayer2 projects"
    line.split(" Copyright").next().unwrap_or_default().trim().to_owned()
}

fn os() -> String {
    format!("{} ({})", system(), std::env::consts::ARCH)
}

#[cfg(target_os = "linux")]
fn system() -> String {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let name = release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map_or_else(|| "Linux".to_owned(), |name| name.trim_matches('"').to_owned());
    let mut parts = vec![name];
    if let Some(desktop) = std::env::var("XDG_CURRENT_DESKTOP").ok().filter(|d| !d.is_empty()) {
        parts.push(desktop);
    }
    let omarchy = std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".local/share/omarchy"));
    if omarchy.is_some_and(|dir| dir.is_dir()) {
        parts.push("Omarchy".into());
    }
    parts.join(", ")
}

#[cfg(windows)]
fn system() -> String {
    use winreg::RegKey;
    use winreg::enums::HKEY_LOCAL_MACHINE;
    let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
    else {
        return "Windows".into();
    };
    let value = |name: &str| key.get_value::<String, _>(name).unwrap_or_default();
    let (mut product, display, build) = (value("ProductName"), value("DisplayVersion"), value("CurrentBuild"));
    // Windows 11 still calls itself Windows 10 there; its builds start at 22000.
    if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
        product = product.replace("Windows 10", "Windows 11");
    }
    format!("{product} {display} (build {build})").trim().to_owned()
}

#[cfg(target_os = "macos")]
fn system() -> String {
    let output = tools::command(&"sw_vers".into()).arg("-productVersion").output();
    let version = output.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
    format!("macOS {version}").trim().to_owned()
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn system() -> String {
    std::env::consts::OS.to_owned()
}

/// The playing track as a report shows it, empty before the first.
pub fn track(snapshot: &Snapshot) -> String {
    let track = &snapshot.current;
    if track.id.is_empty() {
        return String::new();
    }
    format!("{} · {} — {}", track.id, track.title, track.artist)
}

/// What the radio plays, in English for whoever reads the issue.
pub fn mode(snapshot: &Snapshot) -> String {
    if snapshot.chain {
        "radio from a searched song".into()
    } else if snapshot.likes_radio {
        "liked songs".into()
    } else if !snapshot.genre.is_empty() {
        format!("mood or genre: {}", snapshot.genre)
    } else if !snapshot.playlist_url.is_empty() {
        format!("playlist: {}", snapshot.playlist_url)
    } else {
        "nothing started".into()
    }
}

/// The user's home folder, for [`redact`].
pub fn home() -> Option<String> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var(var).ok().filter(|home| home.len() > 1)
}

/// `line` with the home folder (and so the user's name in it) as `~`.
pub fn redact(line: &str, home: Option<&str>) -> String {
    match home {
        Some(home) if !home.is_empty() => line.replace(home, "~"),
        _ => line.to_owned(),
    }
}

/// A query value: everything but `A-Z a-z 0-9 - . _ ~` as `%XX` of its UTF-8 bytes.
pub fn encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// `text` cut to at most `max` bytes on a character boundary, with "…" if cut.
fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// One table cell: on one line, with no `|` to end it early.
fn cell(text: &str) -> String {
    let text = cut(text.trim(), MAX_LINE);
    let text = text.replace('|', "\\|").replace(['\r', '\n'], " ");
    if text.is_empty() { "—".into() } else { text }
}

/// The issue's text. `intro` asks, in the user's language, what happened.
pub fn body(report: &Report, intro: &str, crash: Option<&str>, log: &[String]) -> String {
    let mut text = format!("{intro}\n\n\n\n");
    let rows = [
        ("Drift", report.version.as_str()),
        ("System", &report.os),
        ("mpv", &report.mpv),
        ("yt-dlp", &report.ytdlp),
        ("Language", &report.language),
        ("Track", &report.track),
        ("Playing", &report.mode),
        ("Error", &report.error),
    ];
    text.push_str("| | |\n|---|---|\n");
    for (name, value) in rows {
        text.push_str(&format!("| {name} | {} |\n", cell(value)));
    }
    if let Some(crash) = crash {
        text.push_str(&format!("\n**Crash**\n\n````text\n{}\n````\n", crash.trim_end()));
    }
    if !log.is_empty() {
        text.push_str("\n<details><summary>drift.log</summary>\n\n````text\n");
        for line in log {
            text.push_str(line);
            text.push('\n');
        }
        text.push_str("````\n</details>\n");
    }
    if !report.log_path.is_empty() {
        text.push_str(&format!("\nThe whole log: `{}`\n", report.log_path));
    }
    text
}

/// The issue's title: blank for the user to write, or the panic for a crash.
pub fn title(report: &Report) -> String {
    match &report.crash {
        Some(crash) => {
            // "Drift 0.8.0: thread 'main' panicked at src/app.rs:42:7: boom"
            let first = crash.lines().next().unwrap_or_default();
            let after = first.split_once(" panicked at ").map(|(_, rest)| rest);
            let title = match after.and_then(|rest| rest.split_once(": ")) {
                Some((at, message)) => {
                    // The file's name and line, without its folders or column.
                    let file = at.rsplit(['/', '\\']).next().unwrap_or(at);
                    let file = file.rsplit_once(':').map_or(file, |(file, _)| file);
                    format!("Crash: {} ({file})", message.trim())
                }
                None => format!("Crash: {}", after.unwrap_or(first)),
            };
            cut(&title, 120)
        }
        None => String::new(),
    }
}

fn url(title: &str, body: &str) -> String {
    format!("{NEW_ISSUE}?title={}&body={}", encode(title), encode(body))
}

/// The link to a new issue with the report in it, shortened to fit:
/// the oldest log lines go first, then the end of the crash.
pub fn issue_url(report: &Report, intro: &str) -> String {
    let title = title(report);
    let mut log: Vec<String> = report.log.iter().map(|line| cut(line, MAX_LINE)).collect();
    let mut crash = report.crash.as_deref().map(|crash| cut(crash, MAX_CRASH));
    loop {
        let link = url(&title, &body(report, intro, crash.as_deref(), &log));
        if link.len() <= MAX_URL {
            return link;
        }
        let mut excess = link.len() - MAX_URL;
        if !log.is_empty() {
            // Each line takes its encoded length and an encoded newline.
            let mut drop = 0;
            while drop < log.len() && excess > 0 {
                excess = excess.saturating_sub(encode(&log[drop]).len() + 3);
                drop += 1;
            }
            log.drain(..drop);
        } else if let Some(text) = crash.take() {
            // Encoding can triple a byte; take off at least that much again.
            let keep = text.len().saturating_sub(excess.div_ceil(3).max(64) + 1);
            if keep > 0 {
                crash = Some(cut(&text, keep));
            }
        } else {
            return link;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            version: "0.8.0".into(),
            os: "Arch Linux, Hyprland (x86_64)".into(),
            mpv: "mpv v0.39.0".into(),
            ytdlp: "2025.01.15".into(),
            language: "ru".into(),
            track: "dQw4w9WgXcQ · Song | Live — Artist".into(),
            mode: "playlist: https://music.youtube.com/playlist?list=PL1".into(),
            error: "Couldn't connect to mpv.".into(),
            crash: None,
            log: vec!["12:00:00 UTC  [mpv] one".into()],
            log_path: "~/.config/drift/drift.log".into(),
        }
    }

    fn decode(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn encodes_everything_but_unreserved() {
        assert_eq!(encode("a-Z_0.~"), "a-Z_0.~");
        assert_eq!(encode("a b&c=d#e?/"), "a%20b%26c%3Dd%23e%3F%2F");
        assert_eq!(encode("ё"), "%D1%91");
        assert_eq!(decode(&encode("Привет | мир\n")), "Привет | мир\n");
    }

    #[test]
    fn hides_the_home_folder() {
        assert_eq!(redact("/home/ann/.config/drift/x", Some("/home/ann")), "~/.config/drift/x");
        assert_eq!(redact("C:\\Users\\Ann\\AppData", Some("C:\\Users\\Ann")), "~\\AppData");
        assert_eq!(redact("/home/ann", None), "/home/ann");
    }

    #[test]
    fn the_body_has_the_facts() {
        let report = report();
        let link = issue_url(&report, "Опишите, что произошло");
        assert!(link.starts_with(NEW_ISSUE));
        let body = decode(link.split("&body=").nth(1).unwrap());
        assert!(body.starts_with("Опишите, что произошло"));
        for fact in [
            "0.8.0",
            "mpv v0.39.0",
            "2025.01.15",
            "dQw4w9WgXcQ",
            "Song \\| Live",
            "Couldn't connect to mpv.",
            "[mpv] one",
        ] {
            assert!(body.contains(fact), "{fact} missing from {body}");
        }
        assert!(link.contains("title=&"));
    }

    #[test]
    fn a_long_log_loses_its_oldest_lines() {
        let mut report = report();
        report.log = (0..1000).map(|i| format!("12:00:00 UTC  [net] Ошибка номер {i}")).collect();
        let link = issue_url(&report, "intro");
        assert!(link.len() <= MAX_URL);
        let body = decode(link.split("&body=").nth(1).unwrap());
        assert!(body.contains("номер 999"));
        assert!(!body.contains("номер 0\n"));
        assert!(body.contains("0.8.0"));
    }

    #[test]
    fn a_long_crash_leaves_the_log_room() {
        let mut report = report();
        report.crash = Some(format!(
            "Drift 0.8.0: thread 'main' panicked at src/app.rs:1:1: boom\n\n{}",
            "   frame\n".repeat(5000)
        ));
        let link = issue_url(&report, "intro");
        assert!(link.len() <= MAX_URL);
        let decoded = decode(&link);
        assert!(decoded.contains("title=Crash: boom (app.rs:1)&"));
        assert!(decoded.contains("panicked at src/app.rs:1:1: boom"));
        // The crash is cut to leave the log room.
        assert!(decoded.contains("[mpv] one"));
    }

    #[test]
    fn a_crash_and_a_long_log_share_the_link() {
        let mut report = report();
        report.crash =
            Some(format!("Drift 0.8.0: thread 'main' panicked at a.rs:1:1: boom\n{}", "frame\n".repeat(5000)));
        report.log = (0..1000).map(|i| format!("12:00:00 UTC  [net] line {i}")).collect();
        let link = issue_url(&report, "intro");
        assert!(link.len() <= MAX_URL);
        let body = decode(&link);
        assert!(body.contains("panicked at a.rs:1:1: boom"));
        assert!(body.contains("line 999\n"));
    }

    #[test]
    fn names_the_mode() {
        let mut snapshot = Snapshot::default();
        assert_eq!(mode(&snapshot), "nothing started");
        snapshot.playlist_url = "https://x".into();
        assert_eq!(mode(&snapshot), "playlist: https://x");
        snapshot.genre = "Chill".into();
        assert_eq!(mode(&snapshot), "mood or genre: Chill");
        snapshot.chain = true;
        assert_eq!(mode(&snapshot), "radio from a searched song");
    }
}
