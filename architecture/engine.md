# The engine and the radio

`drift-core`, and in `drift-radio` `engine.rs`: the queue, playlists, genres, what Home starts again, Up next, undo and what the next launch goes on with.

## drift-core

**drift-core**: the I/O-free radio core in safe Rust (`#![forbid(unsafe_code)]`): the yt-dlp (`parse_entries`, `parse_playlist_title`) and YouTube Music (`parse_radio`, `parse_search`, `parse_playlists`, `parse_artist`, `parse_artists`, `parse_track_artists`) parsers, each a generic body over `JsonNode` with a serde_json and a simd-json (`simd::`, what the app uses) entry point; `song_key`, `is_link`, `link_id`; and `RadioQueue`, the seed/queue state machine (`set_seeds`, `next_seed`, `add_radio`, and `add_seed` / `remove_seed` for a like that comes or goes while the likes play). It reproduces Qt's JSON and QString quirks (BOM, 1024-level nesting, case rules), so the Qt app's settings and behaviour carry over. Tests drive it with JSON fixtures and no network.

## The engine's thread

`engine.rs` (tests in `engine_tests.rs`) runs on a thread of its own; the window and media controls send it `Command`s and read `Snapshot`s with `changed` bits. Everything it does to the world goes through the `Io` trait, and answers come back as `Message`s (those to `post`, `fetch_playlist` and `resolve` carry the request's token). The tests run `Backend<FakeIo>`, which records what was asked and answers nothing: a test feeds the `Message`s itself.

## Queue logic

Queue logic: each playlist song takes a turn as the seed, then a few tracks from its mix follow; nothing but playlist songs repeats. Searching a song sets chain mode (`chain`), where the radio follows mix after mix from that one seed; so does a link to one song (`video_link_id`), while a link that names a playlist too is the playlist's. Once mixes bring nothing new, `add_radio` forgets what was heard, after a whole pass of a playlist's songs, or `CHAIN_EMPTY_MIXES` mixes in a row in chain mode, so the radio repeats rather than stops. If there is nothing even then (`exhausted`: every song disliked, or a mix that is only its own seed), the next mix is asked for with the next track, or with nothing left to play after a wait, as when a mix can't be loaded (`mix_loaded`, `refill_after`), and not at once, which would never end.

## Loading a playlist or genre

A playlist or genre being loaded sets the radio before it aside (`Kept`), and one that can't be loaded puts it back (`restore_radio`), its error in the window. With no radio to go back to, as at launch, it is loaded again (`load_failed`, `reload`): by itself while the network is the cause (`tools::unreachable` for yt-dlp), and by N, or Play once the track has ended. N and X pressed while one loads are kept (`waiting`): the first song that comes plays at once, of the new radio or of the one put back. The `playlistUrl` setting is only written once the playlist has loaded.

## Genres, playlists and artists

What plays from its playlists is a `Genre`: any search ("Radio from all of them"), which finds playlists through `/search` with the featured, then community, playlist filter; one playlist from a search; an album; or an artist. `start_genre` reads up to `GENRE_PLAYLISTS` of them through `next` and uses their songs as playlist seeds, with only a couple of mix tracks after each so the radio stays in the genre. A search also finds playlists and artists (Playlists and Artists, beside Songs, in the results).

A liked artist played from Home (`PlayLikedArtist`) has only the page's id (`UC…`) as its playlist: `request_genre` asks `browse` for the page first (`GenreStage::Artist`) and puts the playlist it names there, or plays the songs on the page if it names none.

Drift had YouTube Music's catalog of moods and genres on Home until 0.9.8. Of that, `Genre::params` and `region` are left, so that a mood that played then (`last/genre`) still resumes.

## What Home starts again

"Jump back in" on Home (`Snapshot::recents`, `Recents` in `likes.rs`, `recent.json` beside the settings) has the last `RECENTS` things a radio was started from, each once, by its `Recent::key`: a song, a playlist's link or a `Genre`. What doesn't work is not there: a song picked (`play_song`) comes once it plays and, for one from a link, has its name (`picked`, `remember_picked`), a playlist or genre once it has loaded. One playlist is the same start by any link to it and from a search. Going on at the next launch (`resuming`, `lead_with_song`) and the liked songs' radio are no start. For its cover each keeps the id of its first song, whose small cover is fetched as those of Home's songs are, and what it is (`Recent::kind`) is translated by the window. `PlayRecent` starts one by its key.

## History and dislikes

`history` holds the last `HISTORY` tracks for previous, which puts the current one back at the head of the queue. Disliked tracks (X key, the `disliked` setting) stay out of every radio; picking one by hand takes that back, and so does undo.

## Up next and undo

Up next's buttons (`PlayNext`, `LikeQueued`, `RemoveQueued`) never interrupt the track playing. They name a song by its id, with the row it was drawn on, as the queue may have moved since and may hold a song twice: the one nearest to that row is meant (`queued_at`). A removed song counts as seen, so no mix brings it straight back, and one that led a song's radio hands that to the last song still queued, or to the current track when none is. `undo` holds the last removal or dislike (`Undoable`, `Snapshot::undo`) until another radio starts or a song in Up next is picked, and the song's stream link is kept as long: `Command::Undo` puts a removed song back before those that followed it (`put_back`), and a disliked one plays on from where it was, with its like back in its place (`forgive`). With nothing to go on to, the disliked song never stopped, so it isn't loaded again unless it has `ended`. Undo can load a file while another still plays, so each load has a number, which `mpv.rs` sends back as the file starts (`Event::Started`); positions before that are the other file's and are dropped, or the first would use up `resume_at` before mpv has anything to seek in.

## The next launch, loudness and repeat

Each track played is saved with its mode under `last/` and the position at shutdown; the next launch plays it again and seeks on mpv's first `time-pos` (`resume_at`), as a track does whose link went bad or whose stream was cut off halfway, so it goes on from where it was (`at`, which knows a seek mpv hasn't got to yet, `sought`). Loudness is leveled by mpv's `dynaudnorm` filter (`NORMALIZE`, the `normalize` setting, L key), set over IPC like the volume. Repeat one track (R key, the `repeat` setting, MPRIS `LoopStatus` "Track", SMTC's `AutoRepeatMode`, macOS's `changeRepeatModeCommand`) is mpv's `loop-file`, so the track starts over from the stream mpv has, with no end event; N still moves on.
