//! Drift's own yt-dlp on Windows ([`tools::own_ytdlp`]): the build yt-dlp's releases have as
//! `yt-dlp_win.zip`, unpacked into the folder `yt-dlp` beside `drift.exe`. The single `yt-dlp.exe`
//! unpacks those same 30 MB into a temporary folder each time it starts, which takes it two seconds
//! where this one takes under half of one, and leaves them there whenever it is killed.
//!
//! `yt-dlp -U` would put that single file into the folder, so Drift updates it itself: the newer
//! zip, checked against the SHA-256 GitHub publishes for it, is unpacked beside the folder and
//! takes its place.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::tools::{self, YtdlpUpdate};
use crate::updater;

const LATEST: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
/// Nothing is downloaded from outside of this.
const RELEASES: &str = "https://github.com/yt-dlp/yt-dlp/releases/";
const ARCHIVE: &str = "yt-dlp_win.zip";
const EXE: &str = "yt-dlp.exe";
/// The extension of the zip downloaded, beside the folder ([`sibling`]).
const ARCHIVED: &str = "new.zip";
/// GitHub's API wants one.
const USER_AGENT: &str = "drift";
/// How long the zip, some 25 MB, may take to come.
const DOWNLOAD: Duration = Duration::from_secs(10 * 60);
/// How long yt-dlp may take to say its version: Windows looks a new program over first.
const VERSION: Duration = Duration::from_secs(30);

/// yt-dlp's latest release.
#[derive(Debug, PartialEq, Eq)]
struct Latest {
    /// "2026.12.12", its tag.
    version: String,
    /// The download link of its `yt-dlp_win.zip`.
    archive: String,
    /// That file's SHA-256, lowercase hex.
    sha256: String,
}

/// Reads GitHub's answer for the latest release; none without the zip, its hash, or a tag that is a version.
fn latest(json: &[u8]) -> Option<Latest> {
    let release: Value = serde_json::from_slice(json).ok()?;
    let version = release["tag_name"].as_str()?;
    // It ends up in the window and the log.
    if updater::version_numbers(version).len() < 3 || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let (archive, sha256) = updater::asset(&release, RELEASES, ARCHIVE)?;
    Some(Latest { version: version.to_owned(), archive, sha256 })
}

/// A file or folder named as `folder` is, with `.extension`: what an update keeps beside it.
fn sibling(folder: &Path, extension: &str) -> PathBuf {
    folder.with_extension(extension)
}

/// What `exe --version` says, if it runs.
fn version(exe: &Path) -> Option<String> {
    tools::version(&exe.to_path_buf(), VERSION).ok().filter(|version| !version.is_empty())
}

/// The folder of Drift's own yt-dlp.
fn own_folder() -> Result<PathBuf, String> {
    let folder = tools::own_ytdlp().and_then(|exe| exe.parent().map(Path::to_path_buf));
    folder.ok_or_else(|| "Drift has none of its own".into())
}

/// Looks for a yt-dlp newer than Drift's own and downloads it, on the calling thread, while the old one may
/// go on running. The version for [`install_downloaded`], or how the update ended without one.
pub fn download() -> Result<String, YtdlpUpdate> {
    match own_folder().and_then(|folder| download_beside(&folder)) {
        Ok(Some(version)) => Ok(version),
        Ok(None) => Err(YtdlpUpdate::UpToDate),
        Err(why) => Err(YtdlpUpdate::Failed(why)),
    }
}

/// Puts the zip [`download`] got, of this version, in the place of Drift's own yt-dlp, on the calling thread.
/// Nothing may run the old one meanwhile: Windows moves no folder a program runs from.
pub fn install_downloaded(version: &str) -> YtdlpUpdate {
    let installed = own_folder().and_then(|folder| {
        let archive = sibling(&folder, ARCHIVED);
        // What it says its version is has to be the release's, or the next look would get the zip again.
        let runs = |exe: &Path| self::version(exe).is_some_and(|says| !updater::is_newer(version, &says));
        let installed = install(&archive, &folder, runs);
        let _ = fs::remove_file(&archive);
        installed
    });
    match installed {
        Ok(()) => YtdlpUpdate::Updated(version.to_owned()),
        Err(why) => YtdlpUpdate::Failed(why),
    }
}

