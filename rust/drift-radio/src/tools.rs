//! The external programs Drift drives: mpv and yt-dlp, found beside the
//! executable first (the Windows bundle) and on `PATH` otherwise, as
//! `findTool` in `process.h`. On macOS Homebrew's folders come first, as an
//! app opened from Finder or the Dock has a `PATH` without them.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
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

/// The browsers yt-dlp can take a YouTube sign-in from: its name for each, and the one shown.
pub const BROWSERS: &[(&str, &str)] = &[
    ("firefox", "Firefox"),
    ("chrome", "Chrome"),
    ("chromium", "Chromium"),
    ("brave", "Brave"),
    ("edge", "Edge"),
    ("opera", "Opera"),
    ("vivaldi", "Vivaldi"),
    ("whale", "Whale"),
    ("safari", "Safari"),
];

/// How `browser` (yt-dlp's name) is shown; the name itself if it isn't one of [`BROWSERS`].
pub fn browser_name(browser: &str) -> &str {
    BROWSERS.iter().find(|(id, _)| *id == browser).map_or(browser, |(_, name)| name)
}

/// yt-dlp's options to sign in with `browser`'s cookies, none for an empty one.
/// With a YouTube Premium account yt-dlp then offers its 256 kbps formats.
pub fn cookie_args(browser: &str) -> Vec<String> {
    if browser.is_empty() { Vec::new() } else { vec!["--cookies-from-browser".into(), browser.into()] }
}

/// The browsers in [`BROWSERS`]' order whose profiles are where yt-dlp looks
/// for their cookies (`cookies.py`), so it can take a sign-in from them.
pub fn installed_browsers() -> Vec<&'static str> {
    BROWSERS.iter().map(|(id, _)| *id).filter(|id| browser_dirs(id).iter().any(|dir| dir.exists())).collect()
}

fn browser_dirs(browser: &str) -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = var("HOME").or_else(|| var("USERPROFILE"));
    let in_dir = |base: Option<PathBuf>, paths: &[&str]| -> Vec<PathBuf> {
        base.map(|base| paths.iter().map(|p| base.join(p)).collect()).unwrap_or_default()
    };
    if cfg!(windows) {
        let (local, roaming) = (var("LOCALAPPDATA"), var("APPDATA"));
        match browser {
            "firefox" => [
                in_dir(roaming, &[r"Mozilla\Firefox\Profiles"]),
                in_dir(local, &[r"Packages\Mozilla.Firefox_n80bbvh6b1yt2\LocalCache\Roaming\Mozilla\Firefox\Profiles"]),
            ]
            .concat(),
            "brave" => in_dir(local, &[r"BraveSoftware\Brave-Browser\User Data"]),
            "chrome" => in_dir(local, &[r"Google\Chrome\User Data"]),
            "chromium" => in_dir(local, &[r"Chromium\User Data"]),
            "edge" => in_dir(local, &[r"Microsoft\Edge\User Data"]),
            "opera" => in_dir(roaming, &[r"Opera Software\Opera Stable"]),
            "vivaldi" => in_dir(local, &[r"Vivaldi\User Data"]),
            "whale" => in_dir(local, &[r"Naver\Naver Whale\User Data"]),
            _ => Vec::new(),
        }
    } else if cfg!(target_os = "macos") {
        let support = home.clone().map(|home| home.join("Library/Application Support"));
        match browser {
            "firefox" => in_dir(support, &["Firefox/Profiles"]),
            "brave" => in_dir(support, &["BraveSoftware/Brave-Browser"]),
            "chrome" => in_dir(support, &["Google/Chrome"]),
            "chromium" => in_dir(support, &["Chromium"]),
            "edge" => in_dir(support, &["Microsoft Edge"]),
            "opera" => in_dir(support, &["com.operasoftware.Opera"]),
            "vivaldi" => in_dir(support, &["Vivaldi"]),
            "whale" => in_dir(support, &["Naver/Whale"]),
            "safari" => in_dir(
                home,
                &[
                    "Library/Containers/com.apple.Safari/Data/Library/Cookies/Cookies.binarycookies",
                    "Library/Cookies/Cookies.binarycookies",
                ],
            ),
            _ => Vec::new(),
        }
    } else {
        let config = var("XDG_CONFIG_HOME").or_else(|| home.clone().map(|home| home.join(".config")));
        match browser {
            "firefox" => [
                in_dir(config, &["mozilla/firefox"]),
                in_dir(
                    home,
                    &[
                        ".mozilla/firefox",
                        ".var/app/org.mozilla.firefox/config/mozilla/firefox",
                        ".var/app/org.mozilla.firefox/.mozilla/firefox",
                        "snap/firefox/common/.mozilla/firefox",
                    ],
                ),
            ]
            .concat(),
            "brave" => in_dir(config, &["BraveSoftware/Brave-Browser"]),
            "chrome" => in_dir(config, &["google-chrome"]),
            "chromium" => in_dir(config, &["chromium"]),
            "edge" => in_dir(config, &["microsoft-edge"]),
            "opera" => in_dir(config, &["opera"]),
            "vivaldi" => in_dir(config, &["vivaldi"]),
            "whale" => in_dir(config, &["naver-whale"]),
            _ => Vec::new(),
        }
    }
}

