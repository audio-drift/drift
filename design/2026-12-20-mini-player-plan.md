# Mini player Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A button or the I key swaps Drift's window for a small player above other windows, and back.

**Architecture:** The mini player is a second Slint window, `MiniWindow`, in `main.slint` beside `MainWindow`, sharing its components and globals. `App` holds both: swapping hides the full window, which so keeps its tab, search and scroll, and builds or drops the mini one. Closing drops both, as closing the full window does today.

**Tech Stack:** Rust 1.95, Slint 1.19.1 (software renderer on winit 0.30).

**Spec:** `design/2026-12-20-home-queue-mini-player.md`, section 3 and "Every step also needs".

## Global Constraints

- Commit nothing: no `git add`, `commit`, `stash`, `switch` or `config`. Don't start or quit Drift, and end no process by name.
- No new dependencies. `#![deny(unsafe_code)]` stays.
- The mini player is 360×100 (logical), not resizable, without a title bar, above other windows, titled exactly `Drift mini` from its creation (a Hyprland rule matches the title a window opens with).
- Colours only through `Theme`, text only through `Tr`; every new string in `rust/drift-radio/i18n/ru.json`.
- Only one of the two windows shows at a time. Drift always launches in the full window.
- The small covers of Up next are kept only while the full window shows (`Command::RowCovers`).
- README, the shortcuts panel and CLAUDE.md describe the new behaviour; CLAUDE.md's working rules stay as they are.
- From `rust/`, all clean: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

## Review Focus

1. I held down: the key's repeats reach the window that has just appeared, which must not swap straight back (both windows ignore I with `event.repeat`).
2. The screen the mini player was on is gone: it opens at the bottom right of the main screen, never out of sight.
3. The mini player closed while a track plays, then Drift launched again: the mini player comes back, and its expand button still gives a working full window, though the old one was dropped.
4. A drag that starts on the seek bar seeks, and one on a button does nothing: neither moves the window.
5. The full window maximized, then swapped out and back: still maximized, on the same screen.

---

### Task 1: The mini window, and swapping the two

**Files:**
- Modify: `rust/drift-slint/ui/main.slint`, `rust/drift-slint/src/app.rs`, `rust/drift-radio/i18n/ru.json`
- Test: `rust/drift-slint/src/app.rs` (`mod tests`)

**Interfaces:**
- Consumes: `App::{show, closed, paint, set_look, language_changed, repaint, apply, refresh_backdrop}`, `copy`, `undo_text`, `latin`, the tests' `OffScreen` and `Screen`.
- Produces, in Slint:
  - `export component MiniWindow inherits Window`, with the properties `has-track`, `track-title`, `artist`, `liked`, `status`, `error`, `playing`, `position`, `duration`, `volume`, `normalize`, `repeat`, `cover`, `has-cover`, `undo-text`; the callbacks `toggle-pause`, `next`, `previous`, `dislike`, `undo`, `toggle-like`, `seek(int)`, `seek-to(int)`, `change-volume(int)`, `set-volume(int)`, `set-normalize(bool)`, `set-repeat(bool)`, `quit`, `expand(string)`, pure `latin(string) -> string`; and the public functions `show-undo()`, `hide-undo()`, `focus-content()`.
  - On `MainWindow`: `callback shrink;`, `out property <bool> undoing` (the undo bar shows), `public function open-from-mini(key: string)`.
- Produces, in `App`: fields `mini: RefCell<Option<MiniWindow>>` and `small: Cell<bool>` (the mini player is the one to show); `fn shrink(self: &Rc<Self>)`, `fn expand(self: &Rc<Self>, key: &str)`, `fn show_mini(self: &Rc<Self>)`; `fn copy_mini(window: &MiniWindow, view: &Snapshot, all: bool)`.