/// Downloads the latest yt-dlp's zip beside `folder` and says its version; none if the one there is as new.
fn download_beside(folder: &Path) -> Result<Option<String>, String> {
    // One that doesn't run at all has no version, and any release is newer than that.
    let current = version(&folder.join(EXE)).unwrap_or_default();
    let json = crate::net::get(LATEST, USER_AGENT, Duration::from_secs(30))
        .and_then(|mut response| response.body_mut().read_to_vec().map_err(|e| e.to_string()))?;
    let latest = latest(&json).ok_or("GitHub's answer names no release with yt-dlp_win.zip")?;
    if !updater::is_newer(&latest.version, &current) {
        return Ok(None);
    }
    updater::download(&latest.archive, USER_AGENT, DOWNLOAD, &sibling(folder, ARCHIVED), &latest.sha256, || {})
        .map_err(|e| e.why().to_owned())?;
    Ok(Some(latest.version))
}

/// Unpacks `archive` beside `folder` and puts that in the folder's place, if `runs` says so of the
/// yt-dlp.exe in it. Whatever goes wrong, a yt-dlp is left in `folder`: the old one.
fn install(archive: &Path, folder: &Path, runs: impl FnOnce(&Path) -> bool) -> Result<(), String> {
    let (new, old) = (sibling(folder, "new"), sibling(folder, "old"));
    for left in [&new, &old] {
        if left.exists() {
            fs::remove_dir_all(left).map_err(|e| format!("couldn't remove {}: {e}", left.display()))?;
        }
    }
    let swapped = unpack(archive, &new).and_then(|()| {
        if !runs(&new.join(EXE)) {
            return Err("the yt-dlp in the zip doesn't run".to_owned());
        }
        rename(folder, &old).map_err(|e| format!("couldn't move the old one away: {e}"))?;
        rename(&new, folder).map_err(|e| {
            let _ = rename(&old, folder);
            format!("couldn't move the new one in: {e}")
        })
    });
    let _ = fs::remove_dir_all(if swapped.is_ok() { &old } else { &new });
    swapped
}

fn unpack(archive: &Path, into: &Path) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("the zip can't be read: {e}"))?;
    // Names that would land outside of `into` are refused.
    zip.extract(into).map_err(|e| format!("the zip can't be unpacked: {e}"))
}

/// Renames a folder, trying for a couple of seconds: a virus scanner may still be reading what was
/// just unpacked or run, and Windows renames no folder with a file open in it.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(e) if tries < 20 && e.kind() != std::io::ErrorKind::NotFound => {
                tries += 1;
                thread::sleep(Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

/// Puts back the yt-dlp of an update cut short between moving the old one away and the new one
/// in, and removes what else an update left. At launch, before any yt-dlp runs.
pub fn mend() {
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        mend_folder(&dir.join("yt-dlp"));
    }
}

