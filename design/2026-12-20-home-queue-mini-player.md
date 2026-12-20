# Home, an editable queue and a mini player

Status: approved on 2026-12-20. Steps 1 and 3, the queue and the mini player, are built. Home is still to come; the mini player went before it, as the user asked on 2026-12-20.

## Why

Drift should be more comfortable for everyday listening. Today:

- Up next can only be clicked, which plays a song and rebuilds the list. One bad pick ahead can't be taken out without that.
- "Never play again" (X) acts at once, sits beside the heart, and can't be undone.
- Favourite songs are two steps away, in the Liked tab.
- The window can't be smaller than 600×440, which is a lot while working or gaming.

## Goals

1. Shape what comes next without restarting the radio, and take back a mis-click.
2. Open Drift and start something you love with one click.
3. Keep a small player in view while doing something else.

## Not goals

- Recent radios on Home. Considered, and replaced by liked songs.
- Drag to reorder, a right-click menu, "play next" from search results or Liked.
- Moving through Up next's rows by keyboard. They can't be reached that way today either.
- A list of everything that was played. Only a number per liked song is kept.

It has failed if Home slows the launch or shows an error because the network is down, if the queue's buttons hit the wrong song as the list moves, or if memory leaves its goal of about 200 MB.

## 1. The queue (Up next)

```
▣  Paper Boats                           3:18
   Lowtide Club
▣  Sodium Glow              [↑] [♥] [×]  3:43   ← mouse over
   Night Bus Choir
▣  Second Sunrise             playlist   3:25
   The Quiet Hours
```

**Rows** are 48 px high (36 today): a small cover, the title, the artist under it, the length. The buttons show on hover, in place of the "playlist" tag. A liked song's heart always shows. A missing cover is a plain square.

**Actions**

| Button | What it does |
|---|---|
| ↑ Play next | Moves the song to the top. Nothing else changes. |
| ♥ Like | Likes the song, or takes the like back, as H does for the current track. |
| × Remove | Takes the song out this time. Not a dislike: a playlist song may return on a later pass. |
| Click on the row | As today: plays it and rebuilds Up next from its radio. |

