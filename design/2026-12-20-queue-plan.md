# Editable Queue Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Songs in Up next can be moved to the top, liked and removed, and the last removal or "never play again" can be undone.

**Architecture:** The engine (`drift-radio`) gets commands that name a queued song by id, keeps one undoable action, and shares small covers of the queue while the window is open. The window (`drift-slint`) draws taller rows with buttons on hover and an undo bar. `drift-core`'s `RadioQueue` only gains an insert.

**Tech Stack:** Rust 1.95, Slint 1.19 (software renderer), the `image` crate already in `drift-radio`.

**Spec:** `design/2026-12-20-home-queue-mini-player.md`, section 1 and "Every step also needs". Home and the mini player get plans of their own.

## Global Constraints

- Work only in this worktree. **Commit nothing:** the user gives the go-ahead after trying a build. Each task ends with its checks passing and the changes left in place.
- Run from `rust/`. No new dependencies. `drift-core` stays `#![forbid(unsafe_code)]`.
- Don't start or quit Drift without asking the user.
- Rows are 48 px high. The undo bar shows for 8 seconds. Z works only while it shows.
- Colours only through the `Theme` global; text through `Tr` with a Russian entry in `ru.json`.
- The buttons never interrupt the track playing.
- Memory stays around 200 MB: queue covers are 96×96 at most and exist only while the window is open.

## Review Focus

1. X pressed twice quickly: Undo brings back the second song only, and the first stays banned. (Task 2)
2. X, then N, then Undo: the banned song plays, and the track playing a moment ago is next. (Task 2)
3. X or × when nothing else is queued, as with no network: Undo still works and the radio isn't stuck on "Finding the next track…". (Task 2)
4. A cover arriving while the mouse is over a row: the row isn't rebuilt, so its buttons don't flicker or lose a click. (Task 4)
5. The window at its minimum 600 px with a long title and a long playlist name: the title is cut short, and the buttons and length stay visible. (Task 5, by eye)

## Files

| File | Change |
|---|---|
| `drift-core/src/queue.rs` | `insert_at` |
| `drift-radio/src/engine.rs` | Commands, undo, queue covers |
| `drift-radio/src/engine_tests.rs` | Their tests |
| `drift-radio/src/likes.rs` | Put a like back in its place |
| `drift-radio/src/net.rs` | Shrink a cover |
| `drift-slint/src/app.rs` | Row data, callbacks, updating rows in place |
| `drift-slint/ui/main.slint` | Rows, undo bar, Z, shortcuts panel |
| `drift-radio/i18n/ru.json`, `README.md`, `CLAUDE.md` | Texts |

---

### Task 1: Move, like and remove queued songs

**Files:** Modify `drift-radio/src/engine.rs`; test `drift-radio/src/engine_tests.rs`.

**Produces:**

```rust
// Command. The usize is the row it was drawn on.
PlayNext(String, usize),
LikeQueued(String),
RemoveQueued(String, usize),
// Backend
fn queued_at(&self, id: &str, near: usize) -> Option<usize>  // the match nearest to `near`
fn toggle_like_of(&mut self, track: Track)                   // the body of toggle_like, for any track
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn queued_songs_move_up_and_leave() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    assert_eq!(ids(&backend.queue()), ["m1", "m2", "m3", "m4", "s"]);
    let loads = backend.io().loads.len();
    backend.command(Command::PlayNext("m3".into(), 2));
    assert_eq!(ids(&backend.queue()), ["m3", "m1", "m2", "m4", "s"]);
    backend.command(Command::RemoveQueued("m1".into(), 1));
    backend.command(Command::RemoveQueued("gone".into(), 0));
    backend.command(Command::PlayNext("gone".into(), 0));
    assert_eq!(ids(&backend.queue()), ["m3", "m2", "m4", "s"]);
    assert_eq!((backend.current().id.as_str(), backend.io().loads.len()), ("m0", loads));
    // No mix brings a removed song straight back.
    backend.add_radio(&track("s", "Seed", "A"), &[track("m1", "Mix 1", "C"), track("n", "New", "C")]);
    assert_eq!(ids(&backend.queue()), ["m3", "m2", "m4", "s", "n"]);
}

#[test]
fn of_a_song_queued_twice_the_nearest_leaves() {
    let mut backend = seeded(&settings(), &mix(3));
    backend.radio().push_back(track("m0", "Mix 0", "C"));
    backend.command(Command::RemoveQueued("m0".into(), 3));
    assert_eq!(ids(&backend.queue()), ["m0", "m1", "m2", "s"]); // "s" from the refill
}

#[test]
fn a_removed_song_does_not_lead_a_songs_radio() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.add_radio(&track("a", "", ""), &mix(10));
    backend.fail_last(); // the mix of "a" is no longer awaited
    for _ in 0..6 {
        backend.command(Command::Next);
    }
    let asked = |backend: &mut Backend<FakeIo>| backend.io().posts.last().unwrap().1.body["videoId"].clone();
    assert_eq!(ids(&backend.queue()), ["m6", "m7", "m8", "m9"]);
    assert_eq!(asked(&mut backend), "m9");
    backend.command(Command::RemoveQueued("m9".into(), 3));
    assert_eq!(backend.radio().chain_seed().id, "m8");
    assert_eq!(asked(&mut backend), "m8");
    for id in ["m6", "m7", "m8"] {
        backend.command(Command::RemoveQueued(id.into(), 0));
    }
    assert_eq!(asked(&mut backend), "m5"); // the one playing
}

#[test]
fn a_queued_song_is_liked_without_playing() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.handle(Message::Mpv(mpv::Event::Duration(200.0)));
    backend.command(Command::LikeQueued("m2".into()));
    let view = backend.view();
    assert_eq!((ids(&view.likes), view.liked), (vec!["m2"], false));
    assert_eq!(view.likes[0].duration, 0.0); // 200 is the length of the one playing
    backend.command(Command::LikeQueued("m2".into()));
    assert!(backend.view().likes.is_empty());
}
```