fn mend_folder(folder: &Path) {
    let old = sibling(folder, "old");
    if !folder.exists() && old.join(EXE).is_file() {
        let _ = fs::rename(&old, folder);
    }
    for left in ["new", "old"] {
        let _ = fs::remove_dir_all(sibling(folder, left));
    }
    for left in [ARCHIVED, "new.part"] {
        let _ = fs::remove_file(sibling(folder, left));
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// An empty folder of this test's own.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("drift-ytdlp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A yt-dlp folder whose files say `version`.
    fn build(folder: &Path, version: &str) {
        fs::create_dir_all(folder.join("_internal")).unwrap();
        fs::write(folder.join(EXE), version).unwrap();
        fs::write(folder.join("_internal").join(format!("{version}.dll")), version).unwrap();
    }

    /// A zip of such a folder.
    fn zipped(path: &Path, version: &str) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.add_directory("_internal/", stored).unwrap();
        for name in [EXE.to_owned(), format!("_internal/{version}.dll")] {
            zip.start_file(name, stored).unwrap();
            zip.write_all(version.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn reads_yt_dlp_s_latest_release() {
        let site = "https://github.com/yt-dlp/yt-dlp/releases/download";
        let answer = |tag: &str, link: &str| {
            format!(
                r#"{{"tag_name": "{tag}", "assets": [
                    {{"name": "yt-dlp.exe", "digest": "sha256:{0}", "browser_download_url": "{site}/{tag}/yt-dlp.exe"}},
                    {{"name": "yt-dlp_win.zip", "digest": "sha256:{1}", "browser_download_url": "{link}"}}
                ]}}"#,
                "0".repeat(64),
                "A".repeat(64)
            )
        };
        let link = format!("{site}/2026.12.12/yt-dlp_win.zip");
        let found = latest(answer("2026.12.12", &link).as_bytes()).unwrap();
        assert_eq!(found, Latest { version: "2026.12.12".into(), archive: link.clone(), sha256: "a".repeat(64) });
        // Nothing from elsewhere, and no tag that isn't a version.
        assert_eq!(latest(answer("2026.12.12", "https://example.com/yt-dlp_win.zip").as_bytes()), None);
        assert_eq!(latest(answer("nightly", &link).as_bytes()), None);
        assert_eq!(latest(answer("2026.12.12<b>", &link).as_bytes()), None);
        assert_eq!(latest(b"rate limited"), None);
    }

    #[test]
    fn a_newer_yt_dlp_takes_the_folder_s_place() {
        let dir = scratch("install");
        let (folder, archive) = (dir.join("yt-dlp"), dir.join("yt-dlp.new.zip"));
        build(&folder, "old");
        zipped(&archive, "new");
        // What an update cut short left is in no one's way.
        build(&sibling(&folder, "new"), "stale");
        install(&archive, &folder, |exe| fs::read(exe).unwrap() == b"new").unwrap();
        assert_eq!(fs::read(folder.join(EXE)).unwrap(), b"new");
        // The old one's files don't stay among the new one's.
        assert_eq!(files(&folder.join("_internal")), ["new.dll"]);
        assert_eq!(files(&dir), ["yt-dlp", "yt-dlp.new.zip"]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_yt_dlp_that_does_not_run_is_not_installed() {
        let dir = scratch("broken");
        let (folder, archive) = (dir.join("yt-dlp"), dir.join("yt-dlp.new.zip"));
        build(&folder, "old");
        zipped(&archive, "new");
        assert!(install(&archive, &folder, |_| false).is_err());
        fs::write(&archive, b"not a zip").unwrap();
        assert!(install(&archive, &folder, |_| true).is_err());
        assert_eq!(fs::read(folder.join(EXE)).unwrap(), b"old");
        assert_eq!(files(&folder.join("_internal")), ["old.dll"]);
        assert_eq!(files(&dir), ["yt-dlp", "yt-dlp.new.zip"]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_update_cut_short_is_mended_at_launch() {
        let dir = scratch("mend");
        let folder = dir.join("yt-dlp");
        // Between the two renames: the old one moved away, the new one not in yet.
        build(&sibling(&folder, "old"), "old");
        build(&sibling(&folder, "new"), "new");
        fs::write(sibling(&folder, "new.part"), b"half").unwrap();
        mend_folder(&folder);
        assert_eq!(fs::read(folder.join(EXE)).unwrap(), b"old");
        assert_eq!(files(&dir), ["yt-dlp"]);
        // One that is whole is left alone, whatever lies beside it.
        build(&sibling(&folder, "old"), "older");
        mend_folder(&folder);
        assert_eq!(fs::read(folder.join(EXE)).unwrap(), b"old");
        assert_eq!(files(&dir), ["yt-dlp"]);
        let _ = fs::remove_dir_all(dir);
    }
}
