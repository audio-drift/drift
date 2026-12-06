//! The external programs Drift drives: mpv and yt-dlp, found beside the
//! executable first (the Windows bundle) and on `PATH` otherwise, as
//! `findTool` in `process.h`.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use drift_core::{Track, simd};

/// `name` beside this executable if it is there, else `name` for `PATH` to find.
pub fn find(name: &str) -> PathBuf {
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(&file)))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(file))
}

/// A command with no console window on Windows and no inherited stdin.
pub fn command(program: &PathBuf) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// The watch page of a video.
pub fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

fn run_ytdlp(args: &[&str]) -> Result<Vec<u8>, String> {
    let output = command(&find("yt-dlp"))
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("yt-dlp: {e}"))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let last = error.trim().lines().last().unwrap_or("failed").trim_start_matches("ERROR:").trim();
    Err(last.to_owned())
}

/// The stream URL of a video's best audio (`yt-dlp -g`), which mpv then plays.
pub fn resolve(id: &str) -> Result<String, String> {
    let url = watch_url(id);
    let out = run_ytdlp(&["-f", "bestaudio/best", "-g", "--no-playlist", "--no-warnings", "--", &url])?;
    let text = String::from_utf8_lossy(&out);
    text.trim().lines().last().map(str::to_owned).filter(|l| !l.is_empty()).ok_or_else(|| "no stream".into())
}

/// A playlist's songs (`yt-dlp --flat-playlist -J`).
pub fn playlist(url: &str) -> Result<Vec<Track>, String> {
    Ok(simd::parse_entries(&run_ytdlp(&["--flat-playlist", "-J", "--", url])?))
}
