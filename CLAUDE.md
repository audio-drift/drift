# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Drift is an Omarchy desktop app that also ships for Windows and macOS: endless YouTube Music radio from a playlist link or a song search. It is the Rust app `rust/drift-slint` (Slint window, drawn on the CPU) on `rust/drift-radio` and `rust/drift-core`, built with cargo into one binary, `drift`. It was ported from a C++17 + Qt 6 Quick app; that app is gone from the tree (it is in the git history), and comments that say "the C++ app" or name `backend.cpp`, `Main.qml` and the like point there.

## Who does what

Fable thinks, Opus does. A session on Claude Fable plans the work, makes the decisions, writes the briefs and reviews what comes back: the diff, the checks' output, a build's log, what a search found, a draft. It runs nothing that changes anything; what it runs itself only reads (`git diff`, `git status`, a file, a log).

Everything else is done by subagents on Opus 5.5 (the `Agent` tool with `model: "opus"`, `claude-opus-5-5`), in the task's worktree: every edit, to code, docs, catalogs and workflows alike, and also setting up the worktree, the tests, clippy and builds, searches through the code, the git and `gh` work the user has asked for, and anything written for someone else to read. When the review finds something wrong, Fable sends it back with what to fix instead of fixing it.

**A heavy or parallel task** goes another way, whichever model leads the session: the `triage` skill sizes up a development task first, and hands such a one to an orchestrator on Opus 5.6 xhigh, with developers on Opus 5.6 low.

**A brief** is all the subagent knows of the task, so it fills in each line:

```text
Goal: <what the user asked for, in their words, and what will be true when it is done>
Not in this task: <what to leave alone, and decisions already made, with why>
Where: <the worktree's full path and its branch; what is uncommitted there already>
Read first: CLAUDE.md, <the files in architecture/ that its table names>, <the code to start from>
May change: <files or parts; anything else is reported, not touched>
Done when: <each case and what must come of it; the narrowest command that shows it, and that it failed before>
Report: what changed and where, each case with its command and real output, what was not checked, what turned up on the way
```

Only one agent at a time edits a worktree. A brief that only looks for something says so and leaves out "May change".

**A second pair of eyes.** After a change to how Drift behaves, whoever leads the session sends it to the `checker` agent (`.claude/agents/checker.md`) before telling the user it is done. The brief gives it what was asked, the worktree and what is out of scope, but not how the author explains the change or whether they think it is right. Nobody edits the worktree while it checks. Texts, documents and changes that only move code don't need it.

## Worktrees

Every task gets a git worktree of its own, on its own branch from a fresh `origin/master`, and is worked on only there. The main checkout is the user's, and other agents may be at work in their worktrees at the same time.

```sh
git fetch origin
git worktree add .claude/worktrees/<name> -b <name> --no-track origin/master   # from the main checkout; git ignores the folder
```

A session that already starts in a worktree uses that one. If the name is taken, pick another: never `-B` or `--force`.

**Commit only when the user says so.** Until then leave the changes uncommitted in the worktree, and end with its path, what changed and what was checked. The go-ahead covers that commit, on the worktree's own branch, never on master; pushing and opening a PR need their own, unless the user asked for them too.

**Let the user try it first.** When the app itself changed, offer a local build before the commit; on a yes, run `bin\build-windows.ps1` (without `-Run`) in the worktree and give the full path of its `dist\Drift\drift.exe`, with what to try; on a Mac, `bin/build-macos` and the full path of its `dist/Drift.app`. The user quits the running Drift (Q) and starts it.

**Leave what others use alone:**

- Other worktrees and their branches: don't edit, commit, rebase, remove or delete them, even if they look finished.
- The main checkout: no edits, `switch`, `pull` or `reset` there. To catch up with master, commit first, then `git fetch origin && git rebase origin/master` in your own worktree.
- What all worktrees share in git: no `git stash` (one stack for all of them), no `git config` changes.
- Builds: keep each worktree's own `rust/target` (no shared `CARGO_TARGET_DIR`), and never kill `cargo`, `rustc` or `drift` by name.
- The running Drift: only one runs at a time, on the user's settings, so it may be the user's or another agent's. `cargo test` and `clippy` are always fine, but ask before starting or quitting the app, except in `bin/try`'s sandbox, which can't meet it; `bin\build-windows.ps1 -Run` stops every Drift there is, while without `-Run` it stops only its own worktree's.

