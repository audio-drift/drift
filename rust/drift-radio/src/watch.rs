//! Watching files that other programs replace, as `QFileSystemWatcher` does
//! for the C++ app: Omarchy's language file and theme. A switch swaps files
//! and symlinks, which drops them from a watch, so the folders are watched
//! too and every watch is set up again after each change. Linux only, on
//! inotify; elsewhere nothing is watched.

use std::path::PathBuf;

/// Calls `changed`, on a thread of its own, a moment after anything at the
/// paths `paths` returns changes; `paths` is asked again each time.
#[cfg(target_os = "linux")]
pub fn watch(paths: impl Fn() -> Vec<PathBuf> + Send + 'static, changed: impl Fn() + Send + 'static) {
    use inotify::{Inotify, WatchMask};
    use std::time::Duration;

    let Ok(mut inotify) = Inotify::init() else { return };
    // As QFileSystemWatcher: a folder changes when its entries do, not when a file in it is written,
    // so a folder like ~/.local/state, watched until Omarchy is installed, stays quiet.
    let moved = WatchMask::DELETE_SELF | WatchMask::MOVE_SELF;
    let folder = moved | WatchMask::CREATE | WatchMask::DELETE | WatchMask::MOVED_FROM | WatchMask::MOVED_TO;
    let file = moved | WatchMask::MODIFY | WatchMask::CLOSE_WRITE | WatchMask::ATTRIB;
    let _ = std::thread::Builder::new().name("watch".into()).spawn(move || {
        let mut buffer = [0u8; 4096];
        let mut change = false;
        loop {
            let mut watches = inotify.watches();
            let descriptors: Vec<_> = paths()
                .iter()
                .filter_map(|path| watches.add(path, if path.is_dir() { folder } else { file }).ok())
                .collect();
            // Once the new watches are set, so that nothing changes unseen between the look and them.
            if change {
                changed();
            }
            if inotify.read_events_blocking(&mut buffer).is_err() {
                return;
            }
            // A switch is a burst of changes; one look at the end is enough.
            std::thread::sleep(Duration::from_millis(80));
            for descriptor in descriptors {
                let _ = inotify.watches().remove(descriptor);
            }
            // Only now: taking a watch off is an event too, which would pass for the next change.
            while inotify.read_events(&mut buffer).is_ok_and(|mut events| events.next().is_some()) {}
            change = true;
        }
    });
}

/// Nothing to watch off Linux: no Omarchy.
#[cfg(not(target_os = "linux"))]
pub fn watch(_: impl Fn() -> Vec<PathBuf> + Send + 'static, _: impl Fn() + Send + 'static) {}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    /// A folder of the test's own, with a file `watched/language` in it.
    fn folder(name: &str) -> (PathBuf, PathBuf) {
        let folder = std::env::temp_dir().join(format!("drift-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("watched")).unwrap();
        let file = folder.join("watched/language");
        std::fs::write(&file, "old").unwrap();
        (folder, file)
    }

    #[test]
    fn one_change_isnt_told_again_and_again() {
        let (folder, file) = folder("once");
        let (send, told) = mpsc::channel();
        let paths = vec![folder.join("watched"), file.clone()];
        watch(
            move || paths.clone(),
            move || {
                let _ = send.send(());
            },
        );
        // The watches are set on another thread, so the first changes may come too early.
        let seen = (0..20).any(|_| {
            std::fs::write(folder.join("next"), "new").unwrap();
            std::fs::rename(folder.join("next"), &file).unwrap();
            told.recv_timeout(Duration::from_millis(500)).is_ok()
        });
        // However late the calls for these changes come, they end; a watch that sets itself off never does.
        let quiet =
            (0..20).any(|_| told.recv_timeout(Duration::from_millis(500)) == Err(mpsc::RecvTimeoutError::Timeout));
        let _ = std::fs::remove_dir_all(&folder);
        assert!(seen, "the change wasn't told");
        assert!(quiet, "told again and again");
    }

    #[test]
    fn a_change_while_the_watches_are_set_again_is_told() {
        let (folder, file) = folder("between");
        let (send, told) = mpsc::channel();
        let (watched, written) = (folder.join("watched"), file.clone());
        let asked = AtomicUsize::new(0);
        let paths = move || {
            if asked.fetch_add(1, Ordering::Relaxed) == 1 {
                std::fs::write(&written, "new").unwrap();
            }
            vec![watched.clone(), written.clone()]
        };
        watch(paths, move || {
            let _ = send.send(std::fs::read_to_string(&file).unwrap_or_default());
        });
        // Another file in the folder sets it off, until the first call comes: the file itself is only written above.
        let first = (0..20).find_map(|i| {
            std::fs::write(folder.join(format!("watched/{i}")), "").unwrap();
            told.recv_timeout(Duration::from_millis(500)).ok()
        });
        let mut read: Vec<_> = first.into_iter().collect();
        while !read.iter().any(|text| text == "new") {
            let Ok(text) = told.recv_timeout(Duration::from_secs(3)) else { break };
            read.push(text);
        }
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(read.last().map(String::as_str), Some("new"), "{read:?}");
    }
}