/// Why yt-dlp couldn't read the browser's cookies, if that is what a failed run printed.
/// It stops before going online then, with an error of its own; a site's errors name
/// their extractor ("ERROR: [youtube] …: Sign in to confirm you're not a bot").
pub fn cookie_error(stderr: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stderr);
    let errors: Vec<&str> = text.lines().filter_map(|line| line.trim().strip_prefix("ERROR:")).map(str::trim).collect();
    if errors.iter().any(|error| error.starts_with('[')) {
        return None;
    }
    errors
        .into_iter()
        .find(|error| {
            let error = error.to_lowercase();
            ["cookie", "dpapi", "keyring", "decrypt"].iter().any(|word| error.contains(word))
        })
        .map(str::to_owned)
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
pub struct Job(Arc<Mutex<Option<Running>>>);

struct Running {
    child: Child,
    /// On Windows yt-dlp.exe unpacks itself and runs as a second process, which killing
    /// the first one leaves going, holding its output open; the job ends both.
    #[cfg(windows)]
    tree: Option<tree::Tree>,
}

impl Job {
    /// Runs yt-dlp with `args` and calls `done` with how it ended, on its thread.
    pub fn ytdlp(args: Vec<String>, done: impl FnOnce(Outcome) + Send + 'static) -> Self {
        Self::ytdlp_lines(args, |_| {}, done)
    }

    /// The same, calling `line` with each line as yt-dlp prints it, all of them before `done`.
    pub fn ytdlp_lines(
        args: Vec<String>,
        line: impl FnMut(&str) + Send + 'static,
        done: impl FnOnce(Outcome) + Send + 'static,
    ) -> Self {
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
        #[cfg(windows)]
        let tree = tree::Tree::of(&child);
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(Running {
            child,
            #[cfg(windows)]
            tree,
        });
        thread::spawn(move || {
            let errors = thread::spawn(move || read_all(stderr));
            let stdout = read_lines(stdout, line);
            let stderr = errors.join().unwrap_or_default();
            let running = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            let success = running.and_then(|mut r| r.child.wait().ok()).is_some_and(|s| s.success());
            done(Outcome::Finished { success, stdout, stderr });
        });
        job
    }

    /// Ends the run; `done` still comes, as a failure.
    pub fn kill(&self) {
        if let Some(running) = self.0.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            #[cfg(windows)]
            if let Some(tree) = &running.tree {
                tree.kill();
            }
            let _ = running.child.kill();
        }
    }
}

