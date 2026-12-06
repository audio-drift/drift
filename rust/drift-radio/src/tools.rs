//! The external programs Drift drives: mpv and yt-dlp, found beside the
//! executable first (the Windows bundle) and on `PATH` otherwise, as
//! `findTool` in `process.h`. On macOS Homebrew's folders come first, as an
//! app opened from Finder or the Dock has a `PATH` without them.

use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

/// Homebrew's bin folders, where mpv, yt-dlp and the JavaScript runtime yt-dlp calls live on a Mac.
const HOMEBREW: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin"];

/// `name` beside this executable if it is there, else `name` for `PATH` to find.
pub fn find(name: &str) -> PathBuf {
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join(&file)));
    let homebrew = HOMEBREW.iter().filter(|_| cfg!(target_os = "macos")).map(|dir| PathBuf::from(dir).join(&file));
    beside.into_iter().chain(homebrew).find(|path| path.is_file()).unwrap_or_else(|| PathBuf::from(file))
}

/// A command with no console window on Windows, no inherited stdin, and
/// Homebrew on its `PATH` on macOS.
pub fn command(program: &PathBuf) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    if cfg!(target_os = "macos") {
        let mut path = OsString::from(HOMEBREW.join(":"));
        if let Some(rest) = std::env::var_os("PATH") {
            path.push(":");
            path.push(rest);
        }
        command.env("PATH", path);
    }
    command
}

/// The watch page of a video.
pub fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// How a yt-dlp run ended.
#[derive(Debug)]
pub enum Outcome {
    /// It ran; `success` is a zero exit.
    Finished {
        /// Exited with 0.
        success: bool,
        /// What it printed.
        stdout: Vec<u8>,
        /// Its messages.
        stderr: Vec<u8>,
    },
    /// It isn't installed.
    FailedToStart,
}

/// A yt-dlp running on a thread of its own, which can be killed.
#[derive(Clone, Default)]
pub struct Job(Arc<Mutex<Option<Child>>>);

impl Job {
    /// Runs yt-dlp with `args` and calls `done` with how it ended, on its thread.
    pub fn ytdlp(args: Vec<String>, done: impl FnOnce(Outcome) + Send + 'static) -> Self {
        let job = Self::default();
        let slot = Arc::clone(&job.0);
        let spawned = command(&find("yt-dlp")).args(&args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(_) => {
                thread::spawn(move || done(Outcome::FailedToStart));
                return job;
            }
        };
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(child);
        thread::spawn(move || {
            let errors = thread::spawn(move || read_all(stderr));
            let stdout = read_all(stdout);
            let stderr = errors.join().unwrap_or_default();
            let child = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            let success = child.and_then(|mut c| c.wait().ok()).is_some_and(|s| s.success());
            done(Outcome::Finished { success, stdout, stderr });
        });
        job
    }

    /// Ends the run; `done` still comes, as a failure.
    pub fn kill(&self) {
        if let Some(child) = self.0.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            let _ = child.kill();
        }
    }
}

fn read_all(pipe: Option<impl Read>) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut bytes);
    }
    bytes
}

/// The last `count` lines yt-dlp printed, for the log.
pub fn last_lines(output: &[u8], count: usize) -> String {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<&str> = text.trim().lines().collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

/// The last line yt-dlp printed, without its "ERROR:", as the C++ app shows it.
pub fn last_line(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let line = text.trim().lines().last().unwrap_or_default().trim();
    line.strip_prefix("ERROR:").unwrap_or(line).trim().to_owned()
}
