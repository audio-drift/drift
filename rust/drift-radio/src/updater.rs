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
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::settings;

const LATEST: &str = "https://api.github.com/repos/audio-drift/drift/releases/latest";
/// Anything a release points to outside of this is ignored.
const RELEASES: &str = "https://github.com/audio-drift/drift/releases/";
/// The asset this platform updates from.
pub const INSTALLER: &str = if cfg!(target_os = "macos") { "Drift-macos.dmg" } else { "Drift-setup-x64.exe" };

/// A release as GitHub's API describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Release {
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
pub fn version_numbers(text: &str) -> Vec<u64> {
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
pub fn is_newer(candidate: &str, current: &str) -> bool {
    !version_numbers(candidate).is_empty() && normalized(candidate) > normalized(current)
}

/// Reads GitHub's answer for the latest release.
pub fn parse_release(json: &[u8]) -> Release {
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
    for asset in object["assets"].as_array().into_iter().flatten() {
        let url = asset["browser_download_url"].as_str().unwrap_or_default();
        // GitHub hashes every uploaded asset itself: "sha256:<hex>".
        let digest = asset["digest"].as_str().unwrap_or_default().to_ascii_lowercase();
        if !url.starts_with(RELEASES) || asset["name"] != INSTALLER {
            continue;
        }
        if let Some(hex) = digest.strip_prefix("sha256:").filter(|h| h.len() == 64) {
            release.installer = url.to_owned();
            release.sha256 = hex.to_owned();
        }
    }
    release
}

fn hash_of(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            return Some(hex(&hash.finalize()));
        }
        hash.update(&buffer[..read]);
    }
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
        std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join("unins000.exe").is_file()))
            == Some(true)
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

#[derive(Default)]
struct State {
    offer: Offer,
    release: Release,
    path: PathBuf,
    busy: bool,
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

    /// Looks five seconds from now, out of the way of the window and the first track, then once a day:
    /// Drift stays in the tray for days.
    pub fn start(&self) {
        let updater = self.clone();
        let _ = thread::Builder::new().name("updater".into()).spawn(move || {
            thread::sleep(Duration::from_secs(5));
            loop {
                updater.check();
                thread::sleep(Duration::from_secs(24 * 60 * 60));
            }
        });
    }

    /// The offer now.
    pub fn offer(&self) -> Offer {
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

    /// Asks GitHub for the latest release, on the calling thread.
    pub fn check(&self) {
        {
            let mut state = self.lock();
            if state.busy {
                return;
            }
            state.busy = true;
        }
        let answer = crate::net::get(LATEST, &self.user_agent(), Duration::from_secs(30))
            .ok()
            .and_then(|mut response| response.body_mut().read_to_vec().ok());
        let release = answer.map(|json| parse_release(&json)).unwrap_or_default();
        let (ready_already, same) = {
            let state = self.lock();
            (state.offer.ready, state.offer.ready && release.version == state.release.version)
        };
        // Nothing newer, or the one already waiting for the button.
        if !is_newer(&release.version, self.version) || same {
            self.lock().busy = false;
            return;
        }
        // Newer than the one on offer, which is withdrawn while this one downloads.
        if ready_already {
            self.set_offer(Offer::default());
        }
        let path = std::env::temp_dir().join(format!("Drift-{}-{INSTALLER}", release.version));
        self.lock().release = release.clone();
        self.lock().path.clone_from(&path);
        if !installed() || release.installer.is_empty() {
            self.offer_release(false);
            return;
        }
        // Downloaded and checked by an earlier run; install() checks it once more.
        let known = {
            let s = self.settings.lock();
            s.string("update/installer") == path.to_string_lossy() && s.string("update/sha256") == release.sha256
        };
        if known && path.is_file() {
            self.offer_release(true);
        } else {
            self.download(&release, &path);
        }
    }

    fn download(&self, release: &Release, path: &Path) {
        // Written under another name, so a download cut short leaves nothing at `path`.
        let part = path.with_extension("part");
        let fetched = (|| -> Result<String, bool> {
            let mut response =
                crate::net::get(&release.installer, &self.user_agent(), Duration::from_secs(600)).map_err(|_| true)?;
            let mut file = File::create(&part).map_err(|_| false)?;
            let mut body = response.body_mut().with_config().limit(1 << 30).reader();
            let mut hash = Sha256::new();
            let mut buffer = vec![0; 1 << 16];
            loop {
                let read = body.read(&mut buffer).map_err(|_| true)?;
                if read == 0 {
                    break;
                }
                hash.update(&buffer[..read]);
                file.write_all(&buffer[..read]).map_err(|_| false)?;
            }
            Ok(hex(&hash.finalize()))
        })();
        match fetched {
            // A dropped connection isn't worth sending the user to the release page; try again in an hour.
            Err(true) => {
                let _ = std::fs::remove_file(&part);
                self.lock().busy = false;
                let updater = self.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_secs(60 * 60));
                    updater.check();
                });
            }
            Ok(hash) if hash == release.sha256 && std::fs::rename(&part, path).is_ok() => {
                let mut s = self.settings.lock();
                // The installer of a version that was never installed.
                let previous = s.string("update/installer");
                if !previous.is_empty() && Path::new(&previous) != path {
                    let _ = std::fs::remove_file(previous);
                }
                s.set("update/version", release.version.as_str());
                s.set("update/installer", path.to_string_lossy().as_ref());
                s.set("update/sha256", release.sha256.as_str());
                drop(s);
                self.offer_release(true);
            }
            _ => {
                let _ = std::fs::remove_file(&part);
                self.offer_release(false);
            }
        }
    }

    /// Without the installer in hand the release page is still worth pointing to.
    fn offer_release(&self, ready: bool) {
        let version = {
            let mut state = self.lock();
            state.busy = false;
            state.release.version.clone()
        };
        self.set_offer(Offer { version, ready });
    }

    fn set_offer(&self, offer: Offer) {
        let changed = {
            let mut state = self.lock();
            let changed = state.offer != offer;
            state.offer = offer.clone();
            changed
        };
        if changed {
            (self.changed)(&offer);
        }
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
            self.offer_release(false);
            return false;
        }
        self.settings.lock().set("update/attempted", release.version.as_str());
        if run_installer(&path).is_ok() {
            return true;
        }
        self.offer_release(false);
        false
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
