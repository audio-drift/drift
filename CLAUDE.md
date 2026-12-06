# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Drift is an Omarchy desktop app that also ships for Windows and macOS: endless YouTube Music radio from a playlist link or a song search. What ships is the Rust app, `rust/drift-slint` (Slint window, drawn on the CPU) on `rust/drift-radio`, built with cargo into one binary, `drift`. It is a port of the original C++17 (C++20 on Windows, for C++/WinRT) + Qt 6 Quick (QML, Material style) app in `src/`, built with qmake, which is still here and described below as the reference the port follows, but is no longer released.

## Commands

```sh
cd rust
cargo run --release -p drift-slint              # rust/target/release/drift
cargo run --release -p drift-slint -- --demo    # made-up tracks, no network or mpv
cargo test --workspace && cargo clippy --workspace --all-targets
```

`bin/install` runs `makepkg -fsi` in `pkgbuild/`, which builds the Rust app (Arch package, app launcher entry). The Qt app:

```sh
bin/build      # qmake6 + make into build/drift (build/Drift.app on macOS)
bin/test       # builds tests/drift_tests.pro into build/tests, runs offscreen
```

Run a single Qt Test function after `bin/test` has built once:

```sh
QT_QPA_PLATFORM=offscreen build/tests/drift_tests parsesPlaylistEntries
```

`bin/*` are POSIX sh scripts for Linux and macOS (`qmake6`, `make`); on Windows see below.

### Windows

Build with Qt for MSVC from a shell that has the MSVC environment (`vcvars64.bat`); MinGW can't build `smtc.cpp` (C++/WinRT):

```bat
mkdir build\win && cd build\win
qmake CONFIG-=debug_and_release ..\..\drift.pro
set CL=/MP
nmake
```

Qt Creator builds into `build\Desktop_Qt_<version>_MSVC2022_64bit_<Debug|Release>\`, with a `drift.exe` under both `debug\` and `release\`. Its Run button starts `release\drift.exe` even in the Debug kit, because `drift.pro` sets `CONFIG += release`; `nmake debug` or `nmake release` there rebuilds one by hand.

`mpv.exe` and `yt-dlp.exe` aren't installed system-wide on a dev machine. Drift looks for each beside `drift.exe` first, then on `PATH` (`findTool`), and without mpv it shows "mpv isn't installed" on the first play. Put both next to the `drift.exe` that actually runs (the folder is git-ignored), from the same sources the release workflow uses:

```powershell
$dir = "build\win"   # wherever drift.exe is
Invoke-WebRequest https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe -OutFile "$dir\yt-dlp.exe"
$mpv = (Invoke-RestMethod https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest).assets |
    Where-Object name -like 'mpv-x86_64-2*.7z' | Select-Object -First 1
