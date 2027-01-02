# The engine and the radio

`drift-core`, and in `drift-radio` `engine.rs`: the queue, playlists, genres, Up next, undo and what the next launch goes on with.

## drift-core

**drift-core**: the I/O-free radio core in safe Rust (`#![forbid(unsafe_code)]`): the yt-dlp (`parse_entries`) and YouTube Music (`parse_radio`, `parse_search`, `parse_genres`, `parse_playlists`, `parse_artist`, `parse_artists`, `parse_track_artists`, `parse_lyrics_page`, `parse_lyrics`) parsers, each a generic body over `JsonNode` with a serde_json and a simd-json (`simd::`, what the app uses) entry point; `song_key`, `is_link`, `link_id`; `merge_genres`; and `RadioQueue`, the seed/queue state machine (`set_seeds`, `next_seed`, `add_radio`, and `add_seed` / `remove_seed` for a like that comes or goes while the likes play). It reproduces Qt's JSON and QString quirks (BOM, 1024-level nesting, case rules), so the Qt app's settings and behaviour carry over. Tests drive it with JSON fixtures and no network.

## The engine's thread

`engine.rs` (tests in `engine_tests.rs`) runs on a thread of its own; the window, or the terminal with `--tui`, and media controls send it `Command`s and read `Snapshot`s with `changed` bits. Everything it does to the world goes through the `Io` trait, and answers come back as `Message`s (those to `post`, `fetch_playlist` and `resolve` carry the request's token). The tests run `Backend<FakeIo>`, which records what was asked and answers nothing: a test feeds the `Message`s itself.

## Queue logic

Queue logic: each playlist song takes a turn as the seed, then a few tracks from its mix follow; nothing but playlist songs repeats. Searching a song sets chain mode (`chain`), where the radio follows mix after mix from that one seed; so does a link to one song (`video_link_id`), while a link that names a playlist too is the playlist's. Once mixes bring nothing new, `add_radio` forgets what was heard, after a whole pass of a playlist's songs, or `CHAIN_EMPTY_MIXES` mixes in a row in chain mode, so the radio repeats rather than stops. If there is nothing even then (`exhausted`: every song disliked, or a mix that is only its own seed), the next mix is asked for with the next track, or with nothing left to play after a wait, as when a mix can't be loaded (`mix_loaded`, `refill_after`), and not at once, which would never end.

## Loading a playlist or genre

A playlist or genre being loaded sets the radio before it aside (`Kept`), and one that can't be loaded puts it back (`restore_radio`), its error in the window. With no radio to go back to, as at launch, it is loaded again (`load_failed`, `reload`): by itself while the network is the cause (`tools::unreachable` for yt-dlp), and by N, or Play once the track has ended. N and X pressed while one loads are kept (`waiting`): the first song that comes plays at once, of the new radio or of the one put back. The `playlistUrl` setting is only written once the playlist has loaded.

## Moods and genres

Moods and genres (on Home, G key) come from YouTube Music's `browse` endpoint `FEmusic_moods_and_genres`, in the UI language, once for the user's region and once per `REGIONS`, merged by title (`merge_genres`); a genre's page lists curated playlists. They are asked for as Home opens (`Command::OpenHome`), at launch too, so a catalog that can't be loaded is no error in the window: why goes into `drift.log`, Home has Drift's own genres, and the next time it opens it asks again, as it does when only some regions' moods came (`catalog_failed`), which stay until all have. `MORE_GENRES` adds Drift's own genres after the catalog, and any search can be played as one: both find playlists through `/search` with the featured, then community, playlist filter. A search also finds playlists and artists (Playlists and Artists, beside Songs, in the results), and a playlist can be played as a genre of its own. `start_genre` reads up to `GENRE_PLAYLISTS` of them through `next` and uses their songs as playlist seeds, with only a couple of mix tracks after each so the radio stays in the genre.

## History and dislikes

`history` holds the last `HISTORY` tracks for previous, which puts the current one back at the head of the queue, unless it was disliked. Disliked tracks (X key, the `disliked` setting) stay out of every radio, and a dislike takes the copies queued already off too; picking one by hand takes that back, and so does undo.

## Up next and undo

Up next's buttons (`PlayNext`, `LikeQueued`, `RemoveQueued`) never interrupt the track playing. They name a song by its id, with the row it was drawn on, as the queue may have moved since and may hold a song twice: the one nearest to that row is meant (`queued_at`). A removed song counts as seen, so no mix brings it straight back, and one that led a song's radio hands that to the last song still queued, or to the current track when none is. `undo` holds the last removal or dislike (`Undoable`, `Snapshot::undo`) until another radio starts or a song in Up next is picked, and the song's stream link is kept as long: `Command::Undo` puts a removed song back before those that followed it (`put_back`), and a disliked one plays on from where it was, with its like back in its place (`forgive`). With nothing to go on to, the disliked song never stopped, so it isn't loaded again unless it has `ended`. Undo can load a file while another still plays, so each load has a number, which `mpv.rs` sends back as the file starts (`Event::Started`); positions before that are the other file's and are dropped, or the first would use up `resume_at` before mpv has anything to seek in.

## The next launch, loudness and repeat

Each track played is saved with its mode under `last/` and the position at shutdown; the next launch plays it again and seeks on mpv's first `time-pos` (`resume_at`), as a track does whose link went bad or whose stream was cut off halfway, so it goes on from where it was (`at`, which knows a seek mpv hasn't got to yet, `sought`). Loudness is leveled by mpv's `dynaudnorm` filter (`NORMALIZE`, the `normalize` setting, L key), set over IPC like the volume. It is off by default: the filter changes its gain along the song and looks seconds ahead, so a quiet intro before a loud beat fades by as much as 14 dB (EsDeeKid's "4 Raws"). Repeat one track (R key, the `repeat` setting, MPRIS `LoopStatus` "Track", SMTC's `AutoRepeatMode`, macOS's `changeRepeatModeCommand`) is mpv's `loop-file`, so the track starts over from the stream mpv has, with no end event; N still moves on.