/// A Windows job holding a process and every process it starts, so they end together.
#[cfg(windows)]
#[allow(unsafe_code)]
mod tree {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
        TerminateJobObject,
    };

    pub struct Tree(HANDLE);

    // SAFETY: a job handle can be used and closed from any thread.
    unsafe impl Send for Tree {}

    impl Tree {
        /// Puts `child`, and what it starts from now on, in a job that ends with its handle.
        pub fn of(child: &Child) -> Option<Self> {
            // SAFETY: no security attributes and no name, as CreateJobObjectW allows.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return None;
            }
            // Owned from here, so closed on every way out.
            let tree = Self(job);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).ok()?;
            // SAFETY: the job is open; the information is a local of the size given, read during the call only.
            let set = unsafe {
                SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const info).cast(), size)
            };
            // SAFETY: both handles are open: the job here, the process by the Child that owns it.
            if set == 0 || unsafe { AssignProcessToJobObject(job, child.as_raw_handle()) } == 0 {
                return None;
            }
            Some(tree)
        }

        /// Ends every process in the job.
        pub fn kill(&self) {
            // SAFETY: the job is open until drop.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            // SAFETY: the job was opened by CreateJobObjectW and is closed once; what is left in it ends.
            unsafe {
                CloseHandle(self.0);
            }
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

/// Reads all of `pipe`, calling `line` with each line as it comes, without its line break.
fn read_lines(pipe: Option<impl Read>, mut line: impl FnMut(&str)) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Some(pipe) = pipe {
        let mut pipe = BufReader::new(pipe);
        let mut start = 0;
        while pipe.read_until(b'\n', &mut bytes).is_ok_and(|read| read > 0) {
            line(String::from_utf8_lossy(&bytes[start..]).trim_end());
            start = bytes.len();
        }
    }
    bytes
}

/// The stream link in what a resolve printed, empty if there is none.
pub fn stream_link(stdout: &[u8]) -> String {
    let text = String::from_utf8_lossy(stdout);
    text.lines().map(str::trim).find(|line| line.starts_with("http")).unwrap_or_default().to_owned()
}

/// The last `count` lines yt-dlp printed, for the log.
pub fn last_lines(output: &[u8], count: usize) -> String {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<&str> = text.trim().lines().collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

/// What yt-dlp's last error says, without "ERROR:" and the "[youtube] <id>:" it names
/// the video with: "The page needs to be reloaded." The last line if it printed no error.
pub fn site_error(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let Some(error) = text.lines().filter_map(|line| line.trim().strip_prefix("ERROR:")).map(str::trim).next_back()
    else {
        return last_line(stderr);
    };
    let Some((_, rest)) = error.strip_prefix('[').and_then(|e| e.split_once("] ")) else { return error.to_owned() };
    match rest.split_once(": ") {
        Some((id, message)) if !id.contains(' ') && !message.is_empty() => message.to_owned(),
        _ => rest.to_owned(),
    }
}

/// True if yt-dlp didn't get through to YouTube, or YouTube had trouble of its own, so the same run may
/// work in a while. yt-dlp names the cause in English, whatever language the system's own error is in:
/// "(caused by TransportError(…))", against "(caused by <HTTPError 404: Not Found>)" for a bad link.
pub fn unreachable(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr);
    text.lines()
        .filter(|line| line.trim_start().starts_with("ERROR:"))
        .filter_map(|line| line.rsplit_once("(caused by "))
        .any(|(_, cause)| {
            ["TransportError(", "ProxyError(", "IncompleteRead", "<IncompleteRead", "<HTTPError 5"]
                .iter()
                .any(|known| cause.starts_with(known))
        })
}

/// True if yt-dlp failed because YouTube plays the video only to signed-in adults, so mpv's try at
/// its page would fail the same way.
pub fn age_restricted(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_lowercase();
    text.lines()
        .filter(|line| line.trim_start().starts_with("error:"))
        .any(|line| line.contains("confirm your age") || line.contains("age-restricted"))
}

