# drift-egui: Drift's window in egui, a prototype

A question to answer before porting the UI: what does an egui window cost
against the Qt Quick one? This is enough of Drift to see it in real use: a
song search and its endless radio (YouTube Music's `search` and `next`, the
queue from `drift-core`), playlist links through yt-dlp, streams resolved
with `yt-dlp -g` ahead of play, mpv over its JSON IPC, covers, the same
single-key shortcuts, CJK and other scripts from the system's fonts, and on
Windows a tray icon that keeps the radio playing with the window closed.

Not here: moods and genres, the playlist tab of a search, Discord, MPRIS,
SMTC, the updater, translations, Omarchy's accent (a fixed one stands in),
`drift://` links, single instance, resuming at launch.

```sh
cargo run --release -p drift-egui                          # the real thing
cargo run --release -p drift-egui -- --demo [cover.jpg]    # made-up tracks, no network, no mpv
cargo run --release -p drift-egui -- --play <file or URL>  # one thing in mpv, outside the radio
# --hide-after <seconds> hides the window, --no-system-fonts skips the font fallback
```

The Windows build (the `egui-prototype` job of the Release workflow, run by hand) comes with mpv.exe,
yt-dlp.exe and `measure.ps1`, which compares it with a running Drift.

## Measured on Linux

Xvfb, 720×560, Mesa 25.2, process alone (mpv runs apart in both), median of
three runs, the CPU over 20 s after 8 s of warm-up. Qt Drift is the C++ app
as built, with two Qt 6.5 properties removed so the container's Qt 6.4 loads
its QML.

| | RSS | private | anonymous | CPU |
|---|---:|---:|---:|---:|
| Qt Drift, empty window | 67 MB | 53 MB | 15 MB | 0 % |
| egui, empty window | 121 MB | 78 MB | 41 MB | 0 % |
| egui, demo: cover, CJK titles, 30 rows | 124 MB | 81 MB | 41 MB | 1.5 % |
| egui, the same, window hidden | 124 MB | 81 MB | 41 MB | 0 % |
| egui, playing a file through mpv | 116 MB | 72 MB | 38 MB | 1.2 % |

Where egui's memory goes (`/proc/<pid>/smaps`, demo):

| | private | RSS |
|---|---:|---:|
| libLLVM + libgallium (Mesa's llvmpipe) | 35 MB | 68 MB |
| heap | 25 MB | 25 MB |
| drift-egui itself | 8 MB | 8 MB |
| CJK font (memory-mapped, pages in use only) | 2 MB | 2 MB |

So on this machine most of the difference is OpenGL, not egui: there is no
GPU here, and Mesa's software OpenGL compiles its shaders with LLVM. Qt Drift
doesn't touch OpenGL at all, as `main.cpp` picks Qt Quick's software renderer.
eframe has no software renderer, so egui always pays for a GPU driver, and
how much is the driver's: on Windows that is the number to measure. The
content costs little (3 MB for a cover, 30 rows and CJK); the system fonts
are mapped, not read. Hiding the window frees nothing (the GL context and
textures stay), but it stops all drawing: 0 % CPU.

The binary is 11 MB (9.5 MB stripped), with no Qt beside it.
