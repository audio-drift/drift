//! The system's look, which a theme's `auto` takes (see `themes.rs`): the
//! accent and the window rounding. On Linux they are Omarchy's, as `theme.cpp`
//! reads them for the C++ app: the accent from the current theme's
//! `colors.toml`, and the rounding Hyprland applies, asked of `hyprctl` and
//! asked again whenever Hyprland reloads its configuration (a theme switch
//! does). On Windows the accent is the one in Personalization, on macOS the one
//! in Appearance settings. Otherwise the accent is Omarchy's default yellow.
//! Without Hyprland the corners are rounded as most systems' are.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Omarchy's default accent.
pub const DEFAULT_ACCENT: [u8; 3] = [0xff, 0xd6, 0x0a];

/// The rounding where the system has none to tell.
const RADIUS: u32 = 8;

/// The accent and the rounding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// The accent colour, RGB.
    pub accent: [u8; 3],
    /// Hyprland's `decoration:rounding`, in pixels.
    pub radius: u32,
}

impl Default for Look {
    fn default() -> Self {
        Self { accent: DEFAULT_ACCENT, radius: 0 }
    }
}

/// True if black reads better than white on this colour (WCAG relative luminance).
pub fn is_light([r, g, b]: [u8; 3]) -> bool {
    let linear = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b) > 0.179
}

/// `~/.local/state/omarchy/current`.
pub fn current_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state/omarchy/current"))
}

/// The paths a theme switch changes, for a watcher: the nearest existing
/// ancestor of the theme folder (so installing Omarchy later is noticed),
/// its parent, the folder, its `theme` and the colours file.
pub fn watched_paths(current: &Path) -> Vec<PathBuf> {
    let mut ancestor = current.to_path_buf();
    while !ancestor.exists() && ancestor.pop() {}
    let mut paths = vec![ancestor.clone()];
    paths.extend(ancestor.parent().map(Path::to_path_buf));
    paths.extend([current.to_path_buf(), current.join("theme"), current.join("theme/colors.toml")]);
    paths.dedup();
    paths.retain(|p| p.exists());
    paths
}

/// The `accent = "#rrggbb"` line of a theme's `colors.toml`, or the default.
pub fn read_accent(path: &Path) -> [u8; 3] {
    std::fs::read_to_string(path).ok().and_then(|text| text.lines().find_map(accent_of)).unwrap_or(DEFAULT_ACCENT)
}

/// `^\s*accent\s*=\s*["'](#[0-9a-fA-F]{6})["']`
fn accent_of(line: &str) -> Option<[u8; 3]> {
    let rest = line.trim_start().strip_prefix("accent")?.trim_start().strip_prefix('=')?.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let hex = rest[1..].strip_prefix('#')?;
    let digits = hex.get(..6)?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) || !hex[6..].starts_with(quote) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// The system's accent: the current Omarchy theme's on Linux, the
/// Personalization one on Windows, the Appearance one on macOS.
pub fn accent() -> [u8; 3] {
    #[cfg(windows)]
    if let Some(accent) = windows_accent() {
        return accent;
    }
    #[cfg(target_os = "macos")]
    if let Some(accent) = macos_accent() {
        return accent;
    }
    current_dir().map_or(DEFAULT_ACCENT, |dir| read_accent(&dir.join("theme/colors.toml")))
}

/// DWM's `AccentColor`, 0xAABBGGRR.
#[cfg(windows)]
fn windows_accent() -> Option<[u8; 3]> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let dwm = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Microsoft\\Windows\\DWM").ok()?;
    let abgr: u32 = dwm.get_value("AccentColor").ok()?;
    let [r, g, b, _] = abgr.to_le_bytes();
    Some([r, g, b])
}

/// `AppleAccentColor`, as dark mode draws it; unset is the multicolour default, blue.
#[cfg(target_os = "macos")]
fn macos_accent() -> Option<[u8; 3]> {
    let output = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleAccentColor"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    Some(apple_accent(String::from_utf8_lossy(&output.stdout).trim().parse().ok()))
}

/// The colour for `AppleAccentColor`'s number.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn apple_accent(number: Option<i32>) -> [u8; 3] {
    match number {
        Some(-1) => [0x98, 0x98, 0x9d],
        Some(0) => [0xff, 0x45, 0x3a],
        Some(1) => [0xff, 0x9f, 0x0a],
        Some(2) => [0xff, 0xd6, 0x0a],
        Some(3) => [0x32, 0xd7, 0x4b],
        Some(5) => [0xbf, 0x5a, 0xf2],
        Some(6) => [0xff, 0x37, 0x5f],
        _ => [0x0a, 0x84, 0xff],
    }
}