/// True if yt-dlp's error is one it gives once YouTube has changed and it hasn't caught up,
/// which a newer yt-dlp fixes: rather than a video's own trouble (private, gone, region-locked,
/// a bot check), it can't get at any of the formats, or asks to be updated itself
/// ("Confirm you are on the latest version using yt-dlp -U").
pub fn ytdlp_outdated(stderr: &[u8]) -> bool {
    const SIGNS: &[&str] = &[
        "the page needs to be reloaded",
        "latest version using yt-dlp -u",
        "signature extraction failed",
        "nsig extraction failed",
        "challenge solving failed",
        "requested format is not available",
        "only images are available",
    ];
    let text = String::from_utf8_lossy(stderr).to_lowercase();
    text.lines()
        .filter(|line| line.trim_start().starts_with("error:"))
        .any(|line| SIGNS.iter().any(|s| line.contains(s)))
}

/// On Windows, the yt-dlp that came with Drift, beside `drift.exe`: in a folder the user owns
/// (the installer's is per user, and the zip's is wherever it was unpacked), so it can update
/// itself. None elsewhere, where yt-dlp is Homebrew's or the system's and updated with them.
pub fn own_ytdlp() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let path = std::env::current_exe().ok()?.parent()?.join("yt-dlp.exe");
    path.is_file().then_some(path)
}

/// How `yt-dlp -U` went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YtdlpUpdate {
    /// Updated, to this version.
    Updated(String),
    /// It is the latest already.
    UpToDate,
    /// It couldn't: why, as yt-dlp put it.
    Failed(String),
}

/// What a `yt-dlp -U` run said: "Updated yt-dlp to stable@2026.12.06 from yt-dlp/yt-dlp",
/// "yt-dlp is up to date (stable@2026.12.06 from yt-dlp/yt-dlp)", or an error (exit 1).
pub fn update_result(outcome: &Outcome) -> YtdlpUpdate {
    let Outcome::Finished { success, stdout, stderr } = outcome else {
        return YtdlpUpdate::Failed("couldn't start it".into());
    };
    let text = String::from_utf8_lossy(stdout);
    if let Some(label) = text.lines().find_map(|line| line.trim().strip_prefix("Updated yt-dlp to ")) {
        let label = label.split_whitespace().next().unwrap_or_default();
        return YtdlpUpdate::Updated(label.rsplit('@').next().unwrap_or(label).to_owned());
    }
    if *success && text.lines().any(|line| line.contains("yt-dlp is up to date")) {
        return YtdlpUpdate::UpToDate;
    }
    YtdlpUpdate::Failed(site_error(stderr))
}

/// Runs `yt-dlp -U` on [`own_ytdlp`] and waits for it; None without one.
pub fn update_own_ytdlp() -> Option<YtdlpUpdate> {
    let path = own_ytdlp()?;
    let (send, receive) = std::sync::mpsc::channel();
    let _job = Job::ytdlp(vec!["-U".into()], move |outcome| {
        let _ = send.send(outcome);
    });
    let result = receive.recv().map_or(YtdlpUpdate::Failed(String::new()), |outcome| update_result(&outcome));
    if matches!(result, YtdlpUpdate::Updated(_)) {
        // yt-dlp leaves the old copy to a `del` it starts as it exits, which its job ends along with it.
        let _ = std::fs::remove_file(path.with_extension("exe.old"));
    }
    Some(result)
}

/// The command that updates the yt-dlp Drift runs, for the window to show.
pub fn ytdlp_update_command() -> String {
    let found = find("yt-dlp");
    let path = if found.is_absolute() { Some(found) } else { on_path(&found) };
    let Some(path) = path else { return update_command(Path::new("yt-dlp"), false, false) };
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| path.parent() == Some(dir)));
    update_command(&path, beside.unwrap_or(false), Path::new("/usr/bin/pacman").exists())
}

