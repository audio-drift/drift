//! Drift's releases on GitHub, followed as `updater.cpp` does for the C++
//! app. A copy put there by the Windows installer downloads the newer
//! installer in the background, checks it against the SHA-256 GitHub
//! publishes for it and runs it when asked, or at the next launch; a
//! Drift.app on macOS swaps itself for the one in the newer disk image.
//! Anything else (the portable zip, a package) only says that a newer
//! version is out, with a link to its page.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{settings, tools};

const LATEST: &str = "https://api.github.com/repos/audio-drift/drift/releases/latest";
/// Anything a release points to outside of this is ignored.
const RELEASES: &str = "https://github.com/audio-drift/drift/releases/";
/// The asset this platform updates from.
const INSTALLER: &str = if cfg!(target_os = "macos") { "Drift-macos.dmg" } else { "Drift-setup-x64.exe" };

/// How often releases are looked for: Drift stays in the tray for days.
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// A download still going after this is worth a link to the release page meanwhile.
const SLOW: Duration = Duration::from_secs(60);

/// How long to wait for the next look, after this many in a row came to nothing: a minute, as Drift
/// may start with Windows before the network is up, then four times as long each time, up to an hour.
fn next_look(failures: u32) -> Duration {
    match failures {
        0 => EVERY,
        n => Duration::from_secs(4u64.saturating_pow(n - 1).min(60) * 60),
    }
}

/// Waits by the clock on the wall: a long sleep doesn't count the time the computer itself slept.
fn wait(time: Duration) {
    let start = SystemTime::now();
    // A clock set back ends the wait.
    while let Some(left) = start.elapsed().ok().and_then(|elapsed| time.checked_sub(elapsed)).filter(|d| !d.is_zero()) {
        thread::sleep(left.min(Duration::from_secs(60)));
    }
}

/// A release as GitHub's API describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Release {
    /// "0.4.0", from the tag, digits and dots only.
    pub version: String,
    /// Its page, or the latest release's.
    pub page: String,
    /// The installer's download link, empty if there is none to trust.
    pub installer: String,
    /// The installer's SHA-256, lowercase hex.
    pub sha256: String,
}

/// The numbers of a version, up to the first thing that isn't one, as `QVersionNumber::fromString` reads it.
pub(crate) fn version_numbers(text: &str) -> Vec<u64> {
    let mut numbers = Vec::new();
    for part in text.split('.') {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        let Ok(number) = digits.parse() else { break };
        numbers.push(number);
        if digits.len() != part.len() {
            break;
        }
    }
    numbers
}

fn normalized(text: &str) -> Vec<u64> {
    let mut numbers = version_numbers(text);
    while numbers.last() == Some(&0) {
        numbers.pop();
    }
    numbers
}

/// True if `candidate` is a version later than `current`.
pub(crate) fn is_newer(candidate: &str, current: &str) -> bool {
    !version_numbers(candidate).is_empty() && normalized(candidate) > normalized(current)
}

/// Reads GitHub's answer for the latest release.
fn parse_release(json: &[u8]) -> Release {
    let object: Value = serde_json::from_slice(json).unwrap_or(Value::Null);
    let tag = object["tag_name"].as_str().unwrap_or_default();
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    // Through the numbers alone, as the version ends up in a file name.
    let version = version_numbers(tag).iter().map(u64::to_string).collect::<Vec<_>>().join(".");
    let page = object["html_url"].as_str().filter(|p| p.starts_with(RELEASES));
    let mut release = Release {
        version,
        page: page.map_or_else(|| format!("{RELEASES}latest"), str::to_owned),
        ..Release::default()
    };
    if let Some((installer, sha256)) = asset(&object, RELEASES, INSTALLER) {
        release.installer = installer;
        release.sha256 = sha256;
    }
    release
}

/// The download link of the file `name` in a release as GitHub's API describes it, and its SHA-256
/// in lowercase hex: none unless the link is under `site` and GitHub says the hash.
pub(crate) fn asset(release: &Value, site: &str, name: &str) -> Option<(String, String)> {
    release["assets"].as_array()?.iter().find_map(|asset| {
        let url = asset["browser_download_url"].as_str().unwrap_or_default();
        if !url.starts_with(site) || asset["name"] != name {
            return None;
        }
        // GitHub hashes every uploaded asset itself: "sha256:<hex>".
        let digest = asset["digest"].as_str().unwrap_or_default().to_ascii_lowercase();
        let hex = digest.strip_prefix("sha256:").filter(|h| h.len() == 64)?;
        Some((url.to_owned(), hex.to_owned()))
    })
}