- Buttons name the song by its id, not its row number, as the list may move between drawing and clicking. A song that has left the queue by then is ignored.
- The same song can stand in the queue twice (a small playlist's next pass, or after P), so the row number goes along as a hint, and the match nearest to it is the one acted on.
- In a song's radio, the next mix comes from the newest song queued. If that one is removed, the last song still queued takes over, or the current track if none is left, so the radio doesn't go on from a song the user rejected. Undo puts it back.
- A removed song stays "seen", so no mix brings it straight back. The usual refill runs if the list gets short.
- The three buttons never interrupt the track playing.

**Undo** covers the last × or X. A bar lies over the bottom of the window, on every tab, for 8 seconds: "Glass Harbour won't play again — Undo (Z)". The Z key works only while the bar shows. A newer action replaces it; starting another radio clears it.

- After ×: the song goes back in front of the first song still queued that used to follow it, or to the end if there is none.
- After X: the dislike is lifted. The like comes back in its old place if there was one, and the song leads the liked songs' radio again if that is playing. The song plays from where it was, and the track that had taken over goes back to the top of Up next.

**Covers** come from the same source as today's, shrunk to thumbnails, for the songs in the queue and only while the full window is open. They are let go with the window and as songs leave the queue.

## 2. Home

```
[ Home ]  Up next   Liked
──────────────────────────────────────────────
Your most played              Play all  See all
[▣ Paper Boats ] [▣ Sodium Glow ] [▣ …] [▣ …]
[▣ Glass Harbour] [▣ …          ] [▣ …] [▣ …]

Moods and genres
[Chill] [Focus] [Party] [Sleep] [Workout] …
```

**Tabs** are Home, Up next and Liked, then the search results' two as today. Home takes in the Moods and genres tab. The player stays above the tabs.

**Songs:** up to 8 liked songs in four columns, each a small cover with the title and artist beside it. Covers are small so both rows and the first moods fit the default 720×560 window. Home scrolls.

- Click a song: endless radio from it, as in Liked. Up next then shows.
- Play all: the liked songs' radio. See all: the Liked tab.
- No likes: one line about the heart, then the moods.

**Order:** most plays first; equal counts by newest like. With no counts yet, Home therefore starts as the newest likes and turns into the most played by itself.

**What counts as a play**

- One play, once half the song or four minutes of it has been heard, whichever comes first.
- Time skipped over by seeking isn't heard. Time before a relaunch isn't added to the time after it.
- At most one per start of the track: repeating it (R) adds nothing more, so one song on a loop doesn't take over.
- Only liked songs are counted, from when they are liked, however they came to play. Songs match by video id.
- Counts are kept with the likes in `likes.json` as `plays`; a file without it reads as 0. Nothing is sent anywhere.
- Unliking drops the count from the file. Liking the song again in the same run brings it back.

**Launch and network**

- The first window of a run opens on Home, with the last track resumed as today. A window reopened later shows the tab it was closed on.
- Moods load when Home first shows. If that fails, Drift's own genres still show, no error appears, and it tries again the next time Home opens.
- G goes to Home, and from Home to Up next. Esc still goes to Up next.

## 3. The mini player

```
┌──────────────────────────────────────┐
│ ▣▣  Northern Lights Ov…   ♥  ❚❚  ▶| ⤢ │
│ ▣▣  The Quiet Hours                  │
│ ━━━━━━━━━━───────────────────────    │
└──────────────────────────────────────┘
```

- **In and out:** a button beside Appearance, or the I key, swaps the full window for the mini player. The expand button, I or Esc swaps back, to the same tab, search, size, position and maximized state. Only one of the two shows at a time.
- **Shape:** 360×100, not resizable, no title bar, dragged by any part that isn't a control, above other windows. It uses the theme's colours, without the background picture.
- **Place:** it remembers its position between runs. If that spot is off every screen, it opens at the bottom right of the main one.
- **Keys:** the playback keys work (Space, N, P, H, X, Z, M, R, L, arrows). Those that open something (T, ?, G, F, Ctrl+L) go back to the full window first. Q quits.
- **Messages** take the artist's line: undo, then an error, then the status, which gives way to the artist after 8 seconds unless Drift is still waiting or loading. Undo names no song there, as there is no room for a title. A click on an error goes to the full window. Update and crash notices wait for the full window.
- **Closing and launching:** closing it works as closing the full window does, and reopening brings back the mini player. Drift always launches in the full window.

**Limit on Omarchy:** Wayland lets no app keep itself above others or place itself. The mini player opens there, fills whatever tile it is given, and has its own window title ("Drift mini") so a Hyprland rule can float and pin it. The README gets that rule. It has to be tried on Omarchy; this was written on Windows.

## Approaches considered

| Question | Options | Chosen |
|---|---|---|
| Queue actions | Hover buttons; right-click menu (easily missed); dragging (more work, can come later) | Hover buttons |
| Home's content | Recent radios (needs a new saved list, starts empty); liked songs | Liked songs, the user's choice |
| Which likes | Newest; most played | Most played, the user's choice, with newest breaking ties |
| Mini player | Shrinking the full window (fights its minimum size and frame, and Hyprland rules mostly apply as a window opens); a small window of its own | Its own window |

## Build order

Each step works alone and gets a local build to try before any commit.

1. Queue, with undo.
2. Home, with play counts. Undoing X then also restores the count.
3. Mini player.

## Every step also needs

- New strings in `ru.json`, the shortcuts panel, the README and CLAUDE.md brought up to date.
- `--demo` showing the new parts without a network.
- Tests with the fake `Io` for queue moves, undo, play counting and reading old `likes.json` files; `cargo fmt`, clippy and the tests passing.

## Left to the builder

Command and type names, where thumbnails are cached and their exact size, icon shapes, spacing, and whether the full window is hidden or rebuilt around the mini player, as long as what is listed above comes back.

If a window without a title bar misbehaves on a platform, the mini player keeps the title bar there.
