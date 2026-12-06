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
        loop {
            let mut watches = inotify.watches();
            let descriptors: Vec<_> = paths()
                .iter()
                .filter_map(|path| watches.add(path, if path.is_dir() { folder } else { file }).ok())
                .collect();
            if inotify.read_events_blocking(&mut buffer).is_err() {
                return;
            }
            // A switch is a burst of changes; one look at the end is enough.
            std::thread::sleep(Duration::from_millis(80));
            while inotify.read_events(&mut buffer).is_ok_and(|mut events| events.next().is_some()) {}
            for descriptor in descriptors {
                let _ = inotify.watches().remove(descriptor);
            }
            changed();
        }
    });
}

/// Nothing to watch off Linux: no Omarchy.
#[cfg(not(target_os = "linux"))]
pub fn watch(_: impl Fn() -> Vec<PathBuf> + Send + 'static, _: impl Fn() + Send + 'static) {}