fn hash_of(path: &Path) -> Option<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(path).ok()?, &mut hash).ok()?;
    Some(hex(&hash.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Drift.app, from Drift.app/Contents/MacOS/drift.
fn bundle() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.parent()?.parent()?.to_path_buf())
}

/// Only a copy the installer put there can be updated by running the
/// installer again; on macOS, a Drift.app in a folder Drift may write to.
fn installed() -> bool {
    if cfg!(windows) {
        tools::own_dir().is_some_and(|dir| dir.join("unins000.exe").is_file())
    } else if cfg!(target_os = "macos") {
        bundle().is_some_and(|app| {
            app.extension().is_some_and(|e| e == "app")
                && app.parent().and_then(|dir| dir.metadata().ok()).is_some_and(|m| !m.permissions().readonly())
        })
    } else {
        false
    }
}

/// Starts the installer, or on macOS the script that swaps Drift.app once this Drift has quit.
fn run_installer(path: &Path) -> std::io::Result<std::process::Child> {
    if cfg!(target_os = "macos") {
        const SCRIPT: &str = r#"
while kill -0 "$3" 2>/dev/null; do sleep 0.2; done
mount=$(mktemp -d) && hdiutil attach -nobrowse -readonly -mountpoint "$mount" "$1" >/dev/null &&
    rm -rf "$2.new" && ditto "$mount/Drift.app" "$2.new" && rm -rf "$2" && mv "$2.new" "$2"
hdiutil detach "$mount" >/dev/null
rm -rf "$2.new" "$mount"
open "$2"
"#;
        let app = bundle().unwrap_or_default();
        std::process::Command::new("/bin/sh")
            .args(["-c", SCRIPT, "sh"])
            .arg(path)
            .arg(app)
            .arg(std::process::id().to_string())
            .spawn()
    } else {
        // /SILENT leaves only the progress window; /RELAUNCH is drift.iss's own and starts Drift again.
        std::process::Command::new(path).args(["/SILENT", "/NORESTART", "/RELAUNCH=1"]).spawn()
    }
}

/// Opens a web page in the browser.
pub fn open_url(url: &str) {
    let mut command = if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else {
        std::process::Command::new("xdg-open")
    };
    let _ = command.arg(url).spawn();
}

/// What the window and the tray show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    /// The newer version on offer; empty while there is nothing to show.
    pub version: String,
    /// Its installer is downloaded and verified, so [`Updater::install`] runs it.
    pub ready: bool,
}

/// Why a file wasn't downloaded.
pub(crate) enum DownloadError {
    /// The connection failed, and may work the next minute.
    Network(String),
    /// The file is wrong or can't be written: no use getting all of it again soon.
    File(String),
}

impl DownloadError {
    /// What went wrong.
    pub(crate) fn why(&self) -> &str {
        let (Self::Network(why) | Self::File(why)) = self;
        why
    }
}

/// Downloads `url` to `path`, given `limit` to do so, and checks the file against `sha256`;
/// `each` is called after every piece of it.
pub(crate) fn download(
    url: &str,
    user_agent: &str,
    limit: Duration,
    path: &Path,
    sha256: &str,
    mut each: impl FnMut(),
) -> Result<(), DownloadError> {
    let file_error = |e: std::io::Error| DownloadError::File(e.to_string());
    // Written under another name, so a download cut short leaves nothing at `path`.
    let part = path.with_extension("part");
    let fetched = (|| {
        let mut response = crate::net::get(url, user_agent, limit).map_err(DownloadError::Network)?;
        let mut file = File::create(&part).map_err(file_error)?;
        let mut body = response.body_mut().with_config().limit(1 << 30).reader();
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 1 << 16];
        loop {
            let read = body.read(&mut buffer).map_err(|e| DownloadError::Network(e.to_string()))?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
            file.write_all(&buffer[..read]).map_err(file_error)?;
            each();
        }
        drop(file);
        if hex(&hash.finalize()) != sha256 {
            return Err(DownloadError::File("it isn't the file GitHub has the hash of".into()));
        }
        std::fs::rename(&part, path).map_err(file_error)
    })();
    if fetched.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    fetched
}

#[derive(Default)]
struct State {
    offer: Offer,
    /// The release on offer, and its installer if that is ready.
    release: Release,
    path: PathBuf,
}

/// Follows the releases.
#[derive(Clone)]
pub struct Updater {
    version: &'static str,
    settings: settings::Shared,
    state: Arc<Mutex<State>>,
    changed: Arc<dyn Fn(&Offer) + Send + Sync>,
}