/// How yt-dlp at `path` is updated: by Homebrew or pacman if it came from them, as either
/// refuses `yt-dlp -U`, and by itself otherwise; the copy beside Drift (Windows' and the
/// portable zip's) by its full path, as it isn't on `PATH`; Windows' installs it per user,
/// where it can update itself.
pub fn update_command(path: &Path, beside_drift: bool, pacman: bool) -> String {
    if cfg!(target_os = "macos") && HOMEBREW.iter().any(|dir| path.starts_with(dir)) {
        return "brew upgrade yt-dlp".into();
    }
    if !cfg!(windows) && pacman && path.starts_with("/usr") && !path.starts_with("/usr/local") {
        return "sudo pacman -Syu yt-dlp".into();
    }
    if beside_drift {
        // PowerShell, Windows' own terminal, runs a quoted path only after "&".
        let call = if cfg!(windows) { "& " } else { "" };
        return format!("{call}\"{}\" -U", path.display());
    }
    "yt-dlp -U".into()
}

/// Where `file` is on `PATH`, as the system would run it.
fn on_path(file: &Path) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(file)).find(|path| path.is_file())
}

/// The last line yt-dlp printed, without its "ERROR:", as the C++ app shows it.
pub fn last_line(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let line = text.trim().lines().last().unwrap_or_default().trim();
    line.strip_prefix("ERROR:").unwrap_or(line).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_a_newer_yt_dlp_fixes() {
        assert!(ytdlp_outdated(b"ERROR: [youtube] a: The page needs to be reloaded.\n"));
        assert!(ytdlp_outdated(b"ERROR: [youtube] a: Requested format is not available. Use --list-formats\n"));
        assert!(ytdlp_outdated(
            b"ERROR: [youtube] a: Something broke; please report this issue on https://github.com/yt-dlp/yt-dlp/issues?q= , \
              filling out the appropriate issue template. Confirm you are on the latest version using yt-dlp -U\n"
        ));
        assert!(!ytdlp_outdated(b"ERROR: [youtube] a: Video unavailable\n"));
        assert!(!ytdlp_outdated(b"ERROR: [youtube] a: Sign in to confirm you're not a bot.\n"));
        assert!(!ytdlp_outdated(b"ERROR: Failed to decrypt with DPAPI\n"));
        // Only its errors count, not a line of the video's description it echoed.
        assert!(!ytdlp_outdated(b"the page needs to be reloaded\n"));
    }

    #[test]
    fn knows_a_lost_connection_from_a_bad_link() {
        // As yt-dlp prints them, the system's own words in its code page.
        assert!(unreachable(
            b"ERROR: [youtube:tab] PLx: Unable to download API page: Failed to establish a new connection: [WinError \
              10061] \xcf\xee\xe4 (caused by TransportError('[WinError 10061] \xcf\xee\xe4'))\nnull\n"
        ));
        assert!(unreachable(b"ERROR: [youtube:tab] PLx: x (caused by <HTTPError 503: Service Unavailable>)\n"));
        assert!(!unreachable(
            b"ERROR: [youtube:tab] PLx: Unable to download API page: HTTP Error 400: Bad Request (caused by \
              <HTTPError 400: Bad Request>)\nnull\n"
        ));
        assert!(!unreachable(b"ERROR: [youtube:tab] PLx: The playlist does not exist.\n"));
        // What another try doesn't mend.
        assert!(!unreachable(b"ERROR: [youtube:tab] PLx: Failed to parse JSON (caused by JSONDecodeError('x'))\n"));
    }

    #[test]
    fn what_yt_dlp_u_said() {
        let run = |success: bool, stdout: &str, stderr: &str| Outcome::Finished {
            success,
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        };
        let updated = run(
            true,
            "Current version: stable@2026.10.26 from yt-dlp/yt-dlp\nLatest version: stable@2026.12.06 from \
             yt-dlp/yt-dlp\nCurrent Build Hash: 0a1b\nUpdating to stable@2026.12.06 from yt-dlp/yt-dlp ...\n\
             Updated yt-dlp to stable@2026.12.06 from yt-dlp/yt-dlp\n",
            "",
        );
        assert_eq!(update_result(&updated), YtdlpUpdate::Updated("2026.12.06".into()));
        let latest = run(
            true,
            "Latest version: stable@2026.12.06 from yt-dlp/yt-dlp\nyt-dlp is up to date (stable@2026.12.06 from \
             yt-dlp/yt-dlp)\n",
            "",
        );
        assert_eq!(update_result(&latest), YtdlpUpdate::UpToDate);
        let refused = run(false, "", "ERROR: Unable to obtain version info (HTTP Error 403: rate limit exceeded)\n");
        assert_eq!(
            update_result(&refused),
            YtdlpUpdate::Failed("Unable to obtain version info (HTTP Error 403: rate limit exceeded)".into())
        );
        assert!(matches!(update_result(&Outcome::FailedToStart), YtdlpUpdate::Failed(_)));
    }

    #[test]
    fn site_errors_lose_the_extractor_and_the_id() {
        assert_eq!(
            site_error(b"ERROR: [youtube] 4TMd-FESjDA: The page needs to be reloaded.\n"),
            "The page needs to be reloaded."
        );
        assert_eq!(site_error(b"WARNING: x\nERROR: Failed to decrypt with DPAPI\n"), "Failed to decrypt with DPAPI");
        assert_eq!(site_error(b"something\n"), "something");
    }

    #[test]
    fn age_restriction_is_told_from_other_sign_ins() {
        assert!(age_restricted(
            b"ERROR: [youtube] tRAmPLYjbGg: Sign in to confirm your age. This video may be inappropriate for some users.\n"
        ));
        assert!(!age_restricted(b"ERROR: [youtube] a: Sign in to confirm you\xe2\x80\x99re not a bot.\n"));
        assert!(!age_restricted(
            b"WARNING: [youtube] a: This video is age-restricted\nERROR: [youtube] a: Private video\n"
        ));
    }

    #[test]
    fn lines_come_one_by_one_and_whole() {
        let mut lines = Vec::new();
        let text = b"id opus 144\r\nhttps://a/b\n\nlast";
        assert_eq!(read_lines(Some(&text[..]), |line| lines.push(line.to_owned())), text);
        assert_eq!(lines, ["id opus 144", "https://a/b", "", "last"]);
    }

    #[test]
    fn the_stream_link_follows_the_format() {
        assert_eq!(stream_link(b"opus 128\r\nhttps://stream/a\r\n"), "https://stream/a");
        assert_eq!(stream_link(b"opus 128\n"), "");
    }

    #[test]
    fn yt_dlp_is_updated_as_it_was_installed() {
        assert_eq!(update_command(Path::new("yt-dlp"), false, false), "yt-dlp -U");
        if cfg!(target_os = "linux") {
            assert_eq!(update_command(Path::new("/usr/bin/yt-dlp"), false, true), "sudo pacman -Syu yt-dlp");
            assert_eq!(update_command(Path::new("/usr/bin/yt-dlp"), false, false), "yt-dlp -U");
            assert_eq!(update_command(Path::new("/home/u/.local/bin/yt-dlp"), false, true), "yt-dlp -U");
            assert_eq!(update_command(Path::new("/opt/drift/yt-dlp"), true, true), "\"/opt/drift/yt-dlp\" -U");
        }
        if cfg!(windows) {
            let path = Path::new(r"C:\Users\u\AppData\Local\Programs\Drift\yt-dlp.exe");
            assert_eq!(update_command(path, true, false), format!("& \"{}\" -U", path.display()));
        }
    }
}
