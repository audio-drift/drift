# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Drift is an Omarchy desktop app that also ships for Windows and macOS: endless YouTube Music radio from a playlist link or a song search. It is the Rust app `rust/drift-slint` (Slint window, drawn on the CPU) on `rust/drift-radio` and `rust/drift-core`, built with cargo into one binary, `drift`. It was ported from a C++17 + Qt 6 Quick app; that app is gone from the tree (it is in the git history), and comments that say "the C++ app" or name `backend.cpp`, `Main.qml` and the like point there.

## Commands

```sh
cd rust
cargo run --release -p drift-slint              # rust/target/release/drift
cargo run --release -p drift-slint -- --demo    # made-up tracks, no network or mpv
cargo test --workspace && cargo clippy --workspace --all-targets
```

`bin/install` runs `makepkg -fsi` in `pkgbuild/`, which builds the app (Arch package, app launcher entry).

Runtime needs `mpv` and `yt-dlp` on every platform. Drift looks for each beside `drift` (`drift.exe`) first, then on `PATH` (`tools::find`; on macOS Homebrew's bin folders come first, as a Finder launch has none). On a Windows dev machine put `mpv.exe` and `yt-dlp.exe` next to the `drift.exe` that runs, from the same sources the release workflow uses:

```powershell
$dir = "rust\target\release"   # wherever drift.exe is
Invoke-WebRequest https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe -OutFile "$dir\yt-dlp.exe"
$mpv = (Invoke-RestMethod https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest).assets |
    Where-Object name -like 'mpv-x86_64-2*.7z' | Select-Object -First 1
Invoke-WebRequest $mpv.browser_download_url -OutFile "$env:TEMP\mpv.7z"
& "$env:ProgramFiles\7-Zip\7z.exe" e "$env:TEMP\mpv.7z" "-o$dir" mpv.exe
```

## Architecture

`rust/` is a Cargo workspace of three crates.

- **drift-core**: the I/O-free radio core in safe Rust (`#![forbid(unsafe_code)]`): the yt-dlp (`parse_entries`) and YouTube Music (`parse_radio`, `parse_search`, `parse_genres`, `parse_playlists`) parsers, each a generic body over `JsonNode` with a serde_json and a simd-json (`simd::`, what the app uses) entry point; `song_key`, `is_link`, `link_id`; `merge_genres`; and `RadioQueue`, the seed/queue state machine (`set_seeds`, `next_seed`, `add_radio`). It reproduces Qt's JSON and QString quirks (BOM, 1024-level nesting, case rules), so the Qt app's settings and behaviour carry over. Tests drive it with JSON fixtures and no network.
- **drift-radio**: everything but the window.
  - `engine.rs` (tests in `engine_tests.rs`) runs on a thread of its own; the window and media controls send it `Command`s and read `Snapshot`s with `changed` bits. Everything it does to the world goes through the `Io` trait, which the tests fake.
  - Playlist entries come from `yt-dlp --flat-playlist -J`. Radio mixes and search call YouTube Music's internal `youtubei/v1/next` and `/search` endpoints (`net.rs`). Each track's stream URL comes from `yt-dlp -g` (`tools.rs`) and is handed to mpv; links for the next few tracks (`PREFETCH`), the current one and the history are kept in `streams`, so skips and previous start at once. A track with no link yet waits for its resolve (`awaiting_stream`; a resolve for another track is killed, and the track's own starts at once) rather than loading the watch page, which is only the fallback for a failed resolve or an expired link. Resolves carry a token and the video id, so a killed run that found its link anyway still serves previous and the queue. On Windows yt-dlp runs in a job object, since `yt-dlp.exe` is two processes and killing one left the other running.
  - Queue logic: each playlist song takes a turn as the seed, then a few tracks from its mix follow; nothing but playlist songs repeats. Searching a song sets chain mode (`chain`), where the radio follows mix after mix from that one seed.
  - Moods and genres (G key) come from YouTube Music's `browse` endpoint `FEmusic_moods_and_genres`, in the UI language, once for the user's region and once per `REGIONS`, merged by title (`merge_genres`); a genre's page lists curated playlists. `MORE_GENRES` adds Drift's own genres after the catalog, and any search can be played as one: both find playlists through `/search` with the featured, then community, playlist filter. A search also finds playlists (the Playlists tab), and one can be played as a genre of its own. `start_genre` reads up to `GENRE_PLAYLISTS` of them through `next` and uses their songs as playlist seeds, with only a couple of mix tracks after each so the radio stays in the genre.
  - `history` holds the last `HISTORY` tracks for previous, which puts the current one back at the head of the queue. Disliked tracks (X key, the `disliked` setting) stay out of every radio; picking one by hand takes that back.
  - Each track played is saved with its mode under `last/` and the position at shutdown; the next launch plays it again and seeks on mpv's first `time-pos`. Loudness is leveled by mpv's `dynaudnorm` filter (`NORMALIZE`, the `normalize` setting, L key), set over IPC like the volume.
  - `mpv.rs`: a separate `mpv --idle` process over its JSON IPC (a socket, or the named pipe `\\.\pipe\drift-mpv-<pid>` on Windows), started lazily, with video off and a small demuxer cache (staying around 200 MB is a stated goal), `--input-media-keys=no` on macOS. Each `loadfile` goes out with a request id whose reply names its `playlist_entry_id`, and what a replaced file still reports (its end, an error, its position or length) is dropped, so a quick run of skips doesn't land one track's on the next.
  - `settings.rs`: the settings, keyed as `QSettings` named them; the first run imports the Qt app's (the INI file, the registry, or the `com.drift.drift` defaults domain).
  - `i18n.rs`: flat JSON catalogs in `drift-radio/i18n/<omarchy-lang>.json` (English source text → translation; plural strings map to CLDR-category objects), embedded by `build.rs`. Add new strings to every catalog (`en.json`, `ru.json`). The language is Omarchy's (`~/.config/omarchy/language`) on Linux and the system's on Windows and macOS.
  - `theme.rs` and `watch.rs`: Omarchy's accent from `~/.local/state/omarchy/current` and Hyprland's window rounding, followed live (inotify), as is the language.
  - `discord.rs`: Rich Presence over Discord's local IPC (`\\.\pipe\discord-ipc-N`, or `discord-ipc-N` in the runtime dir), also for clients that serve Discord's pipe themselves, such as Yapfast, which only does with its game activity sharing on and asks Discord's API for up to 15 seconds before answering: replies are waited for up to 20 seconds, on Windows' pipe as on the socket, an activity refused with its cover is sent again without it, and Discord is looked for every 30 seconds while a track plays and it isn't found; how connecting went goes into `drift.log`, without who is signed in. Changes are collected into one `SET_ACTIVITY`, Discord draws the progress bar from the start/end times, and pausing clears the activity. Its buttons are "Listen in Drift" and "Listen on YouTube Music"; Discord only takes web links, so the first goes to `docs/index.html` (GitHub Pages from master `/docs`, `https://audio-drift.github.io/drift/?v=<id>`), which redirects to `drift://play/<id>`. `CLIENT_ID` is Drift's application in Discord's developer portal; the D key toggles the `discord` setting.
  - `log.rs`: `drift.log` beside the settings, through `log::note(topic, line)`: errors the window shows, yt-dlp's stderr when it fails, network errors, mpv's own errors (sent over IPC after `request_log_messages`) and Discord. Each run starts it afresh and keeps the run before as `drift.old.log`; `--demo` writes none. Its panic hook (`catch_panics`) leaves `crash.txt` there, from the frame that panicked, and the next launch offers to report it.
  - `report.rs`: "Report a bug" (B key, the button beside an error, the crash banner, the Windows tray). Drift's, the system's, mpv's and yt-dlp's versions, the track and mode, the error, the crash and the end of the log, with the home folder as `~`, go into a link to a new GitHub issue that opens in the browser, kept under GitHub's ~8 KB limit (the crash is cut first, then the oldest log lines go). Drift sends nothing itself: the user reads the issue and submits it, so don't log anything that says who the user is.
  - `updater.rs`: asks GitHub for the latest release after launch and once a day. A copy put there by the Windows installer (`unins000.exe` beside `drift.exe`) downloads `Drift-setup-x64.exe`, checks it against the asset's SHA-256 `digest` from GitHub's API and offers "Restart and update" in the window and the tray; if that isn't pressed it runs at the next launch, once per version (`update/attempted`). The installer is run with `/SILENT /NORESTART /RELAUNCH=1`, and `drift.iss` starts Drift again on `/RELAUNCH`. The portable zip and packages only get "Drift X is out" with a link to the release page.
- **drift-slint**: the window and the platform glue. `ui/main.slint` is the UI (software renderer on winit, `fluent-dark`); `src/app.rs` copies snapshots into it and drops the window on close while a track plays (and `malloc_trim`s), keeping the radio; a second launch brings it back. `instance.rs` is the single instance (`drift-$USER`: a named pipe on Windows, a socket in `$XDG_RUNTIME_DIR` elsewhere): a second launch hands over its `drift://play/<id>` link, or an empty line for "show the window". The scheme is registered by `drift.iss`, by Drift itself for the portable zip, and by `drift.desktop` on Linux. `mpris.rs` (Linux, zbus: `org.mpris.MediaPlayer2.drift`, for media keys and Omarchy's bar), `smtc.rs` and `tray.rs` (Windows: System Media Transport Controls, the tray icon, and global hotkeys for play/pause and next plus Alt+X / Alt+C and Alt+V / Alt+B for volume, picked to stay clear of CS2's binds), `nowplaying.rs` and `links.rs` (macOS: `MPRemoteCommandCenter` / `MPNowPlayingInfoCenter`, and `drift://` links as a `GURL` Apple event, which winit doesn't pass on; closing the window minimizes it instead). The binary is named `drift` (`drift.exe`), as the Qt one was, so the installer, the scheme and `drift.desktop` point at it unchanged. Its version is `drift-slint/Cargo.toml`'s.

## Release

`.github/workflows/windows.yml` builds the app (`cargo build --release -p drift-slint`) into:
- `Drift-setup-x64.exe` (Inno Setup, `windows/drift.iss`, version from `pkgver`) and `Drift-windows-x64.zip`: `drift.exe` with the C runtime linked in (`+crt-static`), and the bundled `mpv.exe`/`yt-dlp.exe`. `drift.iss`'s `[InstallDelete]` removes the Qt app's DLLs and plugin folders when it updates over a Qt install.
- the Arch package (`pkgbuild/PKGBUILD`, cargo in `build()`).
- `Drift-macos.dmg`: a universal `Drift.app` (`lipo` of the aarch64 and x86_64 builds, `macos/Info.plist` with its `${...}` placeholders filled by `sed`, `drift.icns`, ad-hoc signed, no bundled mpv/yt-dlp: those come from Homebrew).

Each smoke-starts the binary for five seconds. Pushing a `v*` tag attaches all four to a release. The updater takes `Drift-setup-x64.exe` on Windows and `Drift-macos.dmg` on macOS by those exact names. Keep `pkgver` in `pkgbuild/PKGBUILD` and `version` in `rust/drift-slint/Cargo.toml` in step with the tag (the workflow checks both).