impl Updater {
    /// An updater for this `version` of Drift, which calls `changed` from its thread when the offer changes.
    pub fn new(
        version: &'static str,
        settings: settings::Shared,
        changed: impl Fn(&Offer) + Send + Sync + 'static,
    ) -> Self {
        Self { version, settings, state: Arc::default(), changed: Arc::new(changed) }
    }

    /// Looks five seconds from now, out of the way of the window and the first track, then every few
    /// hours, and sooner after a look that failed.
    pub fn start(&self) {
        let updater = self.clone();
        let _ = thread::Builder::new().name("updater".into()).spawn(move || {
            thread::sleep(Duration::from_secs(5));
            let mut failures = 0;
            loop {
                failures = if updater.check() { 0 } else { failures + 1 };
                wait(next_look(failures));
            }
        });
    }

    /// The offer now.
    #[cfg(test)]
    fn offer(&self) -> Offer {
        self.lock().offer.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn user_agent(&self) -> String {
        format!("drift/{}", self.version)
    }

    /// Runs an update downloaded by an earlier run and waits for it. True
    /// means the installer is taking over and Drift should exit; false also
    /// when it gave up (a refused UAC prompt), and this launch goes on.
    pub fn install_pending(&self) -> bool {
        let (version, path, expected, attempted) = {
            let s = self.settings.lock();
            (
                s.string("update/version"),
                s.string("update/installer"),
                s.string("update/sha256"),
                s.string("update/attempted"),
            )
        };
        if version.is_empty() {
            return false;
        }
        let forget = || {
            let _ = std::fs::remove_file(&path);
            self.settings.lock().remove("update");
            false
        };
        // Already installed, by the button or by hand.
        if !is_newer(&version, self.version) {
            return forget();
        }
        // One try per version: if its installer failed, Drift still has to start.
        if attempted == version || !installed() {
            return false;
        }
        if expected.is_empty() || hash_of(Path::new(&path)).as_deref() != Some(expected.as_str()) {
            return forget();
        }
        self.settings.lock().set("update/attempted", version.as_str());
        match run_installer(Path::new(&path)) {
            // The macOS script waits for Drift to quit; the installer closes Drift itself to replace it.
            Ok(_) if cfg!(target_os = "macos") => true,
            Ok(mut child) => {
                let _ = child.wait();
                false
            }
            Err(_) => false,
        }
    }

    /// Asks GitHub for the latest release and gets its installer, on the calling thread.
    /// False if that failed on the way and is worth another try soon.
    fn check(&self) -> bool {
        let release = match crate::net::get_whole(LATEST, &self.user_agent(), Duration::from_secs(30)) {
            Ok(json) => parse_release(&json),
            Err(e) => {
                crate::log::note("update", &format!("couldn't look for a newer Drift: {e}"));
                return false;
            }
        };
        if release.version.is_empty() {
            crate::log::note("update", "GitHub's answer names no release");
            return false;
        }
        self.found(release, installed(), |release, path| self.download(release, path))
    }

    /// Offers `release` if it is newer, with its installer if this copy can update itself (`installed`).
    fn found(
        &self,
        release: Release,
        installed: bool,
        download: impl FnOnce(&Release, &Path) -> Result<(), DownloadError>,
    ) -> bool {
        if !is_newer(&release.version, self.version) {
            crate::log::note("update", &format!("{} is the latest release", release.version));
            return true;
        }
        {
            let state = self.lock();
            if state.offer.ready && state.release.version == release.version {
                return true;
            }
        }
        if !installed {
            crate::log::note("update", &format!("{} is out", release.version));
            self.offer_release(&release, None);
            return true;
        }
        if release.installer.is_empty() {
            // Its files are uploaded after the release is made.
            crate::log::note("update", &format!("{} is out, its installer isn't there yet", release.version));
            self.offer_release(&release, None);
            return false;
        }
        let path = std::env::temp_dir().join(format!("Drift-{}-{INSTALLER}", release.version));
        // Downloaded and checked by an earlier run; install() checks it once more.
        let known = {
            let s = self.settings.lock();
            s.string("update/installer") == path.to_string_lossy() && s.string("update/sha256") == release.sha256
        };
        if !known || !path.is_file() {
            crate::log::note("update", &format!("{} is out, downloading it", release.version));
            if let Err(e) = download(&release, &path) {
                crate::log::note("update", &format!("couldn't download {}: {}", release.version, e.why()));
                self.offer_release(&release, None);
                return matches!(e, DownloadError::File(_));
            }
            let mut s = self.settings.lock();
            // The installer of a version that was never installed.
            let previous = s.string("update/installer");
            if !previous.is_empty() && Path::new(&previous) != path {
                let _ = std::fs::remove_file(previous);
            }
            let record = vec![
                ("update/version", release.version.as_str().into()),
                ("update/installer", path.to_string_lossy().as_ref().into()),
                ("update/sha256", release.sha256.as_str().into()),
            ];
            s.update(record, &[]);
        }
        crate::log::note("update", &format!("{} is ready to install", release.version));
        self.offer_release(&release, Some(path));
        true
    }

    /// Downloads the installer to `path` and checks it.
    fn download(&self, release: &Release, path: &Path) -> Result<(), DownloadError> {
        let started = Instant::now();
        let mut slow = false;
        let limit = Duration::from_secs(30 * 60);
        download(&release.installer, &self.user_agent(), limit, path, &release.sha256, || {
            if !slow && started.elapsed() > SLOW {
                slow = true;
                self.offer_release(release, None);
            }
        })
    }

    /// Offers `release`: to install it from `installer`, or without one its page. An installer
    /// on offer already isn't given up for a page.
    fn offer_release(&self, release: &Release, installer: Option<PathBuf>) {
        let offer = Offer { version: release.version.clone(), ready: installer.is_some() };
        {
            let mut state = self.lock();
            if state.offer == offer || (state.offer.ready && !offer.ready) {
                return;
            }
            state.offer = offer.clone();
            state.release = release.clone();
            state.path = installer.unwrap_or_default();
        }
        (self.changed)(&offer);
    }

    /// The installer on offer is no good: its page is offered instead.
    fn withdraw_installer(&self, release: &Release) {
        self.lock().offer = Offer::default();
        self.offer_release(release, None);
    }

    /// The button: runs the installer, or opens the release page. True means Drift should quit now.
    pub fn install(&self) -> bool {
        let (offer, release, path) = {
            let state = self.lock();
            (state.offer.clone(), state.release.clone(), state.path.clone())
        };
        if offer.version.is_empty() {
            return false;
        }
        if !offer.ready {
            open_url(&release.page);
            return false;
        }
        if hash_of(&path).as_deref() != Some(release.sha256.as_str()) {
            let _ = std::fs::remove_file(&path);
            self.withdraw_installer(&release);
            return false;
        }
        self.settings.lock().set("update/attempted", release.version.as_str());
        match run_installer(&path) {
            Ok(_) => true,
            Err(e) => {
                crate::log::note("update", &format!("couldn't run the installer: {e}"));
                self.withdraw_installer(&release);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_github_release() {
        let site = "https://github.com/audio-drift/drift/releases";
        let json = format!(
            r#"{{"tag_name": "v0.4.0", "html_url": "{site}/tag/v0.4.0", "assets": [
                {{"name": "{INSTALLER}", "digest": "sha256:{}", "browser_download_url": "{site}/download/v0.4.0/{INSTALLER}"}},
                {{"name": "Drift-windows-x64.zip", "digest": "sha256:00", "browser_download_url": "{site}/download/v0.4.0/Drift-windows-x64.zip"}}
            ]}}"#,
            "A".repeat(64)
        );
        let release = parse_release(json.as_bytes());
        assert_eq!(release.version, "0.4.0");
        assert!(release.page.ends_with("/tag/v0.4.0"));
        assert!(release.installer.ends_with(&format!("/v0.4.0/{INSTALLER}")));
        assert_eq!(release.sha256, "a".repeat(64));

        // Nothing is downloaded from outside Drift's own releases, and a tag never becomes a path.
        let odd = format!(
            r#"{{"tag_name": "v1.0/../evil", "html_url": "https://example.com/", "assets": [
                {{"name": "{INSTALLER}", "digest": "sha256:{}", "browser_download_url": "https://example.com/{INSTALLER}"}}
            ]}}"#,
            "a".repeat(64)
        );
        let odd = parse_release(odd.as_bytes());
        assert_eq!(odd.version, "1.0");
        assert!(odd.installer.is_empty());
        assert_eq!(odd.page, "https://github.com/audio-drift/drift/releases/latest");
        assert!(parse_release(b"rate limited").version.is_empty());

        // Without GitHub's hash of it the installer isn't taken.
        let unhashed = format!(
            r#"{{"tag_name": "v0.4.0", "assets": [{{"name": "{INSTALLER}", "browser_download_url": "{site}/download/v0.4.0/{INSTALLER}"}}]}}"#
        );
        assert!(parse_release(unhashed.as_bytes()).installer.is_empty());
    }

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.4.0", "0.3.0"));
        assert!(is_newer("0.10.0", "0.9.1"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.3", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(!is_newer("", "0.3.0"));
    }

    fn release(version: &str) -> Release {
        Release { version: version.into(), page: "page".into(), installer: "link".into(), sha256: "0".repeat(64) }
    }

    /// An updater at 0.3.0, and the offers it made.
    fn updater() -> (Updater, Arc<Mutex<Vec<Offer>>>) {
        let offers = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&offers);
        let settings = settings::Shared::new(settings::Settings::in_memory());
        let updater = Updater::new("0.3.0", settings, move |offer| {
            seen.lock().unwrap().push(offer.clone());
        });
        (updater, offers)
    }

    #[test]
    fn a_failed_download_still_offers_the_release() {
        let (updater, offers) = updater();
        assert!(!updater.found(release("99.0.1"), true, |_, _| Err(DownloadError::Network("timeout".into()))));
        assert_eq!(*offers.lock().unwrap(), [Offer { version: "99.0.1".into(), ready: false }]);
        // The next try gets it.
        assert!(updater.found(release("99.0.1"), true, |_, _| Ok(())));
        assert_eq!(updater.offer(), Offer { version: "99.0.1".into(), ready: true });
        {
            let s = updater.settings.lock();
            assert_eq!(s.string("update/version"), "99.0.1");
            assert!(s.string("update/installer").ends_with(&format!("Drift-99.0.1-{INSTALLER}")));
            assert_eq!(s.string("update/sha256"), "0".repeat(64));
        }
        // Already waiting for the button.
        assert!(updater.found(release("99.0.1"), true, |_, _| panic!("downloaded again")));
        // A newer one that can't be had yet doesn't take that away.
        assert!(!updater.found(release("99.0.2"), true, |_, _| Err(DownloadError::Network("timeout".into()))));
        assert!(!updater.found(Release { installer: String::new(), ..release("99.0.2") }, true, |_, _| Ok(())));
        assert_eq!(updater.offer(), Offer { version: "99.0.1".into(), ready: true });
        assert!(updater.found(release("99.0.2"), true, |_, _| Ok(())));
        assert_eq!(updater.offer(), Offer { version: "99.0.2".into(), ready: true });
    }

    #[test]
    fn a_wrong_installer_is_not_downloaded_over_and_over() {
        let (updater, offers) = updater();
        assert!(updater.found(release("99.0.1"), true, |_, _| Err(DownloadError::File("wrong hash".into()))));
        assert_eq!(*offers.lock().unwrap(), [Offer { version: "99.0.1".into(), ready: false }]);
    }

    #[test]
    fn a_copy_that_cannot_update_itself_gets_the_page() {
        let (updater, offers) = updater();
        assert!(updater.found(release("0.3.0"), false, |_, _| panic!("not newer")));
        assert!(offers.lock().unwrap().is_empty());
        assert!(updater.found(release("99.0.1"), false, |_, _| panic!("not installed")));
        assert_eq!(*offers.lock().unwrap(), [Offer { version: "99.0.1".into(), ready: false }]);
    }

    #[test]
    fn a_failed_look_is_repeated_soon() {
        let minutes = |failures| next_look(failures).as_secs() / 60;
        assert_eq!([0, 1, 2, 3, 4, 100].map(minutes), [360, 1, 4, 16, 60, 60]);
    }

    #[test]
    fn forgets_an_installed_update() {
        let settings = settings::Shared::new(settings::Settings::in_memory());
        let path = std::env::temp_dir().join(format!("Drift-setup-0.4.0-{}.exe", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        {
            let mut s = settings.lock();
            s.set("update/version", "0.4.0");
            s.set("update/installer", path.to_string_lossy().as_ref());
            s.set("update/attempted", "0.4.0");
        }
        // Tried once already: kept for the button, not run again at launch.
        let older = Updater::new("0.3.0", settings.clone(), |_| {});
        assert!(!older.install_pending());
        assert!(path.exists());
        assert_eq!(settings.lock().string("update/version"), "0.4.0");

        let current = Updater::new("0.4.0", settings.clone(), |_| {});
        assert!(!current.install_pending());
        assert!(!path.exists());
        assert!(!settings.lock().contains("update/version"));
        assert!(!settings.lock().contains("update/attempted"));
    }
}