Once the branch is merged, remove your own worktree, without `--force`: if git refuses, there is work left in it.

```sh
git worktree remove .claude/worktrees/<name>   # from the main checkout
```

## Commands

```sh
cd rust
cargo run --release -p drift-slint              # rust/target/release/drift
cargo run --release -p drift-slint -- --demo    # made-up tracks, no network or mpv
cargo run --release -p drift-slint -- --tui --demo   # the same in this terminal, without a window
cargo test --workspace && cargo clippy --workspace --all-targets
cargo fmt --all --check                         # rustfmt.toml: 120 columns
cargo test -p drift-radio engine::tests::browsers_take_turns_and_are_saved   # one test; engine_tests.rs is `engine::tests`
cargo test -p drift-core --test radio_core chain_radio                       # by name, in one of drift-core/tests/
cargo test -p drift-radio youtube_gives_an_artist -- --ignored               # artists' pages, from YouTube Music itself
```

Needs Rust 1.95 or later (the MSVC toolchain on Windows). `drift` also takes `--demo <cover.jpg>` (demo with a cover), `--play <file or URL>` (one thing in mpv, outside the radio), `--hide-after <seconds>` (closes the window as its button does), `--tui` (in the terminal, without a window; Linux and macOS, not with `--hide-after`) and a `drift://play/<id>` link, and with `--tui` or for a Drift that already runs also a link to a song or a playlist on YouTube or YouTube Music. Only one Drift runs at a time: a second launch, `--demo` included, only brings up the window of the one running, so quit that first (Q).

`bin/install` runs `makepkg -fsi` in `pkgbuild/`, which builds the app (Arch package, app launcher entry).