Invoke-WebRequest $mpv.browser_download_url -OutFile "$env:TEMP\mpv.7z"
& "$env:ProgramFiles\7-Zip\7z.exe" e "$env:TEMP\mpv.7z" "-o$dir" mpv.exe
```

On Windows mpv's IPC is the named pipe `\\.\pipe\drift-mpv-<pid>` rather than a socket file; QLocalSocket reaches both the same way.

### Adding files

Runtime needs `mpv` and `yt-dlp` on every platform. New source files must be added to **both** `drift.pro` and `tests/drift_tests.pro` (the test binary compiles `src/*.cpp` directly); new QML or i18n files must go in `src/resources.qrc`.

## Architecture

`main.cpp` creates three objects and exposes them to `Main.qml` as context properties: `backend`, `theme`, `translator`. All UI is in `src/Main.qml`. Only one Drift runs: a `QLocalServer` named `drift-$USER` takes a second launch's connection as "show the window", and the one line it sends as a `drift://play/<video id>` link to play (`Backend::linkId`, `playId`). The scheme is registered by `drift.iss`, by `main.cpp` itself for the portable zip (HKCU), and by `drift.desktop` on Linux. Closing the window while a track is loaded deletes the QML engine (and `malloc_trim`s) but keeps `Backend` and mpv playing; `show()` rebuilds the engine.

- **Backend** (`backend.cpp`): the radio queue and all networking.
  - Playlist entries come from `yt-dlp --flat-playlist -J` (`m_fetch`).
  - Radio mixes and search call YouTube Music's internal `youtubei/v1/next` and `/search` endpoints directly over `QNetworkAccessManager`.
  - Each track's stream URL comes from `yt-dlp -g` (`m_resolve`), which is then handed to mpv. Links for the next few tracks (`kPrefetch`), the current one and the history are kept in `m_streams`, so skips and `previous()` start at once. A track with no link yet waits for `m_resolve` (`m_awaitingStream`; a resolve for another track is killed) rather than loading the watch page, whose ytdl_hook would run a second yt-dlp alongside; the watch page is only the fallback for a failed resolve or an expired link.
  - Queue logic: each playlist song takes a turn as the seed, then a few tracks from its mix follow. `m_seen` stops anything except playlist songs from repeating. Searching a song sets chain mode (`m_chain`), where the radio follows mix after mix from that one seed.
  - Moods and genres (G key) come from YouTube Music's `browse` endpoint: `FEmusic_moods_and_genres` lists them (`parseGenres`, named in the UI language via `setLanguage`), once for the user's region and once per `kRegions` (`gl`), merged by title (`mergeGenres`); a genre's page lists curated playlists (`parseGenrePlaylists`). `kMoreGenres` adds Drift's own genres after the catalog, and `playQuery` makes any search one: both find playlists through `/search` with the featured, then community, playlist filter. `search()` also looks for playlists (`parsePlaylists`, `m_playlists`, the Playlists tab), and `playPlaylist` plays one as a genre of its own (`Genre::playlist`). `startGenre` reads up to `kGenrePlaylists` of them through `next` with their `playlistId` (`parseRadio` again) and uses the songs as playlist seeds, with only `kGenreRadioPerSeed` mix tracks after each so the radio stays in the genre. `m_genre` marks this mode; `reset()` clears it, and `last/genre` lets `resume()` restart it.
  - `m_history` holds the last 20 tracks for `previous()`, which puts the current one back at the head of the queue. `m_disliked` (video ids, the `disliked` setting) keeps a track out of every radio; picking it by hand in `playSong` takes that back.
  - `playNext` saves the track and mode under `last/` and the destructor its position; `resume()` (called from `main.cpp` unless a `drift://` link came) plays it again at launch and seeks on mpv's first `time-pos`.
  - Loudness is leveled by mpv's `dynaudnorm` filter (`kNormalize`, the `normalize` setting, L key), set over IPC like the volume.
  - The parse and queue functions (`parseEntries`, `parseRadio`, `parseSearch`, `setSeeds`, `nextSeed`, `addRadio`) are public statics or methods, so tests drive them with JSON fixtures and no network.
  - State is kept with QSettings, so tests call `QStandardPaths::setTestModeEnabled(true)`.
- **Mpv** (`mpv.cpp`): a separate `mpv --idle` process controlled over its JSON IPC socket. It starts lazily on the first load and runs with video off and a small demuxer cache (keeping the app around 200 MB is a stated goal). Commands sent before the socket connects are queued in `m_pending`.
- **Mpris** (`mpris.cpp`, Linux only, QtDBus): `org.mpris.MediaPlayer2.drift` with the root and Player interfaces, driving `Backend`. Media keys and Omarchy's bar go through it. `PropertiesChanged` is sent by hand from `Backend` signals; position isn't announced per tick, only `Seeked` on jumps.
- **Smtc** (`smtc.cpp`, Windows only, C++/WinRT from the Windows SDK, linked with `windowsapp`): the same controls through System Media Transport Controls, taken from a `MediaPlayer` with its playback disabled since there's no window handle in the background. WinRT headers stay out of `smtc.h` (pimpl), and button presses arrive on a Windows thread, so they're queued to Qt's. The play/pause and next media keys, and Alt+X / Alt+C for the same and Alt+V / Alt+B for volume down / up (picked to stay clear of CS2's binds), are global hotkeys via `RegisterHotKey`, since SMTC alone didn't deliver the keys. A tray icon (QSystemTrayIcon, so Windows builds use QApplication and Widgets) brings back a closed window, pauses, skips and quits.
- **Discord** (`discord.cpp`, every platform): Rich Presence over Discord's local IPC socket (`\\.\pipe\discord-ipc-N`, or `discord-ipc-N` in the runtime dir), spoken by hand on a QLocalSocket: an 8-byte little-endian opcode and length, then JSON. It never polls: Discord is looked for only when a track starts or resumes, changes are collected for a second into one `SET_ACTIVITY`, and Discord draws the progress bar from the start/end times, so position ticks only compare against what was sent (a seek or slow load resends). Pausing clears the activity. Its two buttons are "Listen in Drift" and "Listen on YouTube Music"; Discord only takes web links, so the first goes to `docs/index.html` (GitHub Pages from master `/docs`, `https://audio-drift.github.io/drift/?v=<id>`), which redirects to `drift://play/<id>`. `kClientId` is Drift's application in Discord's developer portal; the D key toggles the `discord` setting.
- **Updater** (`updater.cpp`, every platform): asks GitHub for the latest release five seconds after launch and once a day. A copy put there by the Windows installer (`unins000.exe` beside `drift.exe`) downloads `Drift-setup-x64.exe` to the temp folder, checks it against the asset's SHA-256 `digest` from GitHub's API and offers "Restart and update" in the window and the tray; if that isn't pressed, `installPending` runs it at the next launch, once per version (`update/attempted`), and waits: the installer closes Drift to replace it, and one that gives up (a refused UAC prompt) lets the launch go on. The installer is run with `/SILENT /RELAUNCH=1`, and `drift.iss` starts Drift again on `/RELAUNCH` with `--from-setup`; without that argument Drift exits while the installer's `SetupMutex` (`DriftSetup`) exists. The portable zip and packages only get "Drift X is out" with a link to the release page.
- **NowPlaying** (`nowplaying.mm`, macOS only, Objective-C++ with ARC, MediaPlayer framework): the same controls through `MPRemoteCommandCenter` and `MPNowPlayingInfoCenter`, which is refreshed on every position tick. mpv runs with `--input-media-keys=no` so it doesn't take the keys. On macOS `main.cpp` also prepends Homebrew's bin folders to `PATH` (a Finder launch has none), takes `drift://` links as `QFileOpenEvent`, and shows a closed window again when the app is activated (a Dock click).
- **process.h**: `findTool` prefers a binary next to `drift.exe` (the Windows bundle) over PATH. `hideConsole` must be applied to every QProcess so Windows doesn't flash a console.
- **Theme** follows Omarchy: the accent comes from `~/.local/state/omarchy/current`, watched with QFileSystemWatcher, and window rounding from `hyprctl -j getoption decoration:rounding`.
- **Translator** is a custom QTranslator that reads flat JSON catalogs in `src/i18n/<omarchy-lang>.json` (English source text → translation; plural strings map to CLDR-category objects). The language comes from `~/.config/omarchy/language` (system locale on Windows). Changing it calls `engine.retranslate()`, so keep plain `qsTr()` in QML and `tr()` in C++, and add new strings to every catalog (`en.json`, `ru.json`).

`rust/` is a Cargo workspace. `drift-core` is a safe-Rust port of the backend's pure radio core (parsers, `songKey`, links, `mergeGenres`, the seed/queue logic), checked against `backend.cpp` by a seeded A/B harness (`rust/README.md`). `drift-ffi` is its C ABI (`drift-ffi/include/drift_core.h`), a static library that `rust/drift_rust.pri` builds with cargo from the Makefile and links in under `CONFIG drift_rust`: on by default on Windows (cargo must be on `PATH`, the release workflow installs it), `qmake6 CONFIG+=drift_rust` on Linux and macOS. It defines `DRIFT_RUST_CORE`, which swaps the C++ parsers, `songKey`, `isLink`, `linkId`, `mergeGenres` and their helpers in `backend.cpp` for `src/rustcore.cpp`; the queue logic stays in C++. Without it the C++ is built, as on Linux and macOS by default, so a change to those functions must be made in both, or the harness and the tests on the other build will flag it. `drift_rust.pri` adds `rustcore.cpp` itself; don't list it in the `.pro` files. `drift-slint` is all of Drift in Rust, on `drift-radio`, which holds everything but the window: `engine.rs` is a port of `Backend` (with its tests in `engine_tests.rs`) that runs on a thread of its own and sends the window snapshots with `changed` bits, behind an `Io` trait the tests fake; `mpv.rs`, `net.rs` (YouTube Music), `tools.rs` (yt-dlp), `settings.rs`, `i18n.rs` (the same `src/i18n` catalogs, built in), `theme.rs` and `watch.rs` (Omarchy's accent and Hyprland's rounding, inotify), `discord.rs` (also for clients that serve Discord's pipe themselves, such as Yapfast, which only does with its game activity sharing on and asks Discord's API for up to 15 seconds before answering: replies are waited for up to 20 seconds, on Windows' pipe as on the socket, an activity refused with its cover is sent again without it, and Discord is looked for every 30 seconds while a track plays and it isn't found; how connecting went goes into `drift.log`), `updater.rs`, `log.rs` and `report.rs`. `log.rs` writes `drift.log` beside the settings (`log::note(topic, line)`: errors the window shows, yt-dlp's stderr when it fails, network errors, mpv's own errors, which it sends over IPC after `request_log_messages`, and Discord), started afresh each run with the run before kept as `drift.old.log`, and its panic hook leaves `crash.txt` there, which the next launch offers to report. `report.rs` is "Report a bug" (B key, the button beside an error, the crash banner, the Windows tray): versions of Drift, the system, mpv and yt-dlp, the track and mode, the error, the crash and the end of the log, with the home folder as `~`, in a link to a new GitHub issue (kept under GitHub's ~8 KB, oldest log lines dropped first) that opens in the browser. Drift sends nothing itself: the user reads the issue and submits it, so don't log anything that says who the user is. `drift-slint/ui/main.slint` is `Main.qml` in Slint (software renderer on winit, `fluent-dark`); `src/app.rs` copies snapshots into it and drops the window on close while a track plays, `instance.rs` is the single instance (`drift-$USER`, the Qt app's pipe name on Windows; a socket in `$XDG_RUNTIME_DIR` elsewhere), `mpris.rs` (zbus), `smtc.rs` and `tray.rs` (Windows), `nowplaying.rs` and `links.rs` (macOS: `drift://` links arrive as a `GURL` Apple event, which winit doesn't pass on). The binary is named `drift` (`drift.exe`), as the Qt one was, so the installer, the scheme and `drift.desktop` point at it unchanged, and its first run imports the Qt app's settings (`settings.rs`: the INI file, the registry, or the `com.drift.drift` defaults domain). The Rust app is what ships, so new work goes there first; `src/` is the reference it was ported from. Its version is `drift-slint/Cargo.toml`'s.

`theme.cpp`/`translator.cpp` are shared with the sibling app `../dymo` (theme is identical; the translator differs only by the Windows fallback), so keep fixes in sync.

## Release

`.github/workflows/windows.yml` builds the Rust app (`cargo build --release -p drift-slint`) into:
- `Drift-setup-x64.exe` (Inno Setup, `windows/drift.iss`, version from `pkgver`) and `Drift-windows-x64.zip`: `drift.exe` with the C runtime linked in (`+crt-static`), and the bundled `mpv.exe`/`yt-dlp.exe`. `drift.iss`'s `[InstallDelete]` removes the Qt app's DLLs and plugin folders when it updates over a Qt install.
- the Arch package (`pkgbuild/PKGBUILD`, cargo in `build()`).
- `Drift-macos.dmg`: a universal `Drift.app` (`lipo` of the aarch64 and x86_64 builds, `macos/Info.plist` with its `${...}` placeholders filled by `sed`, `drift.icns`, ad-hoc signed, no bundled mpv/yt-dlp: those come from Homebrew).

Each smoke-starts the binary for five seconds. Pushing a `v*` tag attaches all four to a release. The updater takes `Drift-setup-x64.exe` on Windows and `Drift-macos.dmg` on macOS by those exact names, so a Qt Drift updates itself to the Rust one. Keep `pkgver` in `pkgbuild/PKGBUILD` and `version` in `rust/drift-slint/Cargo.toml` in step with the tag (the workflow checks both), and `setApplicationVersion` in `main.cpp` with them.