**Decisions:**
- *Layout*, all inside 8 px of padding: the cover, 56×56, at the top left; beside it a 36 px row with the title (elided, 600 weight) and the buttons ♥, play or pause, next, expand, and under that the artist's line, 20 px high at 13 px, over the full remaining width; the `SeekBar` along the bottom, the full width of the window less the padding. A 1 px `Theme.border` frame round the window. The background is `Theme.background.with-alpha(1)`, without the picture. Contents stretch, as a tiling compositor gives the window any size: set `min-`, `max-` and `preferred-` width and height rather than `width` and `height`.
- *Dragging:* one `WindowMoveArea` under everything, as a sibling of the controls and not their parent: as a parent it takes over drags on the seek bar. The title, the artist's line and the cover are not controls, so a drag on them moves the window.
- *Buttons:* `IconButton`, with a new `in property <bool> quiet` that leaves out the `Tip`, as there is no room for one; `tip` still names it. ♥ looks as in the full window. Expand is two arrows pointing apart, outlined.
- *The artist's line* shows the first of: the undo text with "Undo" and "Z" after it, both always whole, while it can be undone (8 s, as in the full window, and a click on "Undo" undoes); the error in `Theme.error`, where a click calls `expand("")`; the status; the artist.
- *Undo:* `undo_text` takes the longest title as an argument: `TITLE_IN_UNDO` (40) in the full window, `TITLE_IN_MINI` (16) here. A swap carries the bar over: if `MainWindow.undoing`, the mini window starts with it. The full window keeps its own while hidden, as its timers run on.
- *Keys:* Space, N, P, H, X, Z, M, R, L and the arrows as in the full window, with its rule for repeats; Q quits; I and Esc call `expand("")`; T, ?, G, F and Ctrl+L call `expand` with `"t"`, `"?"`, `"g"`, `"f"`, `"l"`. Other keys do nothing. In the full window I calls `shrink`, with the single-key shortcuts' rule (not while typing). I with `event.repeat` is ignored in both.
- `open-from-mini(key)`: `"t"` opens Appearance, `"?"` the shortcuts, `"g"` the moods (loading them), `"f"` Liked, `"l"` puts the keyboard in the search field with its text selected; `""` changes nothing but puts the keyboard in the window. It opens, never toggles: Liked open already stays open, and so does Appearance.
- *The button in the full window* stands beside Appearance: an `IconButton`, a small filled rectangle in the corner of an outlined one, tip "Mini player", key "I". The shortcuts panel gets the row I, "Mini player and back".
- *Swapping* happens outside the windows' own callbacks (`Timer::single_shot(Duration::ZERO, …)` as in `closed`). `shrink` shows the mini window first, then hides the full one, then sends `RowCovers(false)`. `expand` shows the full one (building it if it was dropped), calls `open-from-mini`, drops the mini one and sends `RowCovers(true)`.
- `show()` shows whichever `small` says, building it if needed, and brings it to the front: launches, `drift://` links and the tray go through it.
- `closed()` serves both windows: with no track it quits; on macOS it minimizes the one showing; otherwise it drops both and keeps `small`.
- `apply` copies to both windows. `paint` and the language go to both, through one function that fills a `Theme` global and one that wires a `Tr` global. While `small`, the full window's background isn't made anew; `expand` refreshes it.
- A window just built gets a full copy (`all`), as `copy` does.

- [ ] **Step 1: Write the failing window tests** in `mod tests`, with an off-screen `MiniWindow` 360×100 whose callbacks are heard as `Screen`'s are:

  - `the_mini_player_keeps_the_playback_keys`: each key of the first group is heard once as its callback; N, P, X, H, Z held down are heard once; `"ш"` (I on the Russian layout), `"i"` and Esc are heard as `expand `; `t`, `?`, `g`, `f` and Ctrl+L as `expand t`, `expand ?`, `expand g`, `expand f`, `expand l`; `d`, `s` and `b` as nothing; I with a repeat as nothing.
  - `the_mini_player_s_buttons_and_bar`: a click on the middle of each button is heard as `like`, `pause`, `next`, `expand `; a press at three quarters of the seek bar with a duration of 200 is heard as `seek-to` within 145 to 155; a click on the title, the cover or the artist is heard as nothing.
  - `the_mini_player_says_one_thing_at_a_time`: with an artist, a status, an error and an undo all set, a click on the line's text undoes nothing and a click on "Undo" is heard as `undo`; 8 s later a click on the line is heard as `expand ` (the error); with the error gone it is heard as nothing. An `out property <string> line` on `MiniWindow` with the text shown makes the order checkable: assert it at each stage.
  - `i_opens_the_mini_player`: on `MainWindow`, `i`, `ш` and a click on the new button are heard as `shrink`; I with a repeat, and `i` typed in the search field, are not.
  - `the_full_window_opens_what_a_key_asked_for`: after `open-from-mini` with each key, the matching `appearance`, `help` or `section` is set, the search field has the keyboard for `"l"` (a typed letter lands in `field-text`), and calling it twice leaves it open.

