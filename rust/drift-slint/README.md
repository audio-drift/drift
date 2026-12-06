# drift-slint: Drift's window in Slint, a prototype

The same window as `../drift-egui` and on the same radio (`../drift-radio`:
the engine on drift-core's queue, YouTube Music's `search` and `next`,
playlist links and streams through yt-dlp, mpv over its JSON IPC), written in
Slint's own markup, as Drift's is in QML: `ui/main.slint` is the whole window,
and `src/main.rs` only copies the engine's snapshots into its properties and
turns its callbacks into commands. The same shortcuts, CJK and other scripts
from the system's fonts, and on Windows the tray icon that keeps the radio
playing with the window closed.

It draws with Slint's software renderer on winit (softbuffer puts the pixels
on screen: GDI on Windows, shared memory on X11 and Wayland). No OpenGL,
femtovg or Skia is built in, and no accessibility bridge. The search field and
the list are Slint's `fluent-dark` widgets; the buttons and the progress bar
are drawn in the file, in Drift's colours.

Not here, as in drift-egui: moods and genres, the playlist tab of a search,
Discord, MPRIS, SMTC, the updater, translations, Omarchy's accent, `drift://`
links, single instance, resuming at launch.

```sh
cargo run --release -p drift-slint                          # the real thing
cargo run --release -p drift-slint -- --demo [cover.jpg]    # made-up tracks, no network, no mpv
cargo run --release -p drift-slint -- --play <file or URL>  # one thing in mpv, outside the radio
# --hide-after <seconds> hides the window
```

## Measured on Linux

As in drift-egui's README: Xvfb, 720×560, process alone (mpv runs apart),
median of three runs, the CPU over 10–20 s after 6–8 s of warm-up.

| | RSS | private | anonymous | threads | CPU |
|---|---:|---:|---:|---:|---:|
| Qt Drift, empty window | 67 MB | 53 MB | 15 MB | 6 | 0 % |
| **Slint**, empty window | **20 MB** | **15 MB** | 2 MB | 4 | 0 % |
| Slint, demo: cover, CJK titles, 30 rows | 24 MB | 20 MB | 3 MB | 4 | 0.1 % |
| Slint, the same, window hidden | 24 MB | 20 MB | 3 MB | 4 | 0 % |
| Slint, playing a file through mpv | 20 MB | 14 MB | 2 MB | 5 | 0.2 % |
| egui on the CPU, empty window | 19 MB | 14 MB | 3 MB | 3 | 0 % |
| egui on the CPU, demo | 22 MB | 17 MB | 4 MB | 3 | 1.3 % |
| egui on the CPU, playing a file through mpv | 19 MB | 12 MB | 3 MB | 4 | 1 % |

Slint and egui on the CPU take about the same memory, both a third of Qt
Drift's. The difference is the CPU: egui lays out and draws the whole window
for each change (once a second for the clock), while Slint redraws only what
changed (the clock and the bar), so a playing track costs a tenth as much.

The binary is 17 MB (15 MB stripped), against drift-egui's 11 MB.

## Licence

Slint is GPL-3.0, or free under its royalty-free licence for desktop apps
with attribution (an "About Slint" in the app or a badge on its web page), or
commercial. Drift shipped on Slint would take the royalty-free one and show
the attribution in its window or on its page.
