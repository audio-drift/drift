# The window and the platform glue

`drift-slint`: `ui/main.slint`, `src/app.rs`, and the single instance, media keys, tray and links.

## The window

**drift-slint**: the window and the platform glue. `ui/main.slint` is the UI (software renderer on winit, `fluent`, its `Palette.color-scheme` following the theme's `light`; colours only through the `Theme` global, so a light theme works); `src/app.rs` copies snapshots into it and drops the window on close while a track plays (and `malloc_trim`s), keeping the radio; a second launch brings it back.

## The two layouts

The window has two layouts (`MainWindow.classic`, the `layout` setting), picked in Settings (`set_classic`) and changed at once in the same window, so the page, the search and the queue stay. The classic one is the default (anything but `spotify-like`): the search row, the track with its controls, tabs (`Tab`) and the page in one column, with corners only rounded where Hyprland says so. They share the pages, whose rows and tiles ask `root.classic` where they differ, and `Sides` has the covers' sizes, so look at a changed page in both; in the tests `Screen::new` is the one with the menu and `Screen::classic` the other. The other layout is as music apps have it: the menu on the left (`NavItem`; icons alone below 860 px, `wide`), the search field on top, one page under it (`Section`) and the player along the bottom of all of them. Settings (`settings`, T key) is a panel over them, with switches for what the L and D keys do, the YouTube sign-in, the themes and the background; every key works without it. The first page is Home (`Section.home`): the liked songs played most, then the moods and genres. The first window of a run opens on it, and one built after the window was dropped on the page that one showed (`App::tab`, `tab_to_reopen`).

## The mini player

There are two windows, `MainWindow` and the mini player, `MiniWindow` (I key), and one shows at a time: `small` in `App` says the mini player is the one to show, also after both were closed. While it shows the full window is hidden, not dropped, so it keeps its page, search and scroll; closing either drops both. The system makes a new window only as the event loop comes round (`once_made` waits for that), so on a swap either window goes only once the other is there (`mini_made`, `full_made`; both do nothing if `small` has changed meanwhile), and `full_made` puts back what the system changed in the full one. For 300 ms after a swap I, Esc, T, ?, G and F do nothing in the window that came (`Shortcuts.held-over`), as X11 doesn't flag the first repeat of a key held over it. The mini player's place is in the settings `mini/x` and `mini/y` (physical pixels, or points on macOS, where winit's pixels are no space common to screens of different scales, `side_by_side`; written by `keep_place` as it goes, not on each move); `place` opens it there, or at the bottom right of the main screen if that spot is on none. On Wayland the compositor places it, and rules know it by its title, `Drift mini`.

## Rows and pages that change under the mouse

Up next's rows are changed in place (`sync`), so the buttons under the mouse stay as covers and likes come, and after songs change rows a press on them does nothing for 300 ms (`settling`), as it was meant for the song before. Home's songs work the same way (`home-moved`), as a play counted may move them, and one that left its place between the press and the release isn't played. The page takes no presses for 300 ms after another one opened, whatever opened it, or the moods came while Home shows (`hold-content`): the second press of a double click would hit what came under the mouse, and may start another radio. The menu, the player, the keys and the wheel go on working. The undo bar shows for 8 seconds after each `changed::UNDO` with something to undo, and Z works only while it does. "Link copied" (`LinkCopier`, the C key) is another, shorter message, as it has nothing to undo; the mini player has it in the artist's line.

## The link to the track

C and the chain button copy the track's `share_link` (`drift-core`), without the engine. Slint gives an app no clipboard, only text fields, so each window has one out of sight (`LinkCopier`). With the menu, the button shows only where the player has room for it.

## The single instance and the platforms

`instance.rs` is the single instance (`drift-$USER`: a named pipe on Windows, a socket in `$XDG_RUNTIME_DIR` elsewhere): a second launch hands over its `drift://play/<id>` link, or an empty line for "show the window". The scheme is registered by `drift.iss`, by Drift itself for the portable zip, and by `drift.desktop` on Linux. `mpris.rs` (Linux, zbus: `org.mpris.MediaPlayer2.drift`, for media keys and Omarchy's bar), `smtc.rs` and `tray.rs` (Windows: System Media Transport Controls, the tray icon, and global hotkeys: the media keys, Alt+X play/pause, Alt+C next, and Alt+V / Alt+B volume down / up, picked to stay clear of CS2's binds), `nowplaying.rs` and `links.rs` (macOS: `MPRemoteCommandCenter` / `MPNowPlayingInfoCenter`, and `drift://` links as a `GURL` Apple event, which winit doesn't pass on; closing the window minimizes it instead). The binary is named `drift` (`drift.exe`), as the Qt one was, so the installer, the scheme and `drift.desktop` point at it unchanged. Its version is `drift-slint/Cargo.toml`'s.