- [ ] **Step 2:** Run `cargo test -p drift-radio engine::tests::` — fails to compile: no variant `PlayNext`.
- [ ] **Step 3: Implement.** `PlayNext` takes the song out and pushes it to the front, leaving the chain seed alone. `RemoveQueued` takes it out; if it was the chain seed in chain mode, the seed becomes the last song queued, or `current`, and a mix request under way for the removed song is dropped (`mix_request = None`). Both end with `queue_changed()`, and `RemoveQueued` then with `refill()`. Only `toggle_like` fills in a missing length from mpv. Add all three to the demo's `local` commands.
- [ ] **Step 4:** Run `cargo test -p drift-radio` — all pass.

### Task 2: Undo

**Files:** Modify `drift-core/src/queue.rs`, `drift-radio/src/likes.rs`, `drift-radio/src/engine.rs`; test `engine_tests.rs`, `likes.rs`.

**Consumes:** Task 1's commands.

**Produces:**

```rust
// drift-core, RadioQueue
pub fn insert_at(&mut self, index: usize, track: Track)  // past the end: at the end
// Likes
pub fn position(&self, id: &str) -> Option<usize>
pub fn restore(&mut self, index: usize, track: Track)    // saved; nothing if already liked
// engine
Command::Undo
changed::UNDO: u32 = 1 << 18
pub struct Undo { pub title: String, pub disliked: bool }
Snapshot::undo: Option<Undo>
```

- [ ] **Step 1: Write the failing tests.** In `queue.rs`, a doc test for `insert_at`. In `likes.rs`, extend `saves_and_reads_back_newest_first`'s file with a test that `restore(1, song)` lands second and survives reading back. In `engine_tests.rs`:

```rust
#[test]
fn a_removed_song_comes_back_where_it_was() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::RemoveQueued("m2".into(), 1));
    let undo = backend.view().undo.expect("something to undo");
    assert_eq!((undo.title.as_str(), undo.disliked), ("Mix 2", false));
    backend.command(Command::Next); // m1 plays, so m2 now belongs at the head
    backend.command(Command::Undo);
    assert_eq!(ids(&backend.queue())[..3], ["m2", "m3", "m4"]);
    assert!(backend.view().undo.is_none());
    let queue = backend.queue();
    backend.command(Command::Undo);
    assert_eq!(backend.queue(), queue);
    // The last one has nothing after it.
    let last = queue.len() - 1;
    backend.command(Command::RemoveQueued(queue[last].id.clone(), last));
    backend.command(Command::Undo);
    assert_eq!(backend.queue(), queue);
}

#[test]
fn undo_takes_back_a_dislike() {
    let settings = settings();
    let mut backend = seeded(&settings, &mix(5));
    backend.set_likes(likes(&["x", "m0", "y"])); // the newest first: y, m0, x
    backend.command(Command::TogglePause);
    backend.resolved(None);
    backend.handle(Message::Mpv(mpv::Event::Position(42.0)));
    backend.command(Command::Dislike);
    assert!(backend.view().undo.is_some_and(|undo| undo.disliked && undo.title == "Mix 0"));
    backend.command(Command::Undo);
    assert_eq!(backend.current().id, "m0");
    assert_eq!(backend.queue()[0].id, "m1");
    assert_eq!(ids(&backend.view().likes), ["y", "m0", "x"]);
    assert!(settings.lock().strings("disliked").is_empty());
    assert!(!backend.view().has_previous);
    backend.resolved(None);
    backend.handle(Message::Mpv(mpv::Event::Position(0.0)));
    assert_eq!(backend.io().commands.last(), Some(&json!(["seek", 42, "absolute"])));
}

#[test]
fn undo_is_for_the_last_dislike_only() {
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.command(Command::Dislike);
    backend.command(Command::Dislike);
    backend.command(Command::Next);
    assert_eq!(backend.current().id, "m3");
    backend.command(Command::Undo);
    assert_eq!((backend.current().id.as_str(), backend.queue()[0].id.as_str()), ("m1", "m3"));
    assert!(backend.radio().is_disliked("m0") && !backend.radio().is_disliked("m1"));
}

#[test]
fn undo_works_with_nothing_else_queued() {
    let mut backend = fresh(&settings());
    backend.command(Command::PlayId("a".into()));
    backend.command(Command::Dislike); // its mix hasn't come
    assert!(!backend.status().is_empty());
    backend.command(Command::Undo);
    assert_eq!(backend.current().id, "a");
    assert!(backend.queue().is_empty() && backend.status().is_empty());
    assert!(!backend.radio().is_disliked("a"));
}

#[test]
fn another_radio_leaves_nothing_to_undo() {
    for radio in [Command::PlayId("z".into()), Command::PlayQueued(0)] {
        let mut backend = seeded(&settings(), &mix(5));
        backend.command(Command::TogglePause);
        backend.command(Command::RemoveQueued("m2".into(), 1));
        backend.command(radio);
        assert!(backend.view().undo.is_none());
    }
}

#[test]
fn undo_gives_a_liked_song_its_turn_back() {
    let mut backend = fresh(&settings());
    backend.set_likes(likes(&["a", "b"]));
    backend.command(Command::PlayLikes);
    backend.command(Command::Dislike);
    assert_eq!(backend.radio().seeds().len(), 1);
    backend.command(Command::Undo);
    let mut seeds = ids(backend.radio().seeds());
    seeds.sort_unstable();
    assert_eq!(seeds, ["a", "b"]);
}
```

- [ ] **Step 2:** Run `cargo test -p drift-radio -p drift-core` — fails to compile: no `Command::Undo`.
- [ ] **Step 3: Implement.** The engine keeps one private record, either:
  - *removed:* the track, the ids that followed it, and the chain seed if removing it changed that. Undo inserts it before the first of those ids still queued, else at the end, restores the chain seed unless a newer mix moved it on, then `queue_changed()`.
  - *disliked:* the track, `position.max(resume_at)`, and its place among the likes if it had one. Undo lifts and saves the dislike, restores the like, and adds it to the seeds if the likes radio plays and it isn't among them. Then it takes `current`, pushes it to the front unless it is the same song, pushes the undone song in front of that, calls `play_next()` and sets `resume_at`, as `resume` does.

  `reset()` and `play_queued()` clear the record. Every change to it emits `UNDO`. A dislike of `FILE` records nothing. Add `Undo` to the demo's `local` commands.
- [ ] **Step 4:** Run `cargo test -p drift-radio -p drift-core` — all pass.

### Task 3: Covers for the queue

**Files:** Modify `drift-radio/src/net.rs`, `drift-radio/src/engine.rs`; test `engine_tests.rs`.

**Produces:**

```rust
Command::RowCovers(bool)                                // the window is there to show them
changed::ROW_COVERS: u32 = 1 << 19
Snapshot::row_covers: Arc<HashMap<String, Arc<Cover>>>  // by video id
pub const ROW_COVER: u32 = 96;                          // net.rs
pub fn shrink(cover: &Cover) -> Cover                   // net.rs: to ROW_COVER a side; a smaller one as it is
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn queue_covers_are_small_and_only_for_an_open_window() {
    let cover = |side| Some(Arc::new(Cover { side, rgba: vec![0; (side * side * 4) as usize] }));
    let mut backend = seeded(&settings(), &mix(5));
    backend.command(Command::TogglePause);
    backend.handle(Message::Cover("m1".into(), cover(180)));
    assert!(backend.view().row_covers.is_empty());
    backend.command(Command::RowCovers(true));
    assert_eq!(backend.view().row_covers["m1"].side, 96); // from the one it had
    assert_eq!(backend.io().covers, ["m0", "m1", "m2", "m3", "m4", "s"]); // each asked for once
    backend.handle(Message::Cover("m4".into(), cover(180)));
    assert_eq!(backend.view().row_covers["m4"].side, 96);
    assert!(!backend.covers.contains_key("m4")); // too far ahead to keep whole
    backend.command(Command::RemoveQueued("m4".into(), 3));
    assert!(!backend.view().row_covers.contains_key("m4"));
    backend.command(Command::RowCovers(false));
    assert!(backend.view().row_covers.is_empty());
}
```