On Windows, `powershell -ExecutionPolicy Bypass -File bin\build-windows.ps1` builds `dist\Drift` to test locally: `drift.exe` as the release workflow builds it, with `mpv.exe` and the folder `yt-dlp` beside it. `-Run` also starts it, stopping the Drift that runs (it uses the installed one's settings).

On macOS, `bin/build-macos` builds `dist/Drift.app` to test locally, as the release workflow builds it but for this Mac's architecture only; it starts nothing.

On Linux, `bin/try` builds this checkout's Drift and runs it in a sandbox nobody sees: a virtual display, its own home and runtime folder, no network. No need to ask first, and several can run at once. `--shot` takes a picture, `--keys` presses keys, `--lang` picks the language; its head lists the rest. It needs `bubblewrap` and Xvfb, `xdotool` for the keys and ImageMagick for the picture: if one is missing, say so rather than start Drift outside it.

```sh
bin/try --lang ru --keys "question" --shot /tmp/help.png    # --demo, unless drift's arguments follow
```

Runtime needs `mpv` and `yt-dlp` on every platform. Drift looks for each beside `drift` (`drift.exe`) first, then on `PATH` (`tools::find`; on macOS Homebrew's bin folders come first, as a Finder launch has none; on Windows `yt-dlp\yt-dlp.exe` there comes before `yt-dlp.exe`). On a Windows dev machine put `mpv.exe` and the folder `yt-dlp` next to the `drift.exe` that runs, from the same sources the release workflow uses:

```powershell
$dir = "rust\target\release"   # wherever drift.exe is
Invoke-WebRequest https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_win.zip -OutFile "$env:TEMP\yt-dlp_win.zip"
Expand-Archive "$env:TEMP\yt-dlp_win.zip" "$dir\yt-dlp"
$mpv = (Invoke-RestMethod https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest).assets |
    Where-Object name -like 'mpv-x86_64-2*.7z' | Select-Object -First 1
Invoke-WebRequest $mpv.browser_download_url -OutFile "$env:TEMP\mpv.7z"
& "$env:ProgramFiles\7-Zip\7z.exe" e "$env:TEMP\mpv.7z" "-o$dir" mpv.exe
```

To see the window without starting Drift, draw it in a test: `Screen` in `app.rs`'s tests is the real window off screen, `copy` gives it a `Snapshot`, and `window.window().take_snapshot()` its pixels, to be written to a file outside the repository. Look at it 600 px wide, in Russian and in a light theme too, and take the drawing code out again.

Easy to forget with something new:

- A command that works without a network or mpv goes into `local` in `Backend::command`, or the demo ignores it.
- A key goes into the help overlay and the README's table, and into `Shortcuts.once` if holding it must not repeat it.
- A parser needs both entry points, and its lines in `drift-core/tests/properties.rs`, which checks that they agree.
- A string that reaches `tr` through a variable goes into `every_string_is_in_every_catalog` (`i18n.rs`) by hand: the test finds only literals in the call, and one it misses just shows in English.

**The same correction twice becomes a check.** When a mistake comes up again, or a rule here would only repeat one, make it a test, a clippy lint or a step in CI, and drop the sentence that asked for it. What needs judgment stays as text.

**Skills from outside.** `slint` and `rust-skills` in `.claude/skills/` come from elsewhere: where they disagree with this file, `architecture/` or a comment in `Cargo.toml`, ours wins. No new dependency, release profile change or Rust newer than `rust-version` on their word alone.

**What Drift costs is part of whether it works.** The window is drawn on the CPU and stays open for hours. A change to drawing, an animation, a timer, a cache or how often a `Snapshot` goes out is measured before and after, both release builds in the same state (the same song playing, then hidden), with no build or other Drift running meanwhile: `rust/measure.ps1` on Windows; on Linux `pidstat -r -u -p <pid> 1 30`. Give both sets of numbers in the report. A rise is fixed, or named with its reason; it is never made up for by drawing less often or dropping a feature.

## Architecture

`rust/` is a Cargo workspace of three crates:

- **drift-core**: the I/O-free radio core in safe Rust: the parsers and `RadioQueue`, the seed/queue state machine.
- **drift-radio**: everything but the window: the engine, on a thread of its own, with YouTube Music, yt-dlp and mpv, the settings, likes, themes, languages, Discord and the updater.
- **drift-slint**: the window (`ui/main.slint`, `src/app.rs`) and the platform glue.

The window and media controls send the engine `Command`s and read `Snapshot`s with `changed` bits. Everything the engine does to the world goes through the `Io` trait, and answers come back as `Message`s; its tests run `Backend<FakeIo>` and feed the `Message`s themselves.

How each part works and why is in `architecture/`. Before you change a part, or plan or review a change to it, read its file, and every file whose row the change touches; a brief for a subagent names them. A change that makes a file untrue updates it in the same commit; what is worth writing down goes there and not here.

| The change touches | Read |
|---|---|
| `drift-core`; `engine.rs`: the queue, seeds, chain mode, playlists, moods and genres, history, dislikes, Up next, undo, resuming, loudness, repeat | [engine.md](architecture/engine.md) |
| `net.rs`, `tools.rs`, `direct.rs`, `ytdlp.rs`, `mpv.rs`: stream links, yt-dlp and its updates, mpv, the YouTube sign-in | [streams.md](architecture/streams.md) |
| `likes.rs`, artists' cards, covers and pictures, plays, lyrics | [library.md](architecture/library.md) |
| `settings.rs`, `i18n.rs`, `theme.rs`, `watch.rs`, `themes.rs`, `backdrop.rs`: a setting, a string, a theme, the background | [look.md](architecture/look.md) |
| `discord.rs`, `log.rs`, `report.rs`, `updater.rs`: also anything new that is logged | [services.md](architecture/services.md) |
| `drift-slint`: `main.slint`, `app.rs`, the layouts, the mini player, `instance.rs`, `mpris.rs`, `smtc.rs`, `tray.rs`, `nowplaying.rs`, `links.rs` | [window.md](architecture/window.md) |
| `windows.yml`, `drift.iss`, `pkgbuild/`, `bin/`, `macos/`, a version | [release.md](architecture/release.md) |

`architecture/` is not in `docs/` because GitHub Pages publishes that folder.

## Checks

`.github/workflows/checks.yml` runs `cargo fmt --check`, clippy with warnings as errors and the tests on Linux, Windows and macOS, and `actionlint` over the workflows, for every pull request and for pushes to master that touch `rust/`. A pull request without Rust in it is checked on Linux only (the step `Scope`): what the build or the tests come to read outside `rust/` goes into its paths and those of the push. Actions are pinned to a commit, with the version in a comment beside it; a new one is pinned the same way.