- [ ] **Step 2: Run them to see them fail.** Run: `cargo test -p drift-slint`. Expected: they don't compile, as `MiniWindow` is missing.
- [ ] **Step 3: Build `MiniWindow` and the full window's side**, then `copy_mini`, the wiring and the swap in `App`.
- [ ] **Step 4: Write `swapping_windows`**, a test of `App` itself on the off-screen platform (a new window adapter for each window), with the demo's engine (`EngineOptions { demo: Some(None) }`), settings in memory with `discord` off, and an updater that is not started. It asserts which windows exist and which is visible (`window().is_visible()`) and `small` after: `show`; `shrink`; `show` again (the mini player still); `expand("f")` (the full window, the same one as before, on Liked); `shrink` and `closed` (both gone once the timers ran); `show` (the mini player); `expand("")` (a new full window). If `App` can't be built in a test without reaching the network, Discord or the user's files, say what stands in the way instead of working around it.
- [ ] **Step 5: Add the strings** to `ru.json` beside their neighbours: "Mini player" → "Мини-плеер", "Mini player and back" → "Мини-плеер и обратно", "Back to the full window" (the expand button's name) → "Вернуться к полному окну".
- [ ] **Step 6: Run the three checks** from Global Constraints. Expected: clean.

### Task 2: Its place on the screen, the full window's return, and the docs

**Files:**
- Modify: `rust/drift-slint/src/app.rs`, `rust/drift-slint/src/main.rs`, `README.md`, `CLAUDE.md`, `design/2026-12-20-home-queue-mini-player.md` (the status line)
- Test: `rust/drift-slint/src/app.rs` (`mod tests`)

**Interfaces:**
- Consumes: Task 1's `App::{mini, small, shrink, expand, show_mini, closed}`.
- Produces: the settings `mini/x` and `mini/y` (physical pixels, whole numbers); `struct Monitor { x: i32, y: i32, width: i32, height: i32, scale: f64 }` (physical pixels); `fn place(saved: Option<(i32, i32)>, monitors: &[Monitor]) -> Option<(i32, i32)>`, the main monitor first in `monitors`; `pub fn keep_place(&self)` on `App`.

**Decisions:**
- `place`: the saved spot if the middle of the 360×100 window, at the scale of the monitor it falls on, is on a monitor; else the bottom right of the first monitor, 24 logical px from the right and 72 from the bottom, clear of a taskbar; `None` with no monitors known and nothing saved; the saved spot with no monitors known.
- The monitors come from winit (`available_monitors`, `primary_monitor`, or the current one where there is no primary) through `with_winit_window` of a window that exists. Slint creates a new window's winit window only as the event loop comes round, so: before `show`, place it by the full window's monitors, or at the saved spot if there is no full window; once its own winit window is there (`WinitWindowAccessor::winit_window().await` in `slint::spawn_local`), place it again if `place` says otherwise, and bring it to the front.
- `Moved` events of the mini window (`on_winit_window_event`) note the spot in a `Cell`, but not while it is minimized, as Windows reports -32000 then. `keep_place` writes it to the settings if it changed: on `expand`, on `closed`, and in `run` once the event loop has ended, before the app is dropped. Not on each move: every write is the whole file, synced.
- The full window is hidden, not dropped. Before hiding, note whether it is maximized and where it is; after showing it again, put back what differs, as X11's window managers place a window shown again themselves. A maximized one only gets `set_maximized(true)`.
- On Wayland none of this applies: winit has no positions there, and the calls do nothing.

- [ ] **Step 1: Write the failing tests for `place`:** a spot on the main monitor, and one on a second monitor left of it with negative coordinates, are kept; one at (5000, 5000) and one at (-32000, -32000) give the bottom right; at scale 1.5 on a 2880×1620 monitor at (0, 0) the bottom right is (2304, 1362); nothing saved gives the bottom right; no monitors give the saved spot, or `None`.
- [ ] **Step 2: Run them to see them fail**, then write `place`, the monitors, `keep_place` and the full window's return.
- [ ] **Step 3: Extend `swapping_windows`:** after the mini player's spot is noted as (40, 50) through the same `Cell` the event writes, `expand` has put 40 and 50 in the settings.
- [ ] **Step 4: README.** The shortcuts table gets the row `| I | Mini player and back |`. A section "Mini player" after "Themes and background" says in a few plain sentences what it is, how to open and leave it, that it stays above other windows, remembers its place, and that Drift launches in the full window; then, for Omarchy, that Wayland lets no app do the first two itself, with this rule for Hyprland, said to be for versions with the Lua config and not tried yet:

  ```lua
  hl.window_rule({
      name = "drift-mini",
      match = { title = "^Drift mini$" },
      float = true,
      pin = true,
      size = { 360, 100 },
      move = { "monitor_w - 384", "monitor_h - 124" },
  })
  ```

- [ ] **Step 5: CLAUDE.md.** In the drift-slint paragraph, in its style: the two windows, that the full one is hidden and not dropped while the mini player shows, what `small` means, and the place in `mini/x` and `mini/y`. Nothing else there changes.
- [ ] **Step 6: The design's status line:** steps 1 and 3 are built, Home is still to come.
- [ ] **Step 7: Run the three checks** from Global Constraints. Expected: clean.
