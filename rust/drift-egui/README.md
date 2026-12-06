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
# --gl draws through eframe and OpenGL instead of the CPU
```

It draws on the CPU by default, as Qt Drift does with Qt Quick's software
renderer: `src/raster.rs` fills egui's triangles (edge functions, the
top-left rule, bilinear texels, premultiplied blending), and `src/soft.rs`
is the little of eframe a single window needs, on winit and egui-winit, with
softbuffer putting the pixels on screen (GDI on Windows, shared memory on X11
and Wayland). Nothing is drawn while the window is hidden.

The radio itself (the engine, mpv, YouTube Music, yt-dlp) is `../drift-radio`,
shared with the Slint prototype (`../drift-slint`). The Windows build (the
`ui-prototypes` job of the Release workflow, run by hand) comes with both,
mpv.exe, yt-dlp.exe and `../measure.ps1`, which compares them with a running
Drift.

## Measured on Linux

Xvfb, 720×560, Mesa 25.2, process alone (mpv runs apart in all of them),
median of three runs, the CPU over 10–20 s after 6–8 s of warm-up. Qt Drift
is the C++ app as built, with two Qt 6.5 properties removed so the
container's Qt 6.4 loads its QML.

| | RSS | private | anonymous | threads | CPU |
|---|---:|---:|---:|---:|---:|
| Qt Drift, empty window | 67 MB | 53 MB | 15 MB | 6 | 0 % |
| **egui on the CPU**, empty window | **19 MB** | **14 MB** | 3 MB | 3 | 0 % |
| egui on the CPU, demo: cover, CJK titles, 30 rows | 22 MB | 17 MB | 4 MB | 3 | 1.3 % |
| egui on the CPU, the same, window hidden | 22 MB | 17 MB | 4 MB | 3 | 0 % |
| egui on the CPU, playing a file through mpv | 19 MB | 12 MB | 3 MB | 4 | 1 % |
| egui on OpenGL (`--gl`), empty window | 121 MB | 78 MB | 41 MB | 12 | 0 % |
| egui on OpenGL, demo | 124 MB | 81 MB | 41 MB | 12 | 1.5 % |
| egui on OpenGL, playing a file through mpv | 116 MB | 72 MB | 38 MB | 13 | 1.2 % |

The demo redraws the whole window once a second (the clock), so its CPU is
the rasterizer's; a real track does the same.

Where OpenGL egui's memory goes (`/proc/<pid>/smaps`, demo):

| | private | RSS |
|---|---:|---:|
| libLLVM + libgallium (Mesa's llvmpipe) | 35 MB | 68 MB |
| heap | 25 MB | 25 MB |
| drift-egui itself | 8 MB | 8 MB |
| CJK font (memory-mapped, pages in use only) | 2 MB | 2 MB |

So most of what egui cost on OpenGL was the driver, not egui: there is no GPU
here, and Mesa's software OpenGL compiles its shaders with LLVM, and it also
keeps 9 threads. On the CPU the same window is about a third of Qt Drift's.
The framebuffer (720×560×4, 1.6 MB, shared with the X server) is counted in
RSS; at 2× scale or a large window it grows with the pixels, and so does the
time a frame takes.

The binary is 11 MB (9.5 MB stripped), with no Qt beside it.
