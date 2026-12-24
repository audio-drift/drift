# drift-slint: Drift in Rust

All of Drift, `Main.qml` and what `main.cpp` sets up around it, in Rust:
the window in Slint's own markup (`ui/main.slint`), the rest in
`../drift-radio`. This is what the releases ship, as `drift` (`drift.exe`,
`Drift.app`), in place of the Qt app it was ported from; its first run takes
over the Qt app's settings, and a Qt Drift updates itself to it.

- **The radio** (`drift-radio/src/engine.rs`): a port of `backend.cpp` on a
  thread of its own: playlists through yt-dlp, mixes, search with its playlist
  and artist tabs, artists' cards, moods and genres in the UI language with
  Drift's own after them, any search as a genre, playlists as genres, chain
  mode, dislikes, history and `previous()`, the stream prefetch, resuming at
  launch where the last track stopped, the volume and loudness leveling over
  mpv's IPC. Its tests (`engine_tests.rs`) are `tests/drift_tests.cpp`'s, on a
  fake `Io`. The window gets snapshots with `changed` bits, so a playing
  track's tick copies a position and nothing else.
- **The window** (`ui/main.slint`, `src/app.rs`): the Qt app's keys (`?` for
  the list, including Russian layout keys) in five layouts, picked in
  Settings: the track on top with tabs under it (the default), a menu
  on the left, the player along the bottom and a page between them (Home, Up
  next, Liked, an artist's card or the search's results), or the track alone
  over the background in one of three ways, a Settings panel, the
  help overlay and the update banner, in Omarchy's accent and Hyprland's
  rounding, both followed live, and in the language of
  `~/.config/omarchy/language` (the `drift-radio/i18n` catalogs, built in),
  also followed live. Closing it while a track plays drops the whole window
  (and `malloc_trim`s) and keeps the radio; it comes back from a second
  launch, the tray or MPRIS's Raise. On macOS it is minimized instead, since
  winit gives no Dock click to bring a closed one back.
- **Around it**: one instance at a time and `drift://play/<id>` links
  (`instance.rs`; on macOS `links.rs`, as Apple events), Discord Rich
  Presence and the updater (`drift-radio`), MPRIS on Linux (`mpris.rs`,
  zbus), on Windows the tray, SMTC, the global hotkeys, the installer's
  mutex and the `drift://` scheme (`tray.rs`, `smtc.rs`), on macOS Now
  Playing with the cover (`nowplaying.rs`).

It draws with Slint's software renderer on winit (softbuffer puts the pixels
on screen: GDI on Windows, shared memory on X11 and Wayland). No OpenGL,
femtovg or Skia is built in, and no accessibility bridge. Only what changed
is drawn again.

```sh
cargo run --release -p drift-slint                          # the real thing
cargo run --release -p drift-slint -- drift://play/<id>     # plays that track
cargo run --release -p drift-slint -- --demo [cover.jpg]    # made-up tracks, no network, no mpv
cargo run --release -p drift-slint -- --play <file or URL>  # one thing in mpv, outside the radio
# --hide-after <seconds> closes the window, as the close button does
```

## Not yet

- Right-to-left languages aren't mirrored (QML's `LayoutMirroring`).
- Run here on Linux only (Xvfb, a D-Bus session for MPRIS). On Windows and
  macOS the Release workflow builds it, bundles it and starts it for five
  seconds; the tray, SMTC, the hotkeys, Now Playing and links there have
  been built and linted, not used.

## Measured on Linux

Xvfb, 720×560, process alone (mpv runs apart), median of three runs, the CPU
over 20 s after 8 s of warm-up, release build.

| | RSS | private | anonymous | threads | CPU |
|---|---:|---:|---:|---:|---:|
| Qt Drift, empty window | 67 MB | 53 MB | 15 MB | 6 | 0 % |
| **Drift in Rust**, empty window | **27 MB** | **22 MB** | 4 MB | 10 | 0 % |
| demo: cover, CJK titles, 30 rows, the clock ticking | 26 MB | 21 MB | 3 MB | 9 | 0.15 % |
| the same, window closed | 23 MB | 20 MB | 3 MB | 9 | 0.05 % |
| playing a file through mpv | 27 MB | 20 MB | 4 MB | 11 | 0.1 % |

The window prototype took 20 MB empty; everything around the window
(translations, MPRIS, Discord, the updater, the file watcher, the single
instance, each on a thread that sleeps until something happens) adds 7 MB.
Idle, nothing wakes up but the updater once a day: the watcher's folders
report only entries coming and going, not files in them being written.
The Qt row is from the prototype's measurement, on the same setup.
The binary is 18 MB (16 MB stripped).

The egui prototype it was weighed against (commit 431fe3f) took about the
same memory but redrew the whole window for each change, five to ten times
Slint's CPU while a track plays.

## Licence

Slint is GPL-3.0, or free under its royalty-free licence for desktop apps
with attribution (an "About Slint" in the app or a badge on its web page), or
commercial. Drift shipped on Slint would take the royalty-free one and show
the attribution in its window or on its page.