- [ ] **Step 2:** Run `cargo test -p drift-radio queue_covers` — fails to compile.
- [ ] **Step 3: Implement** in `prefetch_covers` and the `Message::Cover` arm, with one rule for which full covers are kept (the current track, the next `PREFETCH`, the last two of the history). In the demo, when `--demo` was given a cover, every queued song gets it shrunk; `RowCovers` is a `local` command there.
- [ ] **Step 4:** Run `cargo test -p drift-radio` — all pass, `covers_of_the_next_tracks_are_ready_before_a_skip` unchanged.

### Task 4: The rows

**Files:** Modify `drift-slint/ui/main.slint`, `drift-slint/src/app.rs`, `drift-radio/i18n/ru.json`.

**Consumes:** Task 1's commands, Task 3's covers.

**Produces:**

```slint
export struct UpRow { id: string, title: string, artist: string, from-playlist: bool, length: string,
                      liked: bool, has-cover: bool, cover: image }
callback play-next(string, int); callback like-queued(string); callback remove-queued(string, int);
```
```rust
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>)  // app.rs
```

- [ ] **Step 1: Write the failing test** in a new `mod tests` in `app.rs`: `sync` turns one `VecModel` of `[1, 2, 3]` into `[1, 4]`, then `[1, 4, 5]`, then `[]`, read back with `iter()` each time.
- [ ] **Step 2:** Run `cargo test -p drift-slint` — fails to compile: no `sync`.
- [ ] **Step 3: Implement `sync`:** set the rows that differ, push what is missing, remove what is left over. `copy` fills Up next through it, on `UPCOMING | LIKES | ROW_COVERS`, downcasting the window's own model and setting a new one only the first time.
- [ ] **Step 4:** `App::show` sends `RowCovers(true)` when it builds the window; `App::closed` sends `RowCovers(false)` where it drops it.
- [ ] **Step 5: Draw the rows.** 48 px: a 36 px cover (`Theme.card` without one), the title over the artist (13 px, `Theme.text-muted`), the buttons, the length. A new `RowButton` (32×32, an outline icon, an `accessible-label`, `out property hovered`) is used for ↑, the heart and ×, which take the place of the playlist tag while the row or a button is hovered. A liked heart shows always, filled, in `Theme.like`. While a button is hovered, the artist line reads what it does, since a tip would be cut off by the list.
- [ ] **Step 6: Add the strings** to `ru.json`: "Play next" → "Включить следующим", "Remove from Up next" → "Убрать из очереди". The heart uses the existing "Like this track" and "Remove this track from Liked".
- [ ] **Step 7:** Run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` — both clean.

### Task 5: The undo bar, the texts and a build to try

**Files:** Modify `drift-slint/ui/main.slint`, `drift-slint/src/app.rs`, `drift-radio/i18n/ru.json`, `README.md`, `CLAUDE.md`.

**Consumes:** Task 2's `Command::Undo` and `Snapshot::undo`.

- [ ] **Step 1: Add the bar.** It lies over the bottom of `content`, under the shortcuts and Appearance panels, without moving the lists: the text, then a flat `Button` "Undo" with Z beside it. `in property <string> undo-text`, `callback undo`, and `show-undo()` / `hide-undo()` called from `copy` on `UNDO`; a window just built doesn't show an old one. `show-undo()` starts its 8 seconds afresh.
- [ ] **Step 2: Add Z** to `key-pressed`, only while the bar shows, and to the keys that ignore being held down.
- [ ] **Step 3: Add the strings:** "“%1” won't play again" → "«%1» больше не включится", "“%1” removed from Up next" → "«%1» убрано из очереди", and for the shortcuts panel "Undo a removal or “never play again”" → "Вернуть убранный трек". "Undo" is there already.
- [ ] **Step 4: Update the docs.** README: a Z row in the shortcuts table and a sentence on the buttons in Up next. CLAUDE.md: the new commands, undo and row covers in the engine's "Queue logic" and cover notes.
- [ ] **Step 5: Run every check:** `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` — all clean.
- [ ] **Step 6: Offer the user a local build.** On a yes, run `bin\build-windows.ps1` without `-Run` and give the full path of `dist\Drift\drift.exe`, with what to try: ↑, the heart and × on a row; × then Undo; X then Z, which should go on from the same second; the window at its narrowest with a long title; closing and reopening the window.