/// The Hyprland instance Drift runs under, if any.
fn hyprland() -> Option<String> {
    std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok().filter(|s| !s.is_empty())
}

/// Whether the system has a rounding of its own for windows to follow.
pub fn has_rounding() -> bool {
    hyprland().is_some()
}

/// Hyprland's effective rounding, which themes and personal overrides can
/// both set; `None` without Hyprland, or if hyprctl doesn't answer in half a second.
pub fn rounding() -> Option<u32> {
    hyprland()?;
    let mut child = std::process::Command::new("hyprctl")
        .args(["-j", "getoption", "decoration:rounding"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let _ = send.send(serde_json::from_reader::<_, serde_json::Value>(stdout).ok());
    });
    let answer = receive.recv_timeout(Duration::from_millis(500)).ok().flatten();
    let _ = child.kill();
    let _ = child.wait();
    rounding_of(&answer?)
}

fn rounding_of(answer: &serde_json::Value) -> Option<u32> {
    answer["int"].as_i64().and_then(|v| u32::try_from(v).ok())
}

/// The rounding until [`rounding`] says, or where it says nothing: sharp on Hyprland, whose own default that is.
pub fn default_radius() -> u32 {
    if has_rounding() { 0 } else { RADIUS }
}

/// Calls `reloaded` on a thread of its own each time Hyprland announces a
/// configuration reload on its event socket. Nothing without Hyprland.
#[cfg(unix)]
pub fn on_hyprland_reload(reloaded: impl Fn() + Send + 'static) {
    use std::io::BufReader;
    let Some(signature) = hyprland() else { return };
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else { return };
    let path = PathBuf::from(runtime).join("hypr").join(signature).join(".socket2.sock");
    let Ok(socket) = std::os::unix::net::UnixStream::connect(path) else { return };
    let _ = thread::Builder::new().name("hyprland".into()).spawn(move || {
        follow_reloads(BufReader::new(socket), reloaded);
    });
}

/// Reads Hyprland's events to their end.
#[cfg(unix)]
fn follow_reloads(events: impl std::io::BufRead, reloaded: impl Fn()) {
    // Bytes rather than Strings: a window's title comes cut at a length, maybe in the middle of a letter.
    for line in events.split(b'\n') {
        let Ok(line) = line else { return };
        if line.starts_with(b"configreloaded>>") {
            reloaded();
        }
    }
}

/// Hyprland is Linux's.
#[cfg(not(unix))]
pub fn on_hyprland_reload(_: impl Fn() + Send + 'static) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_accent() {
        assert_eq!(accent_of(r##"accent = "#7AA2F7""##), Some([0x7a, 0xa2, 0xf7]));
        assert_eq!(accent_of(r##"  accent='#ffffff'"##), Some([0xff; 3]));
        assert_eq!(accent_of(r##"accent = "#7aa2f""##), None);
        assert_eq!(accent_of(r##"accent_dim = "#7aa2f7""##), None);
        assert_eq!(accent_of(r##"# accent = "#7aa2f7""##), None);
        let path = std::env::temp_dir().join(format!("drift-colors-{}.toml", std::process::id()));
        std::fs::write(&path, "background = \"#000000\"\naccent = \"#89b4fa\"\n").unwrap();
        assert_eq!(read_accent(&path), [0x89, 0xb4, 0xfa]);
        let _ = std::fs::remove_file(&path);
        assert_eq!(read_accent(&path), DEFAULT_ACCENT);
    }

    #[test]
    fn picks_a_readable_foreground() {
        assert!(is_light(DEFAULT_ACCENT));
        assert!(!is_light([0x1e, 0x3a, 0x8a]));
    }

    #[test]
    fn knows_apples_accents() {
        assert_eq!(apple_accent(None), [0x0a, 0x84, 0xff]);
        assert_eq!(apple_accent(Some(2)), DEFAULT_ACCENT);
        assert!(is_light([0xff; 3]));
        assert!(!is_light([0; 3]));
    }

    #[test]
    fn reads_hyprctl() {
        assert_eq!(rounding_of(&serde_json::json!({"option": "decoration:rounding", "int": 8})), Some(8));
        assert_eq!(rounding_of(&serde_json::json!({"int": -1})), None);
        assert_eq!(rounding_of(&serde_json::json!({})), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_title_cut_in_a_letter_doesnt_end_the_reloads() {
        let title = "windowtitlev2>>55d0,Тест".as_bytes();
        let events = [&title[..title.len() - 1], b"\nconfigreloaded>>\nworkspace>>configreloaded>>\n"].concat();
        let reloads = std::cell::Cell::new(0);
        follow_reloads(&events[..], || reloads.set(reloads.get() + 1));
        assert_eq!(reloads.get(), 1);
    }
}
