# Discord, the log, bug reports and updates

`discord.rs`, `log.rs`, `report.rs` and `updater.rs` in `drift-radio`.

## Discord

`discord.rs`: Rich Presence over Discord's local IPC (`\\.\pipe\discord-ipc-N`, or `discord-ipc-N` in the runtime dir), also for clients that serve Discord's pipe themselves, such as Yapfast, which only does with its game activity sharing on and asks Discord's API for up to 15 seconds before answering: replies are waited for up to 20 seconds, on Windows' pipe as on the socket, an activity refused with its cover is sent again without it, and Discord is looked for every 30 seconds while a track plays and it isn't found; how connecting went goes into `drift.log`, without who is signed in. Changes are collected into one `SET_ACTIVITY`, Discord draws the progress bar from the start/end times, and pausing clears the activity. Its buttons are "Listen in Drift" and "Listen on YouTube Music"; Discord only takes web links, so the first goes to `docs/index.html` (GitHub Pages from master `/docs`, `https://audio-drift.github.io/drift/?v=<id>`), which redirects to `drift://play/<id>`. The page shows the song's title from YouTube's oEmbed, and on a phone offers YouTube Music instead of opening Drift. `CLIENT_ID` is Drift's application in Discord's developer portal; the D key toggles the `discord` setting.

## The log and crashes

`log.rs`: `drift.log` beside the settings, through `log::note(topic, line)`: errors the window shows, yt-dlp's stderr when it fails, network errors, mpv's own errors (sent over IPC after `request_log_messages`) and Discord. Each run starts it afresh and keeps the run before as `drift.old.log`; `--demo` writes none. Stream links are cut to their host (`cut_stream_links`), as they hold the user's IP address. Its panic hook (`catch_panics`) leaves `crash.txt` there, from the frame that panicked, and the next launch offers to report it.

## Bug reports

`report.rs`: "Report a bug" (B key, the button beside an error, the crash banner, the Windows tray). Drift's, the system's, mpv's and yt-dlp's versions, the track and mode, the error, the crash and the end of the log, with the home folder as `~`, go into a link to a new GitHub issue that opens in the browser, kept under GitHub's ~8 KB limit (the crash is cut first, then the oldest log lines go). Drift sends nothing itself: the user reads the issue and submits it, so don't log anything that says who the user is.

## Updates

`updater.rs`: asks GitHub for the latest release after launch and every six hours by the wall clock, and again within minutes after a look or a download that failed (`next_look`); while the installer can't be had, "Drift X is out" links to the release page. How each look went goes into `drift.log`. A copy put there by the Windows installer (`unins000.exe` beside `drift.exe`) downloads `Drift-setup-x64.exe`, checks it against the asset's SHA-256 `digest` from GitHub's API and offers "Restart and update" in the window and the tray; if that isn't pressed it runs at the next launch, once per version (`update/attempted`). The installer is run with `/SILENT /NORESTART /RELAUNCH=1`, and `drift.iss` starts Drift again on `/RELAUNCH`. Its `RedirectionGuard=no` is for that Drift: it would inherit the mitigation from Setup, and yt-dlp then fails with WinError 448 on any junction in `PATH`. On macOS a `Drift.app` in a folder Drift may write to updates the same way from `Drift-macos.dmg`: a shell script waits for Drift to quit, swaps the bundle and opens it again (`run_installer`). The portable zip and packages only get "Drift X is out" with a link to the release page.
