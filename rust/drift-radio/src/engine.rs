//! The radio: what `Backend` does in the C++ app (`src/backend.cpp`), ported
//! one function to one function, on drift-core's queue. It runs on a thread
//! of its own; the window and the media controls send it [`Command`]s and
//! read the latest [`Snapshot`], which it hands to every observer after a
//! change.
//!
//! Everything it does to the world (YouTube Music, yt-dlp, mpv, timers)
//! goes through [`Io`], so tests drive it with a fake that only records.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use drift_core::{
    AddRadio, Artist, Genre, Lyrics, Mode, Playlist, RadioQueue, RandomSource, SplitMix64, Tile, Track, is_link, simd,
    song_key, video_link_id,
};
use serde_json::{Value, json};

use crate::i18n::{I18n, arg};
use crate::likes::{LikedArtists, Likes};
use crate::mpv::{self, Failure};
use crate::net::Request;
use crate::settings;
use crate::tools::{self, Outcome};

/// Fetch more radio once fewer tracks than this are waiting.
const LOW_WATER: usize = 5;
/// Curated playlists of a mood or genre whose songs lead its radio.
const GENRE_PLAYLISTS: usize = 3;
/// YouTube Music lists the moods and genres popular where the user is; these countries' are added.
const REGIONS: &[&str] = &["US"];
/// YouTube Music's search filters: its own playlists, users' playlists, both, songs, and artists.
const FEATURED_PLAYLISTS: &str = "EgeKAQQoADgBagwQDhAKEAMQBRAJEAQ%3D";
const COMMUNITY_PLAYLISTS: &str = "EgeKAQQoAEABagwQDhAKEAMQBRAJEAQ%3D";
const ALL_PLAYLISTS: &str = "Eg-KAQwIABAAGAAgACgBMABqChAEEAMQCRAFEAo%3D";
const SONGS: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D";
const ARTISTS: &str = "EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D";
/// Genres YouTube Music's catalog doesn't have, played from a search for their playlists.
pub const MORE_GENRES: &[(&str, &str)] = &[
    ("Phonk", "phonk"),
    ("Synthwave", "synthwave"),
    ("Lo-fi", "lofi hip hop"),
    ("Vaporwave", "vaporwave"),
    ("Drum & bass", "drum and bass"),
    ("Techno", "techno"),
    ("Trip-hop", "trip hop"),
    ("Ambient", "ambient"),
    ("Shoegaze", "shoegaze"),
    ("Post-punk", "post-punk"),
    ("Emo", "emo"),
    ("Hyperpop", "hyperpop"),
    ("City pop", "city pop"),
    ("Bossa nova", "bossa nova"),
    ("Russian rock", "русский рок"),
    ("Russian hip-hop", "русский рэп"),
];
/// How often Drift's own yt-dlp (Windows') is updated, while a track plays: YouTube's changes
/// break older ones every few weeks.
const YTDLP_CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// How soon after that an error a newer yt-dlp fixes looks for one again.
const YTDLP_RECHECK: Duration = Duration::from_secs(60 * 60);

/// Consecutive failures (mix lookups, or tracks that won't play) before saying so.
const MAX_FAILURES: u32 = 3;
/// Tracks P can walk back through.
const HISTORY: usize = 20;
/// Liked songs Home shows.
pub const HOME_SONGS: usize = 8;
/// Seconds of a song that make a play, or half of it if that is less.
const PLAY_HEARD: f64 = 240.0;
/// mpv's positions come several times a second. A step of more seconds than this is no listening but a jump.
const HEARD_STEP: f64 = 2.0;
/// Upcoming tracks whose covers are fetched ahead.
const PREFETCH: usize = 3;
/// The liked songs that get a cover: the rest are far down the page, and each takes memory.
const LIKED_COVERS: usize = 200;
/// The small covers fetched at a time, each on a thread of its own.
const COVERS_AT_ONCE: usize = 16;
/// Upcoming tracks one yt-dlp finds the stream links of.
const LINKS_AHEAD: usize = 5;
/// No yt-dlp starts while more than this many of the next tracks have their links: starting one takes
/// as long as a link or two, so the links are found a few at a time rather than one after every track.
const LINKS_LEFT: usize = 2;
/// YouTube's stream links expire after about six hours; a skip still finds an old one alive.
const STREAM_LIFE: Duration = Duration::from_secs(2 * 60 * 60);
/// How many more links a track gets when YouTube refuses the one yt-dlp found.
const MORE_LINKS: u32 = 2;
/// Videos in a row [`Io::direct_links`] finds nothing for before it rests for [`DIRECT_REST`]:
/// YouTube has changed something, and every track would wait for it first to no end.
const DIRECT_MISSES: u32 = 3;
/// How long the links all come from yt-dlp, as they did before direct links, once direct rests.
const DIRECT_REST: Duration = Duration::from_secs(60 * 60);
/// A stream that ends more seconds than this before the track does was cut off.
const CUT_SHORT: i64 = 10;
/// Positions this soon after a seek may still be from before it.
const SEEK_SETTLES: Duration = Duration::from_secs(3);
/// Pixels a side of the photo on an artist's card.
pub const PHOTO: u32 = 240;

/// Pictures fetched at once: someone may have liked a great many artists.
const PICTURES_AT_ONCE: usize = 24;
/// Says in the `last/genre` setting that its playlist is an album.
const ALBUM: &str = "album";
/// What the window says while the track waits for YouTube to be reached.
pub(crate) const UNREACHABLE: &str = "Couldn't reach YouTube. Drift keeps trying.";
/// The setting with the ids of the album's songs still in Up next, in its order.
const ALBUM_LEFT: &str = "last/albumLeft";
/// What [`Command::PlayUrl`] plays goes by this id, as it has no video's.
const FILE: &str = "file";
/// Pulls each track toward one loudness, about the -14 LUFS YouTube's own player aims for.
const NORMALIZE: &str = "dynaudnorm=r=0.15";

/// mpv's `loop-file` for repeating the track or not.
fn loop_file(repeat: bool) -> &'static str {
    if repeat { "inf" } else { "no" }
}

/// The genre has a name and something to load its playlists from: a catalog page, a search or one playlist.
fn playable(genre: &Genre) -> bool {
    !genre.title.is_empty() && !(genre.params.is_empty() && genre.query.is_empty() && genre.playlist.is_empty())
}

/// The page of the artist with this name, empty if there is none: the one named so, or whose name it is a part of, as
/// "Simon" is of "Simon & Garfunkel", or the first with a page, as a playlist calls an artist by the channel's name.
fn page_of(artists: &[(String, String)], name: &str) -> String {
    let lower = name.to_lowercase();
    let named = artists.iter().find(|(artist, _)| artist.to_lowercase() == lower);
    let part = || artists.iter().find(|(artist, _)| artist.to_lowercase().contains(&lower));
    let first = || artists.iter().find(|(_, page)| !page.is_empty());
    named.or_else(part).or_else(first).map(|(_, page)| page.clone()).unwrap_or_default()
}

/// A cover, square, as RGBA bytes (not premultiplied), row by row.
#[derive(Debug)]
pub struct Cover {
    /// Its width and height in pixels.
    pub side: u32,
    /// `side * side * 4` bytes.
    pub rgba: Vec<u8>,
}

/// What the window and the media controls ask for, as `Backend`'s invokables.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// A playlist link starts its radio, a song's link the song's; anything else searches.
    Submit(String),
    /// Empties the search results.
    ClearResults,
    /// Endless radio of songs like this search result.
    PlaySimilar(usize),
    /// Home shows, so what it lacks is fetched: the moods and genres, and covers that failed before.
    OpenHome,
    /// The liked songs show, so their covers are wanted from now on.
    OpenLiked,
    /// Any genre at all, as a search for its playlists.
    PlayQuery(String),
    /// Radio from one playlist the search found.
    PlayPlaylist(usize),
    /// Opens the card of the artist of this name of the song with this video id. The name may be a part of the
    /// artist's own, as the window only has all of the song's artists in one text.
    OpenArtistOf(String, String),
    /// Opens the card of the artist with this page and name.
    OpenArtist(String, String),
    /// Opens the card of an artist the search found.
    OpenFoundArtist(usize),
    /// Closes the artist's card.
    CloseArtist,
    /// Likes the artist on the card, or takes the like back.
    ToggleArtistLike,
    /// Radio from the songs of the artist on the card.
    PlayArtist,
    /// Endless radio of songs like this top song on the card, by its id.
    PlayArtistSong(String),
    /// This release on the card, by its id: its songs in order, then radio from them.
    PlayRelease(String),
    /// Endless radio of a mood or genre, by its index in [`Snapshot::genres`].
    PlayGenre(usize),
    /// The radio of a track known only by its id, as a `drift://` link gives it.
    PlayId(String),
    /// Plays the track the last run ended on, from where it stopped.
    Resume,
    /// Pause or play, or start the radio again.
    TogglePause,
    /// Play if paused.
    Play,
    /// Pause if playing.
    Pause,
    /// The next track.
    Next,
    /// Back to the track before.
    Previous,
    /// Skip this track and keep it out of every radio.
    Dislike,
    /// Likes the current track, or takes its like back.
    ToggleLike,
    /// Takes back the like of the song with this id.
    Unlike(String),
    /// Radio from the liked songs, in turn.
    PlayLikes,
    /// Endless radio of songs like this liked one, by its id.
    PlayLiked(String),
    /// Plays this track from Up next and rebuilds Up next from its radio.
    PlayQueued(usize),
    /// Moves this song in Up next to the top, by its id and the row it was drawn on.
    PlayNext(String, usize),
    /// Likes this song in Up next, or takes its like back, by its id.
    LikeQueued(String),
    /// Takes this song out of Up next, by its id and the row it was drawn on.
    RemoveQueued(String, usize),
    /// Takes back the last removal from Up next, or the last dislike ([`Snapshot::undo`]).
    Undo,
    /// Whether the full window shows, and so the small covers ([`Snapshot::row_covers`]).
    RowCovers(bool),
    /// Whether the page with the lyrics is open: they are only asked for while it is.
    ShowLyrics(bool),
    /// Jump by this many seconds.
    Seek(i64),
    /// Jump to this second.
    SeekTo(i64),
    /// Jumps to the start of this line of the lyrics, those of the track with this id.
    PlayLine(String, usize),
    /// Change the volume by this much.
    ChangeVolume(i64),
    /// Set the volume, 0–100.
    SetVolume(i64),
    /// Level the loudness of tracks.
    SetNormalize(bool),
    /// Play the current track over and over; Next still moves on.
    SetRepeat(bool),
    /// Signs in to YouTube with the cookies of the next browser found, or of none after the
    /// last, so a Premium account plays in its quality.
    NextBrowser,
    /// The language moods and genres are named in.
    SetLanguage(String),
    /// Plays a file or URL straight in mpv, outside the radio (`--play`, for measuring).
    PlayUrl(String),
}

/// A section of moods and genres, each with its index for [`Command::PlayGenre`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GenreSection {
    /// "Moods & moments", "Genres", "More genres".
    pub title: String,
    /// Each genre's name and index.
    pub genres: Vec<(String, usize)>,
}

/// Which parts of a [`Snapshot`] changed since the one before, as `Backend`'s signals.
pub mod changed {
    /// The track playing.
    pub const CURRENT: u32 = 1;
    /// Playing or paused.
    pub const PLAYING: u32 = 1 << 1;
    /// The second it is at.
    pub const POSITION: u32 = 1 << 2;
    /// Its length.
    pub const DURATION: u32 = 1 << 3;
    /// The volume.
    pub const VOLUME: u32 = 1 << 4;
    /// Up next.
    pub const UPCOMING: u32 = 1 << 5;
    /// Search results: songs, playlists and artists.
    pub const RESULTS: u32 = 1 << 6;
    /// The status line.
    pub const STATUS: u32 = 1 << 7;
    /// The error line.
    pub const ERROR: u32 = 1 << 8;
    /// The moods and genres, or their loading.
    pub const GENRES: u32 = 1 << 9;
    /// The mood or genre playing, or whether the liked songs are.
    pub const GENRE: u32 = 1 << 10;
    /// Loudness leveling.
    pub const NORMALIZE: u32 = 1 << 11;
    /// The playlist link.
    pub const PLAYLIST_URL: u32 = 1 << 12;
    /// The cover.
    pub const COVER: u32 = 1 << 13;
    /// The current track's codec and bitrate.
    pub const QUALITY: u32 = 1 << 14;
    /// The browser signed in through.
    pub const COOKIES: u32 = 1 << 15;
    /// Repeating the current track.
    pub const REPEAT: u32 = 1 << 16;
    /// The liked songs.
    pub const LIKES: u32 = 1 << 17;
    /// What can be undone.
    pub const UNDO: u32 = 1 << 18;
    /// The small covers.
    pub const ROW_COVERS: u32 = 1 << 19;
    /// The liked songs played most.
    pub const MOST_PLAYED: u32 = 1 << 20;
    /// The artist's card, or its loading.
    pub const ARTIST: u32 = 1 << 21;
    /// The pictures of artists and releases.
    pub const PICTURES: u32 = 1 << 22;
    /// The liked artists.
    pub const LIKED_ARTISTS: u32 = 1 << 23;
    /// How often the songs of [`MOST_PLAYED`] have ([`Snapshot::plays`]).
    pub const PLAYS: u32 = 1 << 24;
    /// The lyrics, or their loading.
    pub const LYRICS: u32 = 1 << 25;
    /// The line being sung.
    pub const LYRICS_LINE: u32 = 1 << 26;
}

/// What [`Command::Undo`] would take back, for the window to say.
#[derive(Clone, Debug, PartialEq)]
pub struct Undo {
    /// The song's title, empty while only its id is known.
    pub title: String,
    /// It was disliked; if not, it was taken out of Up next.
    pub disliked: bool,
}

/// The current track's lyrics, as far as they are known.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum LyricsState {
    /// Nobody has asked for them.
    #[default]
    Unasked,
    /// On their way.
    Loading,
    /// YouTube Music has none for this track.
    Missing,
    /// They couldn't be loaded; opening the page again asks again.
    Failed,
    /// Here they are.
    Found(Arc<Lyrics>),
}

/// What the window shows: a copy, swapped whole on each change. The lists
/// are shared between snapshots until they change.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The track playing; its id is empty before the first.
    pub current: Track,
    /// A track is loaded and not paused.
    pub playing: bool,
    /// Whole seconds into it.
    pub position: i64,
    /// Its length in seconds.
    pub duration: i64,
    /// 0–100.
    pub volume: i64,
    /// Loudness leveling is on.
    pub normalize: bool,
    /// The current track plays over and over.
    pub repeat: bool,
    /// "Searching…", "Loading playlist…".
    pub status: String,
    /// The last thing that went wrong, empty if nothing.
    pub error: String,
    /// The next tracks.
    pub upcoming: Arc<Vec<Track>>,
    /// Songs the search found.
    pub results: Arc<Vec<Track>>,
    /// Playlists the search found.
    pub playlists: Arc<Vec<Playlist>>,
    /// Artists the search found.
    pub artists: Arc<Vec<Tile>>,
    /// The artist whose card is open; only the name while it loads.
    pub artist: Option<Arc<Artist>>,
    /// The card is loading.
    pub loading_artist: bool,
    /// Whether that artist is liked.
    pub artist_liked: bool,
    /// The liked artists, the newest like first, with nothing in their details.
    pub liked_artists: Arc<Vec<Tile>>,
    /// The pictures on the card and the liked artists' photos, while the full window shows; see [`Snapshot::picture`].
    pub pictures: Arc<Pictures>,
    /// The search the results are for.
    pub query: String,
    /// The catalog's sections, then Drift's own.
    pub genres: Arc<Vec<GenreSection>>,
    /// The catalog is loading.
    pub loading_genres: bool,
    /// The mood or genre the radio plays, empty for a playlist or a song.
    pub genre: String,
    /// The liked songs, the newest like first.
    pub likes: Arc<Vec<Track>>,
    /// Up to [`HOME_SONGS`] of them, those played most first, of equals the newer like.
    pub most_played: Arc<Vec<Track>>,
    /// How often each of those played.
    pub plays: Arc<Vec<u32>>,
    /// The current track is a liked one.
    pub liked: bool,
    /// The radio plays from the liked songs.
    pub likes_radio: bool,
    /// The playlist link last started.
    pub playlist_url: String,
    /// `Previous` has somewhere to go.
    pub has_previous: bool,
    /// The radio follows mix after mix from one searched song.
    pub chain: bool,
    /// The current track's cover and its id.
    pub cover: Option<(String, Arc<Cover>)>,
    /// Small covers of the songs in Up next and of [`most_played`](Self::most_played), by video id,
    /// while the full window shows.
    pub row_covers: Arc<HashMap<String, Arc<Cover>>>,
    /// "Opus 256 kbps": the current track's stream, empty if mpv found it itself.
    pub quality: String,
    /// The browser whose YouTube sign-in yt-dlp uses ("Firefox"), empty for none.
    pub cookies: String,
    /// The last removal or dislike, while it can be undone.
    pub undo: Option<Undo>,
    /// The current track's lyrics.
    pub lyrics: LyricsState,
    /// The line of them being sung, if they have times and the first has begun.
    pub lyrics_line: Option<usize>,
    /// What changed since the snapshot before: [`changed`] bits.
    pub changed: u32,
}

impl Snapshot {
    /// True if any of these [`changed`] bits are set.
    pub fn changed(&self, bits: u32) -> bool {
        self.changed & bits != 0
    }

    /// The picture at this address, asked for in this many pixels a side.
    pub fn picture(&self, url: &str, side: u32) -> Option<&Arc<Cover>> {
        self.pictures.get(&(url.to_owned(), side))
    }
}

/// Pictures by their address and the pixels a side they were asked for in, as an artist's photo may be on the card and,
/// smaller, among the liked artists.
pub type Pictures = HashMap<(String, u32), Arc<Cover>>;

/// What the engine's thread receives.
#[derive(Debug)]
pub enum Message {
    /// From the window or the media controls.
    Command(Command),
    /// A YouTube Music answer for the request with this token.
    Reply(u64, Result<Vec<u8>, String>),
    /// The playlist's yt-dlp run with this token ended.
    Fetched(u64, Outcome),
    /// The stream resolve with this token, for this video, ended; true if YouTube refuses the
    /// link it found ([`net::refuses_stream`](crate::net::refuses_stream)).
    Resolved(u64, String, Outcome, bool),
    /// The links run with this token found one; it may go on to its next video.
    Link(u64, Link),
    /// The links run with this token ended.
    LinksEnded(u64, Outcome),
    /// The direct links run with this token ended.
    DirectEnded(u64),
    /// From mpv.
    Mpv(mpv::Event),
    /// The wait after a failed mix lookup, or a failed load of a playlist or genre, is over.
    Refill,
    /// The wait with this token, after YouTube couldn't be reached for a link, is over.
    LookAgain(u64),
    /// A cover arrived.
    Cover(String, Option<Arc<Cover>>),
    /// A picture of an artist or a release arrived, by its address and the size it was asked for in.
    Picture((String, u32), Option<Arc<Cover>>),
    /// The demo's clock.
    Tick,
    /// This newer yt-dlp than Drift's own was downloaded, to be put in its place.
    YtdlpDownloaded(String),
    /// The update of Drift's own yt-dlp ended.
    YtdlpUpdated(tools::YtdlpUpdate),
    /// Drift quits: says so once everything is saved and mpv has ended. `run` takes it.
    Quit(Sender<()>),
}

/// A stream link [`Io::find_links`] or [`Io::direct_links`] found.
#[derive(Clone, Debug)]
pub struct Link {
    /// The video's id.
    pub id: String,
    /// yt-dlp's "opus 144", or the same from the player's answer.
    pub format: String,
    /// The link.
    pub url: String,
    /// YouTube refuses it ([`net::refuses_stream`](crate::net::refuses_stream)).
    pub refused: bool,
}

/// The engine's effects on the world.
pub trait Io {
    /// Posts to YouTube Music; the answer comes as [`Message::Reply`].
    fn post(&mut self, token: u64, request: Request);
    /// Runs `yt-dlp --flat-playlist -J`; the end comes as [`Message::Fetched`].
    fn fetch_playlist(&mut self, token: u64, url: &str);
    /// Kills that run.
    fn kill_fetch(&mut self);
    /// Runs `yt-dlp -g` for a video and tries the link it finds; the end comes as [`Message::Resolved`].
    fn resolve(&mut self, token: u64, id: &str);
    /// Looks for the links of several videos in one yt-dlp, the quick way, which finds none for a few
    /// videos that [`resolve`](Self::resolve) does. Each comes as [`Message::Link`] once it is found
    /// and tried, in the order of `ids`, and the end as [`Message::LinksEnded`].
    fn find_links(&mut self, token: u64, ids: &[String]);
    /// Asks YouTube's player for the links of these videos, one by one, without yt-dlp
    /// ([`direct::link`](crate::direct::link)). Each found comes as [`Message::Link`], in the order
    /// of `ids`, why one isn't goes into the log, and the end comes as [`Message::DirectEnded`].
    fn direct_links(&mut self, token: u64, ids: &[String]);
    /// Signs yt-dlp's runs from now on in with this browser's cookies, none if empty.
    fn set_cookies(&mut self, browser: &str);
    /// The browsers yt-dlp could take cookies from, by its names for them.
    fn browsers(&self) -> Vec<String>;
    /// The command that updates yt-dlp, for the window to show; empty when Drift updates it itself.
    fn ytdlp_update(&self) -> String;
    /// Looks for a newer yt-dlp than the one that came with Drift (Windows') and downloads it, which comes
    /// as [`Message::YtdlpDownloaded`], or as [`Message::YtdlpUpdated`] if there is none to install.
    /// False if there is none of Drift's own.
    fn update_ytdlp(&mut self) -> bool;
    /// Puts the one downloaded, this version, in the old one's place, while no yt-dlp runs; how it went
    /// comes as [`Message::YtdlpUpdated`].
    fn install_ytdlp(&mut self, version: &str);
    /// Kills the run of [`resolve`](Self::resolve) or [`find_links`](Self::find_links), or stops
    /// that of [`direct_links`](Self::direct_links) after the video it is on.
    fn kill_resolve(&mut self);
    /// Sends mpv a command; it waits while mpv isn't running.
    fn mpv_command(&mut self, args: Value);
    /// Loads `url` in mpv, starting it if needed, to play at once or to wait `paused`. Its start
    /// comes as [`mpv::Event::Started`] with this `number`.
    fn mpv_load(&mut self, number: u64, url: &str, paused: bool);
    /// Sends [`Message::Refill`] after `delay`.
    fn refill_after(&mut self, delay: Duration);
    /// Sends [`Message::LookAgain`] with this token after `delay`.
    fn look_again_after(&mut self, token: u64, delay: Duration);
    /// Fetches a cover; it comes as [`Message::Cover`].
    fn fetch_cover(&mut self, id: &str);
    /// Fetches a picture of this many pixels a side; it comes as [`Message::Picture`].
    fn fetch_picture(&mut self, url: &str, side: u32);
    /// Now.
    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct Stream {
    /// Empty: yt-dlp failed, mpv tries the watch page itself.
    url: String,
    /// "Opus 256 kbps".
    quality: String,
    expiry: Instant,
}

/// A yt-dlp, or [`Io::direct_links`], looking for stream links.
struct Run {
    token: u64,
    /// The videos it hasn't answered for yet, in its order.
    ids: Vec<String>,
    started: Instant,
    /// It is [`Io::direct_links`]' run.
    direct: bool,
}

impl Run {
    /// True if waiting for this run's link to `id` beats starting a run for it: each video before it
    /// takes yt-dlp about a second, and a new run would spend again the time this one has run, on
    /// starting. A direct run has nothing to start, so only the video it is on is worth waiting for.
    fn worth_waiting(&self, id: &str, now: Instant) -> bool {
        let ahead = self.ids.iter().position(|i| i == id);
        if self.direct {
            return ahead == Some(0);
        }
        ahead.is_some_and(|ahead| now.duration_since(self.started).as_secs() >= ahead as u64)
    }
}

/// How far an update of Drift's own yt-dlp has got.
#[derive(Clone, Debug, PartialEq, Eq)]
enum YtdlpStage {
    /// None is under way.
    Idle,
    /// A newer one is looked for and downloaded, while the old one goes on working.
    Downloading,
    /// This version waits for the last yt-dlp to end.
    Downloaded(String),
    /// It takes the old one's place.
    Installing,
}

/// What a genre request in flight is for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum GenreStage {
    /// The page or search listing its playlists; `community` for users' playlists.
    Page { community: bool },
    /// One of its playlists' songs.
    Playlist,
}

/// What the request in flight for an artist's card is for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ArtistStage {
    /// The song, which links to its artist's page.
    Song,
    /// That page.
    Page,
}

/// What the pending lyrics request is for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LyricsStage {
    /// The song, which links to its lyrics' page.
    Song,
    /// That page with the lines' times.
    Timed,
    /// The page without them, as some lyrics have none.
    Plain,
}

/// The radio a new playlist or genre takes over from, until that has loaded.
struct Kept {
    radio: RadioQueue<SplitMix64>,
    chain: bool,
    genre: Genre,
    likes_radio: bool,
    playlist_url: String,
    /// The song whose mix was being looked up.
    mix_seed: Option<Track>,
    waiting: bool,
}

/// How much of the current track was heard since it started.
#[derive(Clone, Copy, Default)]
struct Play {
    /// Seconds played, without those skipped over.
    heard: f64,
    /// The second it was at last; none after a seek, as the next one doesn't follow on from it.
    at: Option<f64>,
    /// It is among the song's plays already.
    counted: bool,
}

/// What [`Command::Undo`] takes back, with what it needs for that.
enum Undoable {
    /// A song taken out of Up next.
    Removed {
        track: Track,
        /// The row it was on.
        row: usize,
        /// The songs that followed it, by id.
        after: Vec<String>,
        /// The song that leads a song's radio on in its place, by id, if it was to lead.
        lead: Option<String>,
    },
    /// A disliked song.
    Disliked {
        track: Track,
        /// The second it was at.
        position: i64,
        /// What was heard of it.
        play: Play,
        /// Its like, and its place among them.
        like: Option<(usize, Track)>,
    },
}

impl Undoable {
    /// The song it brings back.
    fn track(&self) -> &Track {
        match self {
            Self::Removed { track, .. } | Self::Disliked { track, .. } => track,
        }
    }
}

/// The radio itself, as `Backend`.
pub struct Backend<I: Io> {
    io: I,
    i18n: I18n,
    settings: settings::Shared,
    rng: SplitMix64,
    next_token: u64,

    fetch: Option<u64>,
    mix_request: Option<u64>,
    search_request: Option<u64>,
    playlist_search_request: Option<u64>,
    artist_search_request: Option<u64>,
    artist_request: Option<(u64, ArtistStage)>,
    lyrics_request: Option<(u64, LyricsStage)>,
    genres_request: Option<u64>,
    genre_request: Option<(u64, GenreStage)>,

    genres: Vec<Genre>,
    catalog_regions: Vec<String>,
    catalog_region: String,
    catalog: Vec<Genre>,
    /// A region's moods couldn't be loaded, so `genres` may be only a part.
    catalog_failed: bool,
    query: String,
    language: String,
    genre: Genre,
    genre_playlists: Vec<String>,
    genre_seeds: Vec<Track>,
    likes: Likes,
    /// Those Home shows, as [`Likes::most_played`] last gave them.
    most_played: Arc<Vec<Track>>,
    /// How often each of those played.
    plays: Arc<Vec<u32>>,
    /// The liked songs lead the radio.
    likes_radio: bool,
    results: Vec<Track>,
    playlists: Vec<Playlist>,
    artists: Vec<Tile>,

    /// The artist whose card is open; only the name while it loads.
    artist: Option<Arc<Artist>>,
    /// The id of that artist's page, empty until it is known.
    artist_id: String,
    liked_artists: LikedArtists,

    lyrics: LyricsState,
    /// The video id of the track they are for.
    lyrics_of: String,
    /// The page they are on, while they load.
    lyrics_page: String,
    lyrics_line: Option<usize>,
    /// The window's page with them is open.
    lyrics_shown: bool,

    /// The pictures on the card and the liked artists' photos, while the full window shows.
    pictures: Pictures,
    /// Those asked for. One that couldn't be fetched stays here, so it isn't asked for again while it is to show.
    asked_pictures: HashSet<(String, u32)>,
    /// Those underway, also for a card closed since.
    coming_pictures: HashSet<(String, u32)>,

    /// The yt-dlp looking for stream links.
    resolving: Option<Run>,
    /// Videos [`Io::find_links`] found nothing for, each left to a [`Io::resolve`] of its own.
    missed_links: HashSet<String>,
    /// Signed out, links are asked of YouTube's player first ([`Io::direct_links`]). The tests of
    /// yt-dlp's ways turn it off.
    direct: bool,
    /// Videos [`Io::direct_links`] found nothing for, each left to yt-dlp's ways.
    missed_direct: HashSet<String>,
    /// Videos in a row [`Io::direct_links`] found nothing for.
    direct_misses: u32,
    /// Direct links rest until then, after [`DIRECT_MISSES`].
    direct_rest: Option<Instant>,
    /// The videos whose links YouTube refused, and how many in a row.
    refused_links: HashMap<String, u32>,
    streams: HashMap<String, Stream>,
    awaiting_stream: bool,
    /// YouTube couldn't be reached: no link is looked for until the [`Message::LookAgain`] with this token.
    look_again: Option<u64>,
    /// How many times in a row it couldn't.
    unreached: u32,
    /// The video it was last waited for, and whether YouTube said something about another since.
    lost: Option<String>,
    other_since: bool,
    /// Where the current track was as its link was last looked for anew, after mpv couldn't play it on.
    looked_at: Option<i64>,

    playlist_url: String,
    /// What the playlist or genre loading took over from; it goes on if that can't be loaded.
    kept: Option<Kept>,
    /// Failed loads in a row of the playlist or genre, with no radio to go back to.
    load_failures: u32,
    /// A [`Message::Refill`] that tries the load again is on its way.
    load_retry_due: bool,
    status: String,
    /// "Loading…" while the current track has to wait for its link, until it is heard. Shown when there is
    /// no other status.
    loading: String,
    error: String,
    error_clears_on_play: bool,
    /// It does once another track is the current one.
    error_clears_on_next: bool,
    failures: u32,
    play_failures: u32,
    mix_seed: Track,
    /// That song was queued itself as its mix was asked for.
    seed_queued: bool,
    /// The mixes bring nothing, though what was heard may come again.
    exhausted: bool,
    chain: bool,
    radio: RadioQueue<SplitMix64>,
    current: Track,
    play: Play,
    history: Vec<Track>,
    /// The last removal or dislike, until another radio starts.
    undo: Option<Undoable>,
    waiting: bool,
    /// As mpv says, or as asked while the track has yet to be loaded.
    paused: bool,
    loaded_stream: bool,
    /// The number of the last load in mpv.
    loads: u64,
    /// That load's file has yet to start, so a position that comes is the one's before it.
    starting: bool,
    /// It is a page mpv hasn't opened yet, with a yt-dlp of its own.
    opening_page: bool,
    /// The current track has ended or failed, or mpv went away with it.
    ended: bool,
    resuming: bool,
    normalize: bool,
    /// mpv's `loop-file` is on, the `repeat` setting.
    repeat: bool,
    /// yt-dlp's name of the browser signed in through, the `cookies` setting.
    cookies: String,
    /// The sign-in didn't work this run, so yt-dlp goes without it.
    cookies_broken: bool,
    /// It was turned on in this run, so the window says if it doesn't work.
    cookies_chosen: bool,
    /// A track yt-dlp failed on signed in, being resolved again without the sign-in:
    /// that run's token, what the signed-in one said, and whether that said yt-dlp is out of date.
    signed_out_retry: Option<(u64, String, bool)>,
    /// yt-dlp's last run failed in a way a newer yt-dlp fixes, and the window says so.
    ytdlp_outdated: bool,
    /// The update of Drift's own yt-dlp.
    ytdlp_stage: YtdlpStage,
    /// The old one fails, so what needs yt-dlp waits for the new one from the start.
    ytdlp_awaited: bool,
    /// The playlist loading waits for that, too; its yt-dlp has yet to start.
    fetch_held: bool,
    /// When Drift last looked for a newer yt-dlp of its own.
    ytdlp_checked: Option<Instant>,
    /// That found it the latest already, or made it so.
    ytdlp_latest: bool,
    quality: String,
    position: i64,
    duration: i64,
    volume: i64,
    resume_at: i64,
    /// The second last sought to, and when, until mpv gets there.
    sought: Option<(i64, Instant)>,
    cover: Option<(String, Arc<Cover>)>,
    /// Covers of the tracks a skip or P reaches next, so they show at once.
    covers: HashMap<String, Arc<Cover>>,
    /// Covers being fetched.
    cover_requests: HashSet<String>,
    /// The full window shows, and so covers in its lists.
    rows_shown: bool,
    /// The liked songs have been opened, so theirs are wanted too.
    liked_shown: bool,
    /// Small covers of the songs there, while it is.
    row_covers: HashMap<String, Arc<Cover>>,
    /// Songs there whose covers couldn't be fetched, not asked for again while it is, but for Home's
    /// when that opens.
    failed_covers: HashSet<String>,
    demo: bool,

    changed: u32,
}

impl<I: Io> Backend<I> {
    /// The radio as the settings left it, with nothing playing.
    pub fn new(io: I, i18n: I18n, settings: settings::Shared) -> Self {
        let (playlist_url, volume, normalize, repeat, disliked, cookies) = {
            let s = settings.lock();
            (
                s.string("playlistUrl"),
                s.int("volume", 80).clamp(0, 100),
                s.bool("normalize", false),
                s.bool("repeat", false),
                s.strings("disliked"),
                s.string("cookies"),
            )
        };
        let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::from_entropy());
        for id in disliked {
            radio.dislike(id);
        }
        let mut backend = Self {
            io,
            i18n,
            settings,
            rng: SplitMix64::from_entropy(),
            next_token: 0,
            fetch: None,
            mix_request: None,
            search_request: None,
            playlist_search_request: None,
            artist_search_request: None,
            artist_request: None,
            lyrics_request: None,
            genres_request: None,
            genre_request: None,
            genres: Vec::new(),
            catalog_regions: Vec::new(),
            catalog_region: String::new(),
            catalog: Vec::new(),
            catalog_failed: false,
            query: String::new(),
            language: String::new(),
            genre: Genre::default(),
            genre_playlists: Vec::new(),
            genre_seeds: Vec::new(),
            likes: Likes::in_memory(),
            most_played: Arc::default(),
            plays: Arc::default(),
            likes_radio: false,
            results: Vec::new(),
            playlists: Vec::new(),
            artists: Vec::new(),
            artist: None,
            artist_id: String::new(),
            liked_artists: LikedArtists::default(),
            lyrics: LyricsState::default(),
            lyrics_of: String::new(),
            lyrics_page: String::new(),
            lyrics_line: None,
            lyrics_shown: false,
            pictures: HashMap::new(),
            asked_pictures: HashSet::new(),
            coming_pictures: HashSet::new(),
            resolving: None,
            missed_links: HashSet::new(),
            direct: true,
            missed_direct: HashSet::new(),
            direct_misses: 0,
            direct_rest: None,
            refused_links: HashMap::new(),
            streams: HashMap::new(),
            awaiting_stream: false,
            look_again: None,
            unreached: 0,
            lost: None,
            other_since: false,
            looked_at: None,
            playlist_url,
            kept: None,
            load_failures: 0,
            load_retry_due: false,
            status: String::new(),
            loading: String::new(),
            error: String::new(),
            error_clears_on_play: false,
            error_clears_on_next: false,
            failures: 0,
            play_failures: 0,
            mix_seed: Track::default(),
            seed_queued: false,
            exhausted: false,
            chain: false,
            radio,
            current: Track::default(),
            play: Play::default(),
            history: Vec::new(),
            undo: None,
            waiting: false,
            paused: false,
            loaded_stream: false,
            loads: 0,
            starting: false,
            opening_page: false,
            ended: false,
            resuming: false,
            normalize,
            repeat,
            cookies,
            cookies_broken: false,
            cookies_chosen: false,
            signed_out_retry: None,
            ytdlp_outdated: false,
            ytdlp_stage: YtdlpStage::Idle,
            ytdlp_awaited: false,
            fetch_held: false,
            ytdlp_checked: None,
            ytdlp_latest: false,
            quality: String::new(),
            position: 0,
            duration: 0,
            volume,
            resume_at: 0,
            sought: None,
            cover: None,
            covers: HashMap::new(),
            cover_requests: HashSet::new(),
            rows_shown: false,
            liked_shown: false,
            row_covers: HashMap::new(),
            failed_covers: HashSet::new(),
            demo: false,
            changed: 0,
        };
        backend.io.set_cookies(&backend.cookies);
        backend.set_up_mpv();
        backend
    }

    /// Gives a new mpv the volume and the rest of what it starts without. It waits while none runs.
    fn set_up_mpv(&mut self) {
        self.io.mpv_command(json!(["set_property", "volume", self.volume]));
        self.io.mpv_command(json!(["set_property", "af", if self.normalize { NORMALIZE } else { "" }]));
        self.io.mpv_command(json!(["set_property", "loop-file", loop_file(self.repeat)]));
        self.set_mpv_cookies();
    }

    /// The liked songs, as their file left them; without this they are empty and never saved.
    pub fn set_likes(&mut self, likes: Likes) {
        self.likes = likes;
        self.likes_changed();
    }

    /// The liked artists, as their file left them; without this there are none, and they are never saved.
    pub fn set_liked_artists(&mut self, artists: LikedArtists) {
        self.liked_artists = artists;
        self.liked_artists_changed();
    }

    fn liked_artists_changed(&mut self) {
        self.emit(changed::LIKED_ARTISTS);
        self.update_pictures();
    }

    /// The liked songs, their order or a name changed.
    fn likes_changed(&mut self) {
        self.emit(changed::LIKES);
        self.rank_likes();
        if self.liked_shown {
            self.update_row_covers();
        }
    }

    /// Looks whether Home's songs, their order or their counts changed.
    fn rank_likes(&mut self) {
        let most_played = self.likes.most_played(HOME_SONGS);
        let plays: Vec<u32> = most_played.iter().map(|track| self.likes.plays(&track.id)).collect();
        if plays != *self.plays {
            self.plays = Arc::new(plays);
            self.emit(changed::PLAYS);
        }
        if most_played != *self.most_played {
            self.most_played = Arc::new(most_played);
            self.emit(changed::MOST_PLAYED);
            self.update_row_covers();
        }
    }

    /// The effects, for tests.
    #[cfg(test)]
    fn io(&mut self) -> &mut I {
        &mut self.io
    }

    fn token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    fn emit(&mut self, bits: u32) {
        self.changed |= bits;
    }

    fn tr(&self, source: &str) -> String {
        self.i18n.tr(source)
    }

    /// Handles one message.
    pub fn handle(&mut self, message: Message) {
        match message {
            Message::Command(command) => self.command(command),
            Message::Reply(token, result) => self.reply(token, result),
            Message::Fetched(token, outcome) => self.playlist_loaded(token, outcome),
            Message::Resolved(token, id, outcome, refused) => self.resolve_finished(token, &id, outcome, refused),
            Message::Link(token, link) => self.link_found(token, link),
            Message::LinksEnded(token, outcome) => self.links_ended(token, &outcome),
            Message::DirectEnded(token) => self.direct_ended(token),
            Message::Mpv(event) => self.mpv_event(event),
            Message::Refill => {
                self.load_retry_due = false;
                if self.load_failures > 0 { self.reload() } else { self.refill() }
            }
            Message::LookAgain(token) => {
                if self.look_again.take_if(|due| *due == token).is_some() {
                    if self.ytdlp_held() {
                        // Only YouTube's player can look for it, and may have been out of reach.
                        self.missed_direct.remove(&self.current.id);
                    }
                    self.resolve_next();
                }
            }
            Message::YtdlpDownloaded(version) => self.ytdlp_stage = YtdlpStage::Downloaded(version),
            Message::YtdlpUpdated(result) => self.ytdlp_updated(result),
            Message::Cover(id, cover) => self.cover_fetched(id, cover),
            Message::Picture(key, picture) => self.picture_fetched(key, picture),
            Message::Tick => {
                self.position = (self.position + 1) % self.duration.max(1);
                self.emit(changed::POSITION);
                self.follow_lyrics(self.position as f64);
            }
            Message::Quit(_) => {}
        }
        // Any of these may have ended the last yt-dlp a new one waits for.
        self.install_ytdlp();
        self.update_lyrics();
    }

    /// Runs a command.
    pub fn command(&mut self, command: Command) {
        // The demo has no network and no mpv: only what the window itself shows works.
        let local = matches!(
            command,
            Command::TogglePause
                | Command::SetLanguage(_)
                | Command::ClearResults
                | Command::ChangeVolume(_)
                | Command::SetVolume(_)
                | Command::SetNormalize(_)
                | Command::SetRepeat(_)
                | Command::ToggleLike
                | Command::Unlike(_)
                | Command::PlayNext(..)
                | Command::LikeQueued(_)
                | Command::RemoveQueued(..)
                | Command::Undo
                | Command::RowCovers(_)
                | Command::ShowLyrics(_)
                | Command::OpenLiked
                | Command::OpenArtistOf(..)
                | Command::OpenArtist(..)
                | Command::OpenFoundArtist(_)
                | Command::CloseArtist
                | Command::ToggleArtistLike
        );
        if self.demo && !local {
            return;
        }
        match command {
            Command::Submit(text) => self.submit(&text),
            Command::ClearResults => self.clear_results(),
            Command::PlaySimilar(index) => self.play_similar(index),
            Command::OpenHome => self.open_home(),
            Command::OpenLiked => self.open_liked(),
            Command::PlayQuery(query) => self.play_query(&query),
            Command::PlayPlaylist(index) => self.play_playlist(index),
            Command::OpenArtistOf(id, name) => self.open_artist_of(&id, &name),
            Command::OpenArtist(id, name) => self.open_artist(&id, &name),
            Command::OpenFoundArtist(index) => {
                if let Some(artist) = self.artists.get(index).cloned() {
                    self.open_artist(&artist.id, &artist.title);
                }
            }
            Command::CloseArtist => self.close_artist(),
            Command::ToggleArtistLike => self.toggle_artist_like(),
            Command::PlayArtist => self.play_artist(),
            Command::PlayArtistSong(id) => self.play_artist_song(&id),
            Command::PlayRelease(id) => self.play_release(&id),
            Command::PlayGenre(index) => self.play_genre(index),
            Command::PlayId(id) => self.play_id(&id),
            Command::Resume => self.resume(),
            Command::TogglePause => self.toggle_pause(),
            Command::Play if !self.playing() => self.toggle_pause(),
            Command::Pause if self.playing() => self.toggle_pause(),
            Command::Play | Command::Pause => {}
            Command::Next => self.next(),
            Command::Previous => self.previous(),
            Command::Dislike => self.dislike(),
            Command::ToggleLike => self.toggle_like(),
            Command::Unlike(id) => self.unlike(&id),
            Command::PlayLikes => self.play_likes(),
            Command::PlayLiked(id) => self.play_liked(&id),
            Command::PlayQueued(index) => self.play_queued(index),
            Command::PlayNext(id, row) => self.move_to_top(&id, row),
            Command::LikeQueued(id) => self.like_queued(&id),
            Command::RemoveQueued(id, row) => self.remove_queued(&id, row),
            Command::Undo => self.undo(),
            Command::RowCovers(on) => self.show_row_covers(on),
            Command::ShowLyrics(on) => self.show_lyrics(on),
            // A stream cut off there is another matter than one cut off where it was before.
            Command::Seek(seconds) => {
                self.looked_at = None;
                self.seek(seconds);
            }
            Command::SeekTo(seconds) => {
                self.looked_at = None;
                self.seek_to(seconds);
            }
            Command::PlayLine(id, line) => self.play_line(&id, line),
            Command::ChangeVolume(delta) => self.set_volume(self.volume + delta),
            Command::SetVolume(volume) => self.set_volume(volume),
            Command::SetNormalize(on) => self.set_normalize(on),
            Command::SetRepeat(on) => self.set_repeat(on),
            Command::NextBrowser => self.next_browser(),
            Command::SetLanguage(language) => self.set_language(&language),
            Command::PlayUrl(url) => {
                self.current = Track::new(FILE, url.clone(), "");
                self.awaiting_stream = false;
                self.set_loading(false);
                self.loaded_stream = true;
                self.paused = false;
                self.load(&url);
                self.emit(changed::CURRENT | changed::PLAYING);
            }
        }
        self.update_lyrics();
    }

    /// A track is loaded and not paused.
    pub fn playing(&self) -> bool {
        !self.current.id.is_empty() && !self.paused
    }

    /// The track playing.
    #[cfg(test)]
    fn current(&self) -> &Track {
        &self.current
    }

    /// The upcoming tracks.
    pub fn queue(&self) -> Vec<Track> {
        self.radio.queue().iter().cloned().collect()
    }

    /// The radio's queue, for tests that set it up as `Backend`'s did.
    #[cfg(test)]
    fn radio(&mut self) -> &mut RadioQueue<SplitMix64> {
        &mut self.radio
    }

    /// Queues what is new in `seed`'s mix, as `Backend::addRadio`.
    pub fn add_radio(&mut self, seed: &Track, mix: &[Track]) -> AddRadio {
        self.radio.set_current(self.current.clone());
        let update = self.radio.add_radio(seed, mix);
        if update.named_current {
            self.current.title.clone_from(&self.radio.current().title);
            self.current.artist.clone_from(&self.radio.current().artist);
            self.emit(changed::CURRENT);
            if self.likes.name(&self.current) {
                self.likes_changed();
            }
            // Disliked before its name came, with nothing to go on to: undo plays it by its name. No UNDO,
            // which would offer it anew.
            if let Some(Undoable::Disliked { track, .. }) = &mut self.undo
                && track.id == self.current.id
            {
                track.clone_from(&self.current);
            }
        }
        self.queue_changed();
        update
    }

    /// The status line.
    pub fn status(&self) -> &str {
        if self.status.is_empty() { &self.loading } else { &self.status }
    }

    /// The error line.
    #[cfg(test)]
    fn error(&self) -> &str {
        &self.error
    }

    /// The mood or genre playing.
    #[cfg(test)]
    fn genre(&self) -> &str {
        &self.genre.title
    }

    /// Changes since the last call, as [`changed`] bits.
    pub fn take_changes(&mut self) -> u32 {
        std::mem::take(&mut self.changed)
    }

    /// The state as the window shows it; lists that didn't change are shared with `previous`.
    pub fn snapshot(&self, previous: &Snapshot, changed: u32) -> Snapshot {
        let share = |bit: u32| changed & bit == 0;
        Snapshot {
            current: self.current.clone(),
            playing: self.playing(),
            position: self.position,
            duration: self.duration,
            volume: self.volume,
            normalize: self.normalize,
            repeat: self.repeat,
            status: self.status().to_owned(),
            error: self.error.clone(),
            upcoming: if share(changed::UPCOMING) { Arc::clone(&previous.upcoming) } else { Arc::new(self.queue()) },
            results: if share(changed::RESULTS) {
                Arc::clone(&previous.results)
            } else {
                Arc::new(self.results.clone())
            },
            playlists: if share(changed::RESULTS) {
                Arc::clone(&previous.playlists)
            } else {
                Arc::new(self.playlists.clone())
            },
            artists: if share(changed::RESULTS) {
                Arc::clone(&previous.artists)
            } else {
                Arc::new(self.artists.clone())
            },
            artist: self.artist.clone(),
            loading_artist: self.artist_request.is_some(),
            artist_liked: self.artist.is_some() && self.liked_artists.has(&self.artist_id),
            liked_artists: Arc::clone(self.liked_artists.list()),
            pictures: if share(changed::PICTURES) {
                Arc::clone(&previous.pictures)
            } else {
                Arc::new(self.pictures.clone())
            },
            query: self.query.clone(),
            genres: if share(changed::GENRES) { Arc::clone(&previous.genres) } else { Arc::new(self.genre_sections()) },
            loading_genres: self.genres_request.is_some(),
            genre: self.genre.title.clone(),
            likes: Arc::clone(self.likes.tracks()),
            most_played: Arc::clone(&self.most_played),
            plays: Arc::clone(&self.plays),
            liked: self.likes.get(&self.current.id).is_some(),
            likes_radio: self.likes_radio,
            playlist_url: self.playlist_url.clone(),
            has_previous: !self.history.is_empty(),
            chain: self.chain,
            cover: self.cover.clone(),
            row_covers: if share(changed::ROW_COVERS) {
                Arc::clone(&previous.row_covers)
            } else {
                Arc::new(self.row_covers.clone())
            },
            quality: self.quality.clone(),
            cookies: if self.signed_in() { tools::browser_name(&self.cookies).to_owned() } else { String::new() },
            undo: self.undo.as_ref().map(|undo| Undo {
                title: undo.track().title.clone(),
                disliked: matches!(undo, Undoable::Disliked { .. }),
            }),
            lyrics: self.lyrics.clone(),
            lyrics_line: self.lyrics_line,
            changed,
        }
    }

    /// Saves where the track is, as `~Backend` does.
    pub fn shutdown(&mut self) {
        if !self.current.id.is_empty() && !self.demo {
            let mut set = vec![("last/position", json!(self.at()))];
            // Up next may have been changed since the track started. While `waiting`, what is saved may be another radio's.
            if !self.waiting
                && let Some(left) = self.album_left()
            {
                set.push((ALBUM_LEFT, json!(left)));
            }
            self.settings.lock().update(set, &[]);
        }
        self.io.kill_fetch();
        self.io.kill_resolve();
    }

    /// The catalog's sections, then Drift's own, numbered on from the catalog's.
    fn genre_sections(&self) -> Vec<GenreSection> {
        let mut sections: Vec<GenreSection> = Vec::new();
        for (index, genre) in self.genres.iter().enumerate() {
            if sections.last().is_none_or(|s| s.title != genre.section) {
                sections.push(GenreSection { title: genre.section.clone(), genres: Vec::new() });
            }
            if let Some(section) = sections.last_mut() {
                section.genres.push((genre.title.clone(), index));
            }
        }
        sections.push(GenreSection {
            title: self.tr("More genres"),
            genres: MORE_GENRES
                .iter()
                .enumerate()
                .map(|(i, (title, _))| (self.tr(title), self.genres.len() + i))
                .collect(),
        });
        sections
    }

    fn set_language(&mut self, language: &str) {
        if language == self.language {
            return;
        }
        self.language = language.to_owned();
        if self.demo {
            self.emit(changed::GENRES);
            return;
        }
        let loaded = !self.genres.is_empty() || self.genres_request.is_some();
        self.genres_request = None;
        self.catalog.clear();
        self.genres.clear();
        self.emit(changed::GENRES);
        if loaded {
            self.load_genres();
        }
    }

    /// The songs that lead the radio in turn, as `Backend::setSeeds`.
    pub fn set_seeds(&mut self, seeds: Vec<Track>) {
        self.radio.set_seeds(seeds);
    }

    fn set_mode(&mut self) {
        let mode = if self.chain {
            Mode::Chain
        } else if !self.genre.title.is_empty() {
            Mode::Genre
        } else {
            Mode::Playlist
        };
        self.radio.set_mode(mode);
    }

    fn reset(&mut self) {
        if self.fetch.take().is_some() {
            self.io.kill_fetch();
        }
        self.mix_request = None;
        self.genre_request = None;
        self.genre_playlists.clear();
        self.genre_seeds.clear();
        let likes_radio = std::mem::take(&mut self.likes_radio);
        if !std::mem::take(&mut self.genre).title.is_empty() || likes_radio {
            self.emit(changed::GENRE);
        }
        self.set_seeds(Vec::new());
        self.radio.clear();
        self.chain = false;
        self.set_mode();
        self.failures = 0;
        self.exhausted = false;
        self.load_failures = 0;
        self.waiting = false;
        self.resuming = false;
        self.set_undo(None);
        self.set_error("", false);
        self.emit(changed::UPCOMING);
        self.update_row_covers();
    }

    /// Sets the radio aside for a playlist or genre about to load. One still loading has no songs to keep.
    fn keep_radio(&mut self) {
        if self.kept.is_none() && self.radio.has_seeds() {
            self.kept = Some(Kept {
                radio: self.radio.clone(),
                chain: self.chain,
                genre: self.genre.clone(),
                likes_radio: self.likes_radio,
                playlist_url: self.playlist_url.clone(),
                mix_seed: self.mix_request.map(|_| self.mix_seed.clone()),
                waiting: self.waiting,
            });
        }
    }

    /// Goes back to the radio set aside, with what was liked and disliked since. False if there is none.
    fn restore_radio(&mut self) -> bool {
        let Some(mut kept) = self.kept.take() else { return false };
        for id in kept.radio.disliked().difference(self.radio.disliked()).cloned().collect::<Vec<_>>() {
            kept.radio.undislike(&id);
        }
        for id in self.radio.disliked() {
            kept.radio.dislike(id.clone());
        }
        // What going back put ahead of the songs still to come.
        while let Some(track) = self.radio.queue().len().checked_sub(1).and_then(|last| self.radio.take_at(last)) {
            kept.radio.push_front(track);
        }
        self.radio = kept.radio;
        self.chain = kept.chain;
        self.genre = kept.genre;
        self.likes_radio = kept.likes_radio;
        self.playlist_url = kept.playlist_url;
        self.resuming = false;
        // The track playing may have ended meanwhile.
        self.waiting |= kept.waiting;
        if self.likes_radio {
            self.follow_likes();
        }
        self.emit(changed::GENRE | changed::PLAYLIST_URL);
        if let Some(seed) = kept.mix_seed {
            self.fetch_mix(&seed);
        }
        self.queue_changed();
        self.refill();
        true
    }

    /// Makes the liked songs' radio lead with the songs liked now.
    fn follow_likes(&mut self) {
        for track in self.likes.tracks().iter() {
            if self.radio.seeds().iter().all(|seed| seed.id != track.id) {
                self.radio.add_seed(Track { from_playlist: true, ..track.clone() });
            }
        }
        let gone: Vec<String> =
            self.radio.seeds().iter().filter(|s| self.likes.get(&s.id).is_none()).map(|s| s.id.clone()).collect();
        for id in gone {
            self.radio.remove_seed(&id);
        }
    }

    /// The playlist or genre couldn't be loaded: the radio before goes on. Without one the load is tried
    /// again, by itself if it may work in a while (`retry`), and by N or Play either way.
    fn load_failed(&mut self, error: &str, retry: bool) {
        self.set_status("");
        self.set_error(error, false);
        if self.restore_radio() {
            return;
        }
        self.load_failures += 1;
        if retry && !self.load_retry_due {
            self.load_retry_due = true;
            self.io.refill_after(Duration::from_secs(5 * u64::from(self.load_failures.min(6))));
        }
    }

    /// The playlist or genre has loaded, so there is no way back to the radio before.
    fn load_done(&mut self) {
        self.kept = None;
        if std::mem::take(&mut self.load_failures) > 0 {
            self.set_error("", false);
        }
    }

    /// Tries the playlist or genre that failed to load again, unless that is under way.
    fn reload(&mut self) {
        if self.fetch.is_some() || self.genre_request.is_some() {
            return;
        }
        if self.genre.title.is_empty() {
            self.set_status(&self.tr("Loading playlist…"));
            self.fetch_playlist();
        } else {
            self.request_genre();
        }
    }

    fn submit(&mut self, text: &str) {
        let video = video_link_id(text);
        if !video.is_empty() {
            self.play_id(&video);
        } else if is_link(text) {
            self.start(text);
        } else {
            self.search(text);
        }
    }

    fn search(&mut self, input: &str) {
        let query = input.trim();
        if query.is_empty() {
            return;
        }
        self.set_error("", false);
        self.set_status(&self.tr("Searching…"));
        self.query = query.to_owned();
        self.results.clear();
        self.playlists.clear();
        self.artists.clear();
        let token = self.token();
        self.search_request = Some(token);
        self.io.post(token, Request::new("search", json!({"query": query, "params": SONGS})));
        let token = self.token();
        self.playlist_search_request = Some(token);
        self.io.post(token, Request::new("search", json!({"query": query, "params": ALL_PLAYLISTS})));
        let token = self.token();
        self.artist_search_request = Some(token);
        // The names of artists depend on the language: "Кино" is "Kino" in English.
        let request = Request {
            language: self.names_language(),
            ..Request::new("search", json!({"query": query, "params": ARTISTS}))
        };
        self.io.post(token, request);
    }

    /// The language YouTube Music's names are asked for in.
    fn names_language(&self) -> String {
        if self.language.is_empty() { "en".to_owned() } else { self.language.clone() }
    }

    /// Said once all the searches are in.
    fn nothing_found(&mut self) {
        if self.search_request.is_none()
            && self.playlist_search_request.is_none()
            && self.artist_search_request.is_none()
            && self.results.is_empty()
            && self.playlists.is_empty()
            && self.artists.is_empty()
        {
            self.set_status(&self.tr("Nothing found."));
        }
    }

    fn clear_results(&mut self) {
        // A search still under way mustn't bring the results back.
        if self.search_request.take().is_some() && self.status == self.tr("Searching…") {
            self.set_status("");
        }
        self.playlist_search_request = None;
        self.artist_search_request = None;
        self.results.clear();
        self.playlists.clear();
        self.artists.clear();
        self.emit(changed::RESULTS);
        self.update_row_covers();
    }

    fn play_similar(&mut self, index: usize) {
        if let Some(song) = self.results.get(index).cloned() {
            self.play_song(song);
        }
    }

    /// Asks for what Home couldn't get before. Its songs stay for days, so their covers get another try,
    /// while the queue's go by.
    fn open_home(&mut self) {
        self.load_genres();
        self.failed_covers.retain(|id| self.most_played.iter().all(|track| track.id != *id));
        self.update_row_covers();
    }

    fn load_genres(&mut self) {
        let whole = !self.genres.is_empty() && !self.catalog_failed;
        if whole || self.genres_request.is_some() {
            return;
        }
        self.catalog_failed = false;
        self.catalog_regions = std::iter::once(String::new()).chain(REGIONS.iter().map(|r| (*r).to_owned())).collect();
        self.catalog.clear();
        self.fetch_catalog();
        self.emit(changed::GENRES);
    }

    fn fetch_catalog(&mut self) {
        let region = self.catalog_regions.remove(0);
        let language = self.names_language();
        let token = self.token();
        self.genres_request = Some(token);
        let request = Request {
            endpoint: "browse",
            body: json!({"browseId": "FEmusic_moods_and_genres"}),
            language,
            region: region.clone(),
            mobile: false,
        };
        self.catalog_region = region;
        self.io.post(token, request);
    }

    fn catalog_loaded(&mut self, result: Result<Vec<u8>, String>) {
        self.genres_request = None;
        match &result {
            Ok(json) => {
                drift_core::merge_genres(&mut self.catalog, &simd::parse_genres(json), &self.catalog_region);
            }
            Err(_) => self.catalog_failed = true,
        }
        if !self.catalog_regions.is_empty() {
            self.fetch_catalog();
            return;
        }
        if self.catalog.is_empty() {
            // Home has Drift's own genres without it, and asks again the next time it opens.
            let why = match &result {
                Err(e) => format!("couldn't load them: {e}"),
                Ok(_) => "YouTube Music returned none".to_owned(),
            };
            crate::log::note("moods", &why);
            self.catalog_failed = true;
        }
        // The part there was stays until the whole comes: another part may lack what is in it.
        let catalog = std::mem::take(&mut self.catalog);
        if self.genres.is_empty() || !self.catalog_failed {
            self.genres = catalog;
        }
        self.emit(changed::GENRES);
    }

    fn play_genre(&mut self, index: usize) {
        if let Some(genre) = self.genres.get(index).cloned() {
            self.start_genre(genre);
        } else if let Some((title, query)) = index.checked_sub(self.genres.len()).and_then(|i| MORE_GENRES.get(i)) {
            let genre = Genre { title: self.tr(title), query: (*query).to_owned(), ..Genre::default() };
            self.start_genre(genre);
        }
    }

    fn play_query(&mut self, input: &str) {
        let query = input.trim();
        let mut chars = query.chars();
        if let Some(first) = chars.next() {
            let title = first.to_uppercase().chain(chars).collect();
            self.start_genre(Genre { title, query: query.to_owned(), ..Genre::default() });
        }
    }

    fn play_playlist(&mut self, index: usize) {
        // Until the songs are in, the window has the rows of the search before.
        if self.search_request.is_none()
            && let Some(playlist) = self.playlists.get(index).cloned()
        {
            self.start_genre(Genre { title: playlist.title, playlist: playlist.id, ..Genre::default() });
        }
    }

    /// Opens an artist's card with only the name on it, in place of the one open.
    fn show_artist(&mut self, name: &str) {
        self.set_error("", false);
        self.artist_request = None;
        self.artist_id.clear();
        self.artist = Some(Arc::new(Artist { name: name.to_owned(), ..Artist::default() }));
        self.artist_changed();
    }

    /// A song only has its artist's name; YouTube Music's answer about it links to the page.
    fn open_artist_of(&mut self, id: &str, name: &str) {
        if id.is_empty() || id == FILE || name.is_empty() {
            return;
        }
        self.show_artist(name);
        if self.demo {
            self.demo_artist(name);
            return;
        }
        let token = self.token();
        self.artist_request = Some((token, ArtistStage::Song));
        self.io.post(token, Request::new("next", json!({"videoId": id, "isAudioOnly": true})));
    }

    fn open_artist(&mut self, id: &str, name: &str) {
        self.show_artist(name);
        if self.demo {
            self.demo_artist(name);
        } else {
            self.request_artist(id);
        }
    }

    fn request_artist(&mut self, id: &str) {
        let token = self.token();
        self.artist_request = Some((token, ArtistStage::Page));
        id.clone_into(&mut self.artist_id);
        let language = self.names_language();
        self.io.post(token, Request { language, ..Request::new("browse", json!({"browseId": id})) });
    }

    fn artist_answered(&mut self, stage: ArtistStage, result: Result<Vec<u8>, String>) {
        let name = self.artist.as_ref().map(|artist| artist.name.clone()).unwrap_or_default();
        let error = match (stage, result) {
            (_, Err(e)) => arg(&self.tr("Couldn't load %1: %2"), &[&name, &e]),
            (ArtistStage::Song, Ok(json)) => {
                let id = page_of(&simd::parse_track_artists(&json), &name);
                if !id.is_empty() {
                    self.request_artist(&id);
                    return;
                }
                arg(&self.tr("YouTube Music has no page for %1."), &[&name])
            }
            (ArtistStage::Page, Ok(json)) => {
                if let Some(artist) = simd::parse_artist(&json) {
                    self.artist = Some(Arc::new(artist));
                    if self.shown_artist().is_some_and(|artist| self.liked_artists.refresh(&artist)) {
                        self.emit(changed::LIKED_ARTISTS);
                    }
                    self.artist_changed();
                    return;
                }
                arg(&self.tr("YouTube Music has no page for %1."), &[&name])
            }
        };
        self.close_artist();
        // It has nothing to do with the radio, so the next track to play takes it away, not the current one.
        self.set_error(&error, false);
        self.error_clears_on_next = true;
    }

    fn close_artist(&mut self) {
        self.artist_request = None;
        if self.artist.take().is_some() {
            self.artist_changed();
        }
    }

    /// Tells of another card, or none, and fetches what it shows.
    fn artist_changed(&mut self) {
        self.emit(changed::ARTIST);
        self.update_pictures();
        self.update_row_covers();
    }

    /// The page with the lyrics opened or closed. Opened again, it asks again for those that couldn't be loaded.
    fn show_lyrics(&mut self, on: bool) {
        self.lyrics_shown = on;
        if on && self.lyrics == LyricsState::Failed {
            self.set_lyrics(LyricsState::Unasked);
        }
    }

    /// Lets go of another track's lyrics, and asks for the current one's while the window shows them.
    fn update_lyrics(&mut self) {
        if self.lyrics_of != self.current.id {
            self.lyrics_of.clone_from(&self.current.id);
            self.lyrics_request = None;
            self.set_lyrics(LyricsState::Unasked);
        }
        let shown = self.lyrics_shown && self.rows_shown;
        if !shown || self.lyrics != LyricsState::Unasked || self.current.id.is_empty() {
            return;
        }
        if self.demo {
            self.set_lyrics(LyricsState::Found(Arc::new(demo_lyrics(self.duration))));
        } else if self.current.id == FILE {
            self.set_lyrics(LyricsState::Missing);
        } else {
            self.set_lyrics(LyricsState::Loading);
            let song = json!({"videoId": self.current.id, "isAudioOnly": true});
            self.ask_lyrics(LyricsStage::Song, Request::new("next", song));
        }
    }

    fn ask_lyrics(&mut self, stage: LyricsStage, request: Request) {
        let token = self.token();
        self.lyrics_request = Some((token, stage));
        self.io.post(token, request);
    }

    /// Asks for the page of the lyrics, with the lines' times or without. Not if the window's page was closed
    /// meanwhile: opened again, it starts anew.
    fn ask_lyrics_page(&mut self, stage: LyricsStage) {
        if !(self.lyrics_shown && self.rows_shown) {
            self.set_lyrics(LyricsState::Unasked);
            return;
        }
        let request = Request {
            language: self.names_language(),
            mobile: stage == LyricsStage::Timed,
            ..Request::new("browse", json!({"browseId": self.lyrics_page}))
        };
        self.ask_lyrics(stage, request);
    }

    fn lyrics_answered(&mut self, stage: LyricsStage, result: Result<Vec<u8>, String>) {
        let lyrics = match (stage, &result) {
            (LyricsStage::Song, Ok(json)) => {
                self.lyrics_page = simd::parse_lyrics_page(json);
                if self.lyrics_page.is_empty() {
                    LyricsState::Missing
                } else {
                    self.ask_lyrics_page(LyricsStage::Timed);
                    return;
                }
            }
            // The app's answer is the likelier to change or fail; the web player's has the words at least.
            (LyricsStage::Timed, answer) => match answer.as_ref().ok().and_then(|json| simd::parse_lyrics(json)) {
                Some(lyrics) => LyricsState::Found(Arc::new(lyrics)),
                None => {
                    self.ask_lyrics_page(LyricsStage::Plain);
                    return;
                }
            },
            (LyricsStage::Plain, Ok(json)) => {
                simd::parse_lyrics(json).map_or(LyricsState::Missing, |lyrics| LyricsState::Found(Arc::new(lyrics)))
            }
            (LyricsStage::Song | LyricsStage::Plain, Err(_)) => LyricsState::Failed,
        };
        self.set_lyrics(lyrics);
    }

    fn set_lyrics(&mut self, lyrics: LyricsState) {
        if lyrics != self.lyrics {
            self.lyrics = lyrics;
            self.emit(changed::LYRICS);
        }
        // To the second for now; mpv's next position says it exactly.
        self.follow_lyrics(self.position as f64);
    }

    /// Finds the line sung at this second.
    fn follow_lyrics(&mut self, second: f64) {
        let line = match &self.lyrics {
            LyricsState::Found(lyrics) => lyrics.line_at(second),
            _ => None,
        };
        if line != self.lyrics_line {
            self.lyrics_line = line;
            self.emit(changed::LYRICS_LINE);
        }
    }

    /// The artist on the card as one to like; none while the card loads.
    fn shown_artist(&self) -> Option<Tile> {
        let artist = self.artist.as_ref().filter(|_| self.artist_request.is_none() && !self.artist_id.is_empty())?;
        let (title, picture) = (artist.name.clone(), artist.photo.clone());
        Some(Tile { id: self.artist_id.clone(), title, picture, details: String::new() })
    }

    fn toggle_artist_like(&mut self) {
        if let Some(artist) = self.shown_artist() {
            self.liked_artists.toggle(artist);
            self.liked_artists_changed();
        }
    }

    fn play_artist(&mut self) {
        if let Some(artist) = self.artist.clone() {
            // Without a playlist there is nothing to play, and `start_genre` does nothing.
            let (title, playlist) = (artist.name.clone(), artist.playlist.clone());
            self.start_genre(Genre { title, playlist, ..Genre::default() });
        }
    }

    fn play_artist_song(&mut self, id: &str) {
        let song = self.artist.as_ref().and_then(|artist| artist.songs.iter().find(|song| song.id == id));
        if let Some(song) = song.cloned() {
            self.play_song(song);
        }
    }

    fn play_release(&mut self, id: &str) {
        let release = self.artist.as_ref().and_then(|artist| artist.releases.iter().find(|release| release.id == id));
        if let Some(Tile { id: playlist, title, .. }) = release.cloned() {
            self.start_genre(Genre { title, playlist, album: true, ..Genre::default() });
        }
    }

    /// Fetches the pictures the artist's card and the liked artists lack, a few at once, and lets go of those not shown.
    fn update_pictures(&mut self) {
        const SMALL: u32 = crate::net::ROW_COVER;
        let mut wanted: Vec<(String, u32)> = Vec::new();
        if self.rows_shown {
            if let Some(artist) = &self.artist {
                let tiles = artist.releases.iter().chain(&artist.similar);
                wanted.push((artist.photo.clone(), PHOTO));
                wanted.extend(tiles.map(|tile| (tile.picture.clone(), SMALL)));
            }
            wanted.extend(self.liked_artists.list().iter().map(|artist| (artist.picture.clone(), SMALL)));
            wanted.retain(|(url, _)| !url.is_empty());
        }
        let shown: HashSet<&(String, u32)> = wanted.iter().collect();
        let before = self.pictures.len();
        self.pictures.retain(|key, _| shown.contains(key));
        self.asked_pictures.retain(|key| shown.contains(key));
        if self.pictures.len() != before {
            self.emit(changed::PICTURES);
        }
        for key in wanted {
            if self.asked_pictures.contains(&key) {
                continue;
            }
            if self.demo {
                // The demo's one cover is every picture.
                if let Some((_, cover)) = &self.cover {
                    self.pictures.insert(key.clone(), Arc::clone(cover));
                    self.emit(changed::PICTURES);
                }
            } else if !self.coming_pictures.contains(&key) {
                // The rest are asked for as these come.
                if self.coming_pictures.len() >= PICTURES_AT_ONCE {
                    break;
                }
                self.io.fetch_picture(&key.0, key.1);
                self.coming_pictures.insert(key.clone());
            }
            self.asked_pictures.insert(key);
        }
    }

    /// A picture came, or couldn't be fetched. One that isn't shown any more is dropped.
    fn picture_fetched(&mut self, key: (String, u32), picture: Option<Arc<Cover>>) {
        self.coming_pictures.remove(&key);
        if let Some(picture) = picture
            && self.asked_pictures.contains(&key)
        {
            self.pictures.insert(key, picture);
            self.emit(changed::PICTURES);
        }
        self.update_pictures();
    }

    /// Endless radio of a mood or genre; by value, as a retry passes the one playing.
    pub fn start_genre(&mut self, genre: Genre) {
        if !playable(&genre) {
            return;
        }
        self.clear_results();
        self.keep_radio();
        self.reset();
        self.genre = genre;
        self.set_mode();
        self.emit(changed::GENRE);
        self.request_genre();
    }

    /// Asks for the genre's playlists, or for the songs of the one it is.
    fn request_genre(&mut self) {
        self.genre_playlists.clear();
        self.genre_seeds.clear();
        self.set_status(&arg(&self.tr("Loading %1…"), &[&self.genre.title]));
        let genre = &self.genre;
        if !genre.playlist.is_empty() {
            self.genre_playlists = vec![genre.playlist.clone()];
            self.fetch_genre_playlist();
            return;
        }
        let request = if genre.params.is_empty() {
            Request::new("search", json!({"query": genre.query, "params": FEATURED_PLAYLISTS}))
        } else {
            Request {
                endpoint: "browse",
                body: json!({"browseId": "FEmusic_moods_and_genres_category", "params": genre.params}),
                language: "en".into(),
                region: genre.region.clone(),
                mobile: false,
            }
        };
        let token = self.token();
        self.genre_request = Some((token, GenreStage::Page { community: false }));
        self.io.post(token, request);
    }

    fn genre_page_loaded(&mut self, community: bool, result: Result<Vec<u8>, String>) {
        match result {
            Ok(json) => {
                for id in simd::parse_genre_playlists(&json) {
                    if !self.genre_playlists.contains(&id) {
                        self.genre_playlists.push(id);
                    }
                }
            }
            Err(e) if self.genre_playlists.is_empty() => {
                let error = arg(&self.tr("Couldn't load %1: %2"), &[&self.genre.title, &e]);
                self.load_failed(&error, true);
                return;
            }
            Err(_) => {}
        }
        if !self.genre.query.is_empty() && !community && self.genre_playlists.len() < GENRE_PLAYLISTS {
            // A niche genre has few playlists of YouTube Music's own; its listeners' fill in.
            let token = self.token();
            self.genre_request = Some((token, GenreStage::Page { community: true }));
            let body = json!({"query": self.genre.query, "params": COMMUNITY_PLAYLISTS});
            self.io.post(token, Request::new("search", body));
            return;
        }
        // A genre's page lists its playlists in no particular order, a search by how well they match.
        if self.genre.query.is_empty() {
            self.rng.shuffle(&mut self.genre_playlists);
        }
        self.genre_playlists.truncate(GENRE_PLAYLISTS);
        self.fetch_genre_playlist();
    }

    fn fetch_genre_playlist(&mut self) {
        if self.genre_playlists.is_empty() {
            self.genre_seeds_loaded();
            return;
        }
        let id = self.genre_playlists.remove(0);
        let token = self.token();
        self.genre_request = Some((token, GenreStage::Playlist));
        self.io.post(token, Request::new("next", json!({"playlistId": id, "isAudioOnly": true})));
    }

    fn genre_playlist_loaded(&mut self, result: Result<Vec<u8>, String>) {
        match result {
            Ok(json) => self.genre_seeds.extend(simd::parse_radio(&json)),
            Err(e) if self.genre_playlists.is_empty() && self.genre_seeds.is_empty() => {
                let error = arg(&self.tr("Couldn't load %1: %2"), &[&self.genre.title, &e]);
                self.load_failed(&error, true);
                return;
            }
            Err(_) => {}
        }
        self.fetch_genre_playlist();
    }

    fn genre_seeds_loaded(&mut self) {
        let mut seeds = std::mem::take(&mut self.genre_seeds);
        for seed in &mut seeds {
            seed.from_playlist = true;
        }
        if self.genre.album {
            self.queue_album(&seeds);
        }
        // Curated playlists share their hits; each song leads the radio once.
        let mut keys = HashSet::new();
        seeds.retain(|track| keys.insert(song_key(track)));
        if seeds.is_empty() {
            let error = arg(&self.tr("%1 has no playable tracks."), &[&self.genre.title]);
            self.load_failed(&error, false);
            return;
        }
        self.seeds_loaded(seeds, "");
        if self.genre.album {
            // Its songs are queued already, so no seed's turn starts them.
            self.queue_changed();
        }
    }

    /// Queues an album's songs in its order, but for the disliked. An album resumed goes on with those that were left.
    fn queue_album(&mut self, songs: &[Track]) {
        for song in songs {
            self.radio.mark_seen(song);
        }
        let left: Vec<&Track> = if self.resuming { self.left_of_album(songs) } else { songs.iter().collect() };
        // By the id, as an album of remixes has one song many times over.
        let mut ids = HashSet::new();
        for song in left {
            if ids.insert(&song.id) && !self.radio.is_disliked(&song.id) {
                self.radio.push_back(song.clone());
            }
        }
    }

    /// The songs of the album resumed that were still to come at the last run, in Up next's order.
    fn left_of_album<'a>(&self, songs: &'a [Track]) -> Vec<&'a Track> {
        let settings = self.settings.lock();
        if settings.contains(ALBUM_LEFT) {
            let left = settings.strings(ALBUM_LEFT);
            return left.iter().filter_map(|id| songs.iter().find(|song| song.id == *id)).collect();
        }
        // An older Drift saved only the song playing: those after it, or none if it isn't the album's.
        let playing = songs.iter().position(|song| self.current.from_playlist && song.id == self.current.id);
        // One heard may be on the album again further on.
        let heard = &songs[..playing.map_or(songs.len(), |index| index + 1)];
        songs.iter().filter(|song| heard.iter().all(|other| other.id != song.id)).collect()
    }

    /// The ids of the album's songs in Up next, for the next launch. `None` if no album has loaded.
    fn album_left(&self) -> Option<Vec<&str>> {
        let queue = self.radio.queue().iter().filter(|track| track.from_playlist);
        (self.genre.album && self.radio.has_seeds()).then(|| queue.map(|track| track.id.as_str()).collect())
    }

    fn play_id(&mut self, id: &str) {
        self.play_song(Track { id: id.to_owned(), ..Track::default() });
    }

    fn resume(&mut self) {
        let (saved, from_playlist, position, saved_genre, chain, likes_radio) = {
            let s = self.settings.lock();
            (
                s.strings("last/track"),
                s.bool("last/fromPlaylist", false),
                s.int("last/position", 0),
                s.strings("last/genre"),
                s.bool("last/chain", true),
                s.bool("last/likes", false),
            )
        };
        if saved.len() != 3 || saved[0].is_empty() {
            return;
        }
        let track = Track {
            id: saved[0].clone(),
            title: saved[1].clone(),
            artist: saved[2].clone(),
            from_playlist,
            ..Track::default()
        };
        let part = |i: usize| saved_genre.get(i).cloned().unwrap_or_default();
        let genre = Genre {
            title: part(0),
            params: part(1),
            query: part(2),
            region: part(3),
            playlist: part(4),
            album: part(5) == ALBUM,
            ..Genre::default()
        };
        let has_genre = playable(&genre);
        let nothing_to_resume =
            if likes_radio { self.likes.tracks().is_empty() } else { !has_genre && self.playlist_url.is_empty() };
        if chain || nothing_to_resume {
            self.play_song(track);
        } else {
            // The track plays while the playlist or genre loads, whose songs then follow it.
            if likes_radio {
                self.lead_with_likes();
            } else if has_genre {
                self.start_genre(genre);
                self.resuming = true;
            } else {
                let url = self.playlist_url.clone();
                self.start(&url);
                self.resuming = true;
            }
            self.radio.mark_seen(&track);
            self.radio.push_back(track);
            self.play_next();
        }
        self.resume_at = position;
    }

    fn play_song(&mut self, song: Track) {
        // Picking a song by hand takes back its dislike, as undo does.
        if self.radio.undislike(&song.id) {
            self.save_dislikes();
        }
        self.clear_results();
        self.kept = None;
        self.reset();
        self.set_seeds(vec![song.clone()]);
        self.chain = true;
        self.set_mode();
        self.radio.set_chain_seed(song);
        self.waiting = true;
        self.refill();
    }

    /// The liked songs become the radio's, with nothing of it queued yet.
    fn lead_with_likes(&mut self) {
        self.clear_results();
        self.kept = None;
        self.reset();
        self.likes_radio = true;
        self.emit(changed::GENRE);
        let seeds = self.likes.tracks().iter().cloned().map(|track| Track { from_playlist: true, ..track }).collect();
        self.set_seeds(seeds);
    }

    fn play_likes(&mut self) {
        if self.likes.tracks().is_empty() {
            return;
        }
        self.lead_with_likes();
        self.waiting = true;
        self.refill();
    }

    fn play_liked(&mut self, id: &str) {
        if let Some(song) = self.likes.get(id).cloned() {
            self.play_song(song);
        }
    }

    fn toggle_like(&mut self) {
        let mut track = self.current.clone();
        // A track from a link or the last run came without its length; mpv knows it by now.
        if track.duration <= 0.0 {
            track.duration = self.duration as f64;
        }
        self.toggle_like_of(track);
    }

    /// Likes a track, playing or not, or takes its like back.
    fn toggle_like_of(&mut self, mut track: Track) {
        if track.id.is_empty() || track.id == FILE {
            return;
        }
        if self.likes.get(&track.id).is_some() {
            self.unlike(&track.id);
            return;
        }
        track.from_playlist = false;
        if self.radio.undislike(&track.id) {
            self.save_dislikes();
        }
        self.likes.add(track.clone());
        if self.likes_radio {
            // The last song unliked went on leading the radio alone; this one takes over, unless it is that song.
            let unliked = self.radio.seeds().iter().find(|seed| self.likes.get(&seed.id).is_none()).cloned();
            if self.radio.seeds().iter().all(|seed| seed.id != track.id) {
                self.radio.add_seed(Track { from_playlist: true, ..track });
            }
            if let Some(unliked) = unliked {
                self.radio.remove_seed(&unliked.id);
            }
        }
        self.likes_changed();
    }

    fn unlike(&mut self, id: &str) {
        if self.likes.remove(id) {
            if self.likes_radio {
                self.radio.remove_seed(id);
            }
            self.likes_changed();
        }
    }

    fn save_dislikes(&mut self) {
        let mut disliked: Vec<String> = self.radio.disliked().iter().cloned().collect();
        disliked.sort();
        self.settings.lock().set("disliked", disliked);
    }

    fn start(&mut self, input: &str) {
        let url = input.trim().to_owned();
        if url.is_empty() {
            return;
        }
        self.clear_results();
        self.keep_radio();
        self.reset();
        self.playlist_url = url;
        self.emit(changed::PLAYLIST_URL);
        self.set_status(&self.tr("Loading playlist…"));
        self.fetch_playlist();
    }

    /// Has yt-dlp list the playlist. While yt-dlp is being replaced it waits for [`Self::ytdlp_updated`].
    fn fetch_playlist(&mut self) {
        let token = self.token();
        self.fetch = Some(token);
        self.fetch_held = self.ytdlp_held();
        if !self.fetch_held {
            self.io.fetch_playlist(token, &self.playlist_url);
        }
    }

    fn playlist_loaded(&mut self, token: u64, outcome: Outcome) {
        if self.fetch != Some(token) {
            return;
        }
        self.fetch = None;
        let Outcome::Finished { success, stdout, stderr } = outcome else {
            let error = if cfg!(target_os = "macos") {
                self.tr("yt-dlp isn't installed. Install it with: brew install yt-dlp")
            } else {
                self.tr("yt-dlp isn't installed. Install it with: omarchy-pkg-add yt-dlp")
            };
            self.load_failed(&error, false);
            return;
        };
        if !success {
            crate::log::note("yt-dlp", &format!("playlist failed:\n{}", tools::last_lines(&stderr, 5)));
            if self.cookies_unreadable(&stderr) {
                // Load it again without the sign-in.
                self.fetch_playlist();
                return;
            }
        }
        let seeds = if success { simd::parse_entries(&stdout) } else { Vec::new() };
        if seeds.is_empty() {
            let error = if success {
                self.tr("That playlist has no playable tracks.")
            } else {
                arg(&self.tr("Couldn't load the playlist: %1"), &[&tools::last_line(&stderr)])
            };
            self.load_failed(&error, !success && tools::unreachable(&stderr));
            return;
        }
        // Only a playlist that loads is worth starting from at the next launch.
        self.settings.lock().set("playlistUrl", self.playlist_url.as_str());
        let status = self.i18n.trn("%n tracks in playlist", seeds.len() as i64);
        self.seeds_loaded(seeds, &status);
    }

    /// The playlist's or genre's songs have loaded, and lead the radio from now on.
    fn seeds_loaded(&mut self, seeds: Vec<Track>, status: &str) {
        self.load_done();
        self.set_status(status);
        self.set_seeds(seeds);
        if !std::mem::take(&mut self.resuming) {
            self.waiting = true;
        }
        self.refill();
    }

    fn reply(&mut self, token: u64, result: Result<Vec<u8>, String>) {
        if self.mix_request == Some(token) {
            self.mix_request = None;
            self.mix_loaded(result);
        } else if self.search_request == Some(token) {
            self.search_request = None;
            self.set_status("");
            match result {
                Err(e) => {
                    let error = arg(&self.tr("Couldn't search YouTube Music: %1"), &[&e]);
                    self.set_error(&error, false);
                    self.emit(changed::RESULTS);
                }
                Ok(json) => {
                    self.results = simd::parse_search(&json);
                    self.nothing_found();
                    self.emit(changed::RESULTS);
                    self.update_row_covers();
                }
            }
        } else if self.playlist_search_request == Some(token) {
            self.playlist_search_request = None;
            // The songs' search says what went wrong; the playlists are an extra.
            if let Ok(json) = result {
                self.playlists = simd::parse_playlists(&json);
            }
            self.nothing_found();
            // The window opens the first list to come, which is to be the songs'.
            if self.search_request.is_none() {
                self.emit(changed::RESULTS);
            }
        } else if self.artist_search_request == Some(token) {
            self.artist_search_request = None;
            // An extra too. The window opens the first list to come, which is to be the songs'.
            if let Ok(json) = result {
                self.artists = simd::parse_artists(&json);
            }
            self.nothing_found();
            if self.search_request.is_none() {
                self.emit(changed::RESULTS);
            }
        } else if let Some((pending, stage)) = self.artist_request
            && pending == token
        {
            self.artist_request = None;
            self.artist_answered(stage, result);
        } else if let Some((pending, stage)) = self.lyrics_request
            && pending == token
        {
            self.lyrics_request = None;
            self.lyrics_answered(stage, result);
        } else if self.genres_request == Some(token) {
            self.catalog_loaded(result);
        } else if let Some((pending, stage)) = self.genre_request
            && pending == token
        {
            self.genre_request = None;
            match stage {
                GenreStage::Page { community } => self.genre_page_loaded(community, result),
                GenreStage::Playlist => self.genre_playlist_loaded(result),
            }
        }
    }

    fn mix_loaded(&mut self, result: Result<Vec<u8>, String>) {
        let mix = match &result {
            Ok(json) => simd::parse_radio(json),
            Err(_) => Vec::new(),
        };
        if !mix.is_empty() {
            let seed = self.mix_seed.clone();
            // Looked at first: the track it may start asks for a mix of its own.
            let seed_queued = self.seed_queued;
            let update = self.add_radio(&seed, &mix);
            let new = update.added > 0 || seed_queued;
            // Nothing new, though what was heard may come again: asking on at once would never end.
            let ask_on = new || !self.exhausted;
            self.exhausted = !new && (self.exhausted || update.forgotten);
            if ask_on {
                if std::mem::take(&mut self.failures) >= MAX_FAILURES {
                    self.set_error("", false);
                }
                self.refill();
                return;
            }
            if !self.radio.queue().is_empty() {
                // The next track asks again.
                return;
            }
        }
        self.failures += 1;
        // Songs that were all heard or disliked are no error while one of them plays.
        if self.failures >= MAX_FAILURES && (mix.is_empty() || self.waiting) {
            let error = match &result {
                Err(e) => arg(&self.tr("Couldn't reach YouTube Music: %1"), &[e]),
                Ok(_) => self.tr("YouTube Music returned no tracks."),
            };
            self.set_error(&error, false);
        }
        // Offline, retrying at once fails at once; waiting rides out a Wi-Fi reconnect.
        self.io.refill_after(Duration::from_secs(5 * u64::from(self.failures.min(6))));
    }

    fn refill(&mut self) {
        if !self.radio.has_seeds() || self.mix_request.is_some() || self.radio.queue().len() >= LOW_WATER {
            return;
        }
        let seed = if self.chain {
            self.radio.chain_seed().clone()
        } else {
            match self.radio.next_seed() {
                Some(seed) => seed.clone(),
                None => return,
            }
        };
        self.fetch_mix(&seed);
        // A disliked playlist song still leads its mix, it just isn't played itself.
        self.seed_queued = self.radio.queue_seed(&seed);
        if self.seed_queued {
            self.queue_changed();
        }
    }

    fn queue_changed(&mut self) {
        self.emit(changed::UPCOMING);
        if self.waiting && !self.radio.queue().is_empty() {
            self.play_next();
        } else {
            self.resolve_next();
            self.prefetch_covers();
        }
    }

    fn fetch_cover(&mut self, id: &str) {
        if !id.is_empty() && !self.demo && !self.cover_requests.contains(id) {
            self.cover_requests.insert(id.to_owned());
            self.io.fetch_cover(id);
        }
    }

    /// The tracks whose covers are kept whole: the current one, and those a skip or P reaches next.
    fn whole_covers(&self) -> HashSet<String> {
        let next = self.radio.queue().iter().take(PREFETCH);
        let before = self.history.iter().rev().take(2);
        next.chain(before).chain([&self.current]).map(|t| t.id.clone()).collect()
    }

    /// Fetches the covers of the next tracks, and lets go of those no skip or P reaches now.
    fn prefetch_covers(&mut self) {
        let keep = self.whole_covers();
        self.covers.retain(|id, _| keep.contains(id));
        let next: Vec<String> = self.radio.queue().iter().take(PREFETCH).map(|t| t.id.clone()).collect();
        for id in next {
            if !self.covers.contains_key(&id) {
                self.fetch_cover(&id);
            }
        }
        self.update_row_covers();
    }

    /// A cover came, or couldn't be fetched.
    fn cover_fetched(&mut self, id: String, cover: Option<Arc<Cover>>) {
        self.cover_requests.remove(&id);
        if self.rows_shown && !self.row_covers.contains_key(&id) && self.row_songs().any(|track| track.id == id) {
            if let Some(cover) = &cover {
                self.add_row_cover(id.clone(), cover);
            } else {
                self.failed_covers.insert(id.clone());
            }
        }
        if let Some(cover) = &cover
            && self.whole_covers().contains(&id)
        {
            self.covers.insert(id.clone(), Arc::clone(cover));
        }
        if id == self.current.id {
            self.cover = cover.map(|c| (id, c));
            self.emit(changed::COVER);
        }
        // One less under way: the next that waits.
        self.update_row_covers();
    }

    fn open_liked(&mut self) {
        self.liked_shown = true;
        self.update_row_covers();
    }

    fn show_row_covers(&mut self, on: bool) {
        self.rows_shown = on;
        self.update_row_covers();
        self.update_pictures();
    }

    fn add_row_cover(&mut self, id: String, whole: &Cover) {
        self.row_covers.insert(id, Arc::new(crate::net::shrink(whole)));
        self.emit(changed::ROW_COVERS);
    }

    /// The songs the full window shows with a small cover: Up next's, Home's, the search's, those on an artist's card
    /// and, once they were opened, the liked ones.
    fn row_songs(&self) -> impl Iterator<Item = &Track> {
        let liked = self.likes.tracks().iter().take(if self.liked_shown { LIKED_COVERS } else { 0 });
        let card = self.artist.iter().flat_map(|artist| &artist.songs);
        self.radio.queue().iter().chain(self.most_played.iter()).chain(&self.results).chain(card).chain(liked)
    }

    /// Finds or fetches the small covers the full window lacks, and lets go of those it doesn't show now.
    fn update_row_covers(&mut self) {
        let shown = if self.rows_shown { usize::MAX } else { 0 };
        let rows: Vec<String> = self.row_songs().take(shown).map(|t| t.id.clone()).collect();
        let wanted: HashSet<&String> = rows.iter().collect();
        let before = self.row_covers.len();
        self.row_covers.retain(|id, _| wanted.contains(id));
        self.failed_covers.retain(|id| wanted.contains(id));
        if self.row_covers.len() != before {
            self.emit(changed::ROW_COVERS);
        }
        for id in rows {
            if self.row_covers.contains_key(&id) || self.failed_covers.contains(&id) {
                continue;
            }
            // The demo's one cover is every song's.
            let whole = if self.demo { self.cover.as_ref().map(|(_, cover)| cover) } else { self.covers.get(&id) };
            if let Some(whole) = whole.cloned() {
                self.add_row_cover(id, &whole);
            } else if self.cover_requests.len() < COVERS_AT_ONCE {
                self.fetch_cover(&id);
            }
        }
    }

    fn play_next(&mut self) {
        self.advance(false);
    }

    /// Goes on to the next track, to play or to wait `paused`.
    fn advance(&mut self, paused: bool) {
        let Some(next) = self.radio.pop_next() else {
            self.waiting = true;
            self.set_status(&self.tr("Finding the next track…"));
            self.refill();
            return;
        };
        self.waiting = false;
        self.set_loading(false);
        self.paused = paused;
        if !self.current.id.is_empty() && !self.radio.is_disliked(&self.current.id) {
            self.history.push(std::mem::take(&mut self.current));
            if self.history.len() > HISTORY {
                self.history.remove(0);
            }
        }
        self.current = next;
        self.play = Play::default();
        self.resume_at = 0;
        self.looked_at = None;
        self.lost = None;
        self.error_clears_on_play |= self.error_clears_on_next;
        {
            let c = &self.current;
            let mut set = vec![
                ("last/track", json!([c.id, c.title, c.artist])),
                ("last/fromPlaylist", json!(c.from_playlist)),
                ("last/chain", json!(self.chain)),
                ("last/likes", json!(self.likes_radio)),
                ("last/position", json!(0)),
            ];
            let mut remove = Vec::new();
            if self.genre.title.is_empty() {
                remove.push("last/genre");
            } else {
                let g = &self.genre;
                let mut genre = vec![&*g.title, &g.params, &g.query, &g.region, &g.playlist];
                genre.extend(g.album.then_some(ALBUM));
                set.push(("last/genre", json!(genre)));
            }
            if let Some(left) = self.album_left() {
                set.push((ALBUM_LEFT, json!(left)));
            } else if !(self.resuming && self.genre.album) {
                // An album being resumed has yet to load, and needs what the last run saved.
                remove.push(ALBUM_LEFT);
            }
            self.settings.lock().update(set, &remove);
        }
        self.load_current();
        self.position = 0;
        // The same song again keeps its lyrics.
        self.follow_lyrics(0.0);
        self.duration = self.current.duration as i64;
        self.set_status("");
        let id = self.current.id.clone();
        self.cover = self.covers.get(&id).map(|cover| (id.clone(), Arc::clone(cover)));
        if self.cover.is_none() {
            self.fetch_cover(&id);
        }
        self.emit(
            changed::CURRENT
                | changed::POSITION
                | changed::DURATION
                | changed::PLAYING
                | changed::UPCOMING
                | changed::COVER,
        );
        self.refill();
        self.resolve_next();
        self.prefetch_covers();
    }

    fn load_current(&mut self) {
        self.awaiting_stream = false;
        self.sought = None;
        let now = self.io.now();
        // The page is for mpv's own yt-dlp, which mustn't run while that one is replaced either.
        let page = self.ytdlp_stage != YtdlpStage::Installing;
        if let Some(stream) = self.streams.get(&self.current.id)
            && if stream.url.is_empty() { page } else { stream.expiry > now }
        {
            // A resolved stream starts at once; a track yt-dlp failed on gets mpv's own try at its page.
            self.loaded_stream = !stream.url.is_empty();
            let url = if self.loaded_stream { stream.url.clone() } else { tools::watch_url(&self.current.id) };
            let quality = stream.quality.clone();
            self.load(&url);
            self.set_quality(quality);
            return;
        }
        // mpv would run a yt-dlp of its own on the watch page; the track waits for ours instead.
        if self.streams.remove(&self.current.id).is_some_and(|stream| stream.url.is_empty()) {
            // YouTube refuses the player's links for it, which another try at once doesn't mend.
            self.missed_direct.insert(self.current.id.clone());
        } else if self.ytdlp_held() {
            self.missed_direct.remove(&self.current.id);
        }
        self.set_quality(String::new());
        self.awaiting_stream = true;
        self.set_loading(true);
        // It is looked for at once, though YouTube couldn't be reached a moment ago.
        self.look_again = None;
        self.loaded_stream = false;
        self.opening_page = false;
        self.ended = false;
        self.io.mpv_command(json!(["stop"]));
        self.io.mpv_command(json!(["set_property", "pause", self.paused]));
        // The track playing comes first: the resolve for a later one is ended, and this one's starts at once
        // rather than once that yt-dlp has gone, which on a quick run of skips held each up by seconds.
        // One about to find this track's link too goes on.
        if self.resolving.as_ref().is_some_and(|run| !run.worth_waiting(&self.current.id, now)) {
            self.end_run();
        }
    }

    /// Has mpv load the current track from `url`.
    fn load(&mut self, url: &str) {
        self.loads += 1;
        self.starting = true;
        self.opening_page = !self.loaded_stream || self.current.id == FILE;
        if !self.loaded_stream {
            // mpv's own yt-dlp looks for the link.
            self.set_loading(true);
        }
        self.sought = None;
        self.ended = false;
        self.io.mpv_load(self.loads, url, self.paused);
    }

    /// Kills the yt-dlp looking for links.
    fn end_run(&mut self) {
        self.resolving = None;
        self.io.kill_resolve();
    }

    /// The links run found one. It goes through its videos in order, so those before this one it
    /// found nothing for.
    fn link_found(&mut self, token: u64, link: Link) {
        let Link { id, format, mut url, refused } = link;
        let run = self.resolving.as_mut().filter(|run| run.token == token);
        let place = run.as_ref().and_then(|run| run.ids.iter().position(|i| *i == id));
        let pending = place.is_some();
        let mut passed = Vec::new();
        if let (Some(run), Some(place)) = (run, place) {
            passed = run.ids.drain(..=place).take(place).collect();
            if run.direct {
                // The videos it passed have no link of their own, but this one says direct works.
                self.missed_direct.extend(passed.iter().cloned());
                self.direct_misses = 0;
            } else {
                self.missed_links.extend(passed.iter().cloned());
                // A link from yt-dlp says it isn't out of date; one from the player says nothing of it.
                self.ytdlp_outdated = false;
            }
        }
        if self.awaiting_stream && passed.contains(&self.current.id) {
            // The run passed the track waiting by, so it needn't wait for the rest.
            self.end_run();
        }
        let mut quality = self.quality_text(&format);
        if refused {
            // A killed run's refused link is no use, and says nothing about the next one.
            if !pending {
                return;
            }
            if self.another_link(&id) {
                // The track waiting gets its other link at once, the rest once this run has ended.
                if self.awaiting_stream && id == self.current.id {
                    self.end_run();
                }
                self.resolve_next();
                return;
            }
            // Out of tries, mpv gets the page, where its own yt-dlp finds one more.
            url.clear();
            quality.clear();
        } else {
            self.refused_links.remove(&id);
        }
        self.stream_resolved(&id, url, quality);
    }

    /// The links run ended. What it found nothing for goes to [`Io::resolve`], one by one, which
    /// takes the slower way and judges what yt-dlp said of that one video.
    fn links_ended(&mut self, token: u64, outcome: &Outcome) {
        let Some(run) = self.resolving.take_if(|run| run.token == token) else { return };
        if let Outcome::Finished { stderr, .. } = outcome {
            // Why there is no link for one of the others is an answer of YouTube's, too.
            let text = String::from_utf8_lossy(stderr);
            for id in run.ids.iter().skip(1) {
                let its = format!("ERROR: [youtube] {id}: ");
                if text.lines().any(|line| line.starts_with(&its) && !tools::unreachable(line.as_bytes())) {
                    self.reached(id);
                }
            }
        }
        if let (Some(id), Outcome::Finished { stderr, .. }) = (run.ids.first(), outcome)
            && tools::unreachable(stderr)
            && self.unreachable(id)
        {
            // Every other link is looked for later, too.
        } else if !run.ids.is_empty() {
            let why = match outcome {
                Outcome::FailedToStart => "couldn't start it".to_owned(),
                Outcome::Finished { stderr, .. } => tools::site_error(stderr),
            };
            crate::log::note("yt-dlp", &format!("no quick link for {}: {why}", run.ids.join(", ")));
            self.missed_links.extend(run.ids);
        }
        self.resolve_next();
    }

    /// The direct links run ended. What it found nothing for goes yt-dlp's ways; why is in the log.
    fn direct_ended(&mut self, token: u64) {
        let Some(run) = self.resolving.take_if(|run| run.token == token) else { return };
        self.direct_missed(run.ids);
        self.resolve_next();
    }

    /// A direct run ended with nothing for these videos, its last. After [`DIRECT_MISSES`] in a row,
    /// across runs, with no link after them, it rests, and yt-dlp finds every link as it did before
    /// there were direct ones.
    fn direct_missed(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        // While yt-dlp is replaced, none says whether it was the network, and there is no one to rest for.
        if !self.ytdlp_held() {
            self.direct_misses += ids.len() as u32;
        }
        self.missed_direct.extend(ids);
        if self.direct_misses >= DIRECT_MISSES {
            self.direct_misses = 0;
            self.direct_rest = Some(self.io.now() + DIRECT_REST);
            let line = format!("no link for {DIRECT_MISSES} videos in a row, yt-dlp finds them all for an hour");
            crate::log::note("direct", &line);
        }
    }

    /// yt-dlp couldn't get through to YouTube for this video's link: no link is looked for in a while, and a
    /// track waiting for one keeps its place, as the next would fare no better. False if YouTube said
    /// something about another since the last such wait for this one, whose own trouble it is then.
    fn unreachable(&mut self, id: &str) -> bool {
        if self.other_since && self.lost.as_deref() == Some(id) {
            return false;
        }
        self.lost = Some(id.to_owned());
        self.other_since = false;
        // The player was out of reach as well, which is no reason to do without it.
        if self.missed_direct.contains(id) {
            self.direct_misses = 0;
            self.direct_rest = None;
        }
        self.missed_direct.clear();
        self.missed_links.clear();
        let wait = self.look_later();
        crate::log::note("yt-dlp", &format!("couldn't reach YouTube, looking for links again in {wait} s"));
        if self.awaiting_stream {
            self.set_error(&self.tr(UNREACHABLE), true);
            // Nothing loads until the next try, and the error says there will be one.
            self.set_loading(false);
            // That it got no further with the last link was the network's doing.
            self.looked_at = None;
        }
        true
    }

    /// Looks for links again only in this many seconds, more each time until YouTube is [`reached`].
    ///
    /// [`reached`]: Self::reached
    fn look_later(&mut self) -> u64 {
        self.unreached += 1;
        let wait = 5 * u64::from(self.unreached.min(6));
        let token = self.token();
        self.look_again = Some(token);
        self.io.look_again_after(token, Duration::from_secs(wait));
        wait
    }

    /// YouTube said something about this video, a link or why there is none, so it can be reached.
    fn reached(&mut self, id: &str) {
        self.unreached = 0;
        if self.lost.as_deref() == Some(id) {
            self.lost = None;
        } else {
            self.other_since = true;
        }
    }

    /// Links are asked of YouTube's player first; a rest that is over ends here.
    fn direct_on(&mut self, now: Instant) -> bool {
        if self.direct_rest.take_if(|until| now >= *until).is_some() {
            crate::log::note("direct", "trying direct links again");
        }
        self.direct && self.direct_rest.is_none()
    }

    fn resolve_finished(&mut self, token: u64, id: &str, outcome: Outcome, refused: bool) {
        // A run killed for a skip fails too; only the one still wanted is worth noting.
        let pending = self.resolving.take_if(|run| run.token == token).is_some();
        let retry = self.signed_out_retry.take_if(|(retry, ..)| *retry == token);
        let mut age_restricted = false;
        let (mut url, mut quality) = match outcome {
            Outcome::FailedToStart => {
                crate::log::note("yt-dlp", "couldn't start it");
                (String::new(), String::new())
            }
            Outcome::Finished { success, stdout, stderr } => {
                if !success && pending {
                    crate::log::note("yt-dlp", &format!("{id} failed:\n{}", tools::last_lines(&stderr, 5)));
                    if self.cookies_unreadable(&stderr) {
                        // Resolved again, without the sign-in.
                        self.resolve_next();
                        return;
                    }
                    let unreachable = tools::unreachable(&stderr);
                    if unreachable && self.unreachable(id) {
                        if retry.is_some() {
                            self.signed_out_retry_ended(id, false, true);
                        }
                        self.resolve_next();
                        return;
                    }
                    age_restricted = tools::age_restricted(&stderr);
                    // yt-dlp asks to be updated when it has no network, too.
                    let outdated = !unreachable && tools::ytdlp_outdated(&stderr);
                    if outdated && retry.is_none() && self.update_ytdlp(YTDLP_RECHECK, true) {
                        // The track waits for the new yt-dlp, which resolves it again. YouTube's player may
                        // have links for the next ones.
                        self.set_status(&self.tr("Updating yt-dlp…"));
                        self.resolve_next();
                        return;
                    }
                    if retry.is_none() && self.signed_in() {
                        self.retry_signed_out(id, tools::site_error(&stderr), outdated);
                        return;
                    }
                    if outdated {
                        self.show_ytdlp_outdated(&tools::site_error(&stderr));
                    } else if let Some((_, cause, true)) = &retry {
                        // Signed in it said so; without, the video's own trouble showed first.
                        self.show_ytdlp_outdated(cause);
                    }
                }
                // `-O "%(acodec)s %(abr)d" -O urls`: the format, then the link.
                let text = String::from_utf8_lossy(&stdout);
                let url = tools::stream_link(&stdout);
                let format = text.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with("http"));
                if success && !url.is_empty() {
                    (url, self.quality_text(format.unwrap_or_default()))
                } else {
                    (String::new(), String::new())
                }
            }
        };
        if pending && !url.is_empty() {
            self.ytdlp_outdated = false;
        }
        if retry.is_some() {
            self.signed_out_retry_ended(id, !url.is_empty(), pending);
        }
        if refused && !url.is_empty() {
            if pending && self.another_link(id) {
                self.resolve_next();
                return;
            }
            // Out of tries, mpv gets the page, where its own yt-dlp finds one more.
            url.clear();
            quality.clear();
        } else if !url.is_empty() {
            self.refused_links.remove(id);
        }
        if pending {
            if age_restricted {
                self.reached(id);
                self.drop_unplayable(id);
            } else {
                self.stream_resolved(id, url, quality);
            }
        } else if !url.is_empty() {
            // A run ended for a skip that found its link anyway: P or the queue may still want it.
            self.stream_resolved(id, url, quality);
        }
    }

    /// YouTube refuses the link found for `id`: true if yt-dlp should look for another.
    fn another_link(&mut self, id: &str) -> bool {
        let refused = self.refused_links.entry(id.to_owned()).or_default();
        *refused += 1;
        let again = *refused <= MORE_LINKS;
        let next = if again { "looking for another" } else { "leaving it to mpv" };
        crate::log::note("yt-dlp", &format!("{id}: YouTube refuses the link it found, {next}"));
        if !again {
            self.refused_links.remove(id);
        }
        again
    }

    /// A track that can't play at all leaves Up next before its turn, or is skipped if this is it.
    fn drop_unplayable(&mut self, id: &str) {
        if self.awaiting_stream && id == self.current.id {
            self.awaiting_stream = false;
            self.skip_failed();
            return;
        }
        if let Some(index) = self.radio.queue().iter().position(|t| t.id == id) {
            self.radio.take_at(index);
            crate::log::note("yt-dlp", &format!("{id} taken out of Up next"));
        }
        self.queue_changed();
        self.refill();
    }

    /// "Opus 256 kbps" from yt-dlp's "opus 256"; NA parts are left out.
    fn quality_text(&self, format: &str) -> String {
        let mut parts = format.split_whitespace();
        let codec = match parts.next().unwrap_or_default() {
            "opus" => "Opus",
            "mp3" => "MP3",
            "vorbis" => "Vorbis",
            "flac" => "FLAC",
            codec if codec.starts_with("mp4a") || codec == "aac" => "AAC",
            _ => "",
        };
        let rate = parts
            .next()
            .and_then(|abr| abr.parse::<u32>().ok())
            .filter(|kbps| *kbps > 0)
            .map(|kbps| arg(&self.tr("%1 kbps"), &[&kbps.to_string()]))
            .unwrap_or_default();
        [codec, rate.as_str()].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" ")
    }

    /// yt-dlp's runs go through a browser's sign-in.
    fn signed_in(&self) -> bool {
        !self.cookies.is_empty() && !self.cookies_broken
    }

    /// Resolves `id` again without the sign-in, after yt-dlp failed on it signed in: YouTube
    /// and yt-dlp break for signed-in accounts on their own at times ("The page needs to be
    /// reloaded", a client only they use), and a sign-in should never leave the radio silent.
    fn retry_signed_out(&mut self, id: &str, cause: String, outdated: bool) {
        crate::log::note("yt-dlp", &format!("{id}: trying again without the sign-in"));
        self.io.set_cookies("");
        let token = self.token();
        self.io.resolve(token, id);
        self.resolving = Some(Run { token, ids: vec![id.to_owned()], started: self.io.now(), direct: false });
        self.signed_out_retry = Some((token, cause, outdated));
    }

    /// The run [`retry_signed_out`](Self::retry_signed_out) started has ended. If it found the
    /// link the sign-in is what failed, and it is left off until the next launch, as cookies
    /// that can't be read are; if not, the track itself is the trouble, and the sign-in stays.
    /// A run ended for a skip (`pending` false) that found nothing says nothing either way.
    fn signed_out_retry_ended(&mut self, id: &str, found: bool, pending: bool) {
        if !found {
            if pending {
                crate::log::note("yt-dlp", &format!("{id} failed without the sign-in too"));
            }
            self.io.set_cookies(&self.cookies);
            return;
        }
        crate::log::note(
            "yt-dlp",
            &format!("{id} resolved without the sign-in, which stays off until the next launch"),
        );
        self.drop_sign_in();
    }

    /// yt-dlp failed in a way a newer one fixes: the window says how to update it (or, for Drift's
    /// own, that Drift couldn't), and keeps saying so while tracks fail, instead of naming each
    /// one skipped.
    fn show_ytdlp_outdated(&mut self, cause: &str) {
        self.ytdlp_outdated = true;
        let error = if self.ytdlp_latest {
            let text = self.tr("YouTube won't play with yt-dlp, though it is the latest one (%1). A fix usually comes within days, and Drift updates yt-dlp then.");
            arg(&text, &[cause])
        } else {
            let command = self.io.ytdlp_update();
            if command.is_empty() {
                // Drift's own, which it updates itself: N tries that again.
                let text = self.tr(
                    "yt-dlp seems out of date: YouTube won't play with it (%1). Drift couldn't update it; press N to try again.",
                );
                arg(&text, &[cause])
            } else {
                let text = self.tr(
                    "yt-dlp seems out of date: YouTube won't play with it (%1). Update it with “%2”, then press N.",
                );
                arg(&text, &[cause, &command])
            }
        };
        self.set_error(&error, true);
    }

    /// Starts the update of Drift's own yt-dlp (Windows'), unless one ran less than `every` ago;
    /// true while it runs. The old one goes on working until the new one is there, unless that is
    /// `awaited`: then yt-dlp's other runs wait for it from now on.
    fn update_ytdlp(&mut self, every: Duration, awaited: bool) -> bool {
        if self.ytdlp_stage == YtdlpStage::Idle {
            let now = self.io.now();
            if self.demo || self.ytdlp_checked.is_some_and(|at| now.duration_since(at) < every) {
                return false;
            }
            self.ytdlp_checked = Some(now);
            if !self.io.update_ytdlp() {
                return false;
            }
            crate::log::note("yt-dlp", "looking for a newer one");
            self.ytdlp_stage = YtdlpStage::Downloading;
        }
        self.ytdlp_awaited |= awaited;
        if awaited && self.fetch.is_some() && !self.fetch_held {
            // The playlist starts over with the new one, and what the killed run still answers is for
            // a token no one waits for.
            self.io.kill_fetch();
            self.fetch = Some(self.token());
            self.fetch_held = true;
        }
        true
    }

    /// No yt-dlp may start: the old one is about to be replaced, or fails anyway.
    fn ytdlp_held(&self) -> bool {
        self.ytdlp_awaited || matches!(self.ytdlp_stage, YtdlpStage::Downloaded(_) | YtdlpStage::Installing)
    }

    /// Puts a yt-dlp that was downloaded in the old one's place, once none runs: Windows moves no folder a
    /// program runs from.
    fn install_ytdlp(&mut self) {
        let YtdlpStage::Downloaded(version) = &self.ytdlp_stage else { return };
        let looking = self.resolving.as_ref().is_some_and(|run| !run.direct);
        let listing = self.fetch.is_some() && !self.fetch_held;
        if !(looking || listing || self.opening_page) {
            self.io.install_ytdlp(version);
            self.ytdlp_stage = YtdlpStage::Installing;
        }
    }

    /// The update ended: tracks the old yt-dlp failed on are tried again with the new one.
    fn ytdlp_updated(&mut self, result: tools::YtdlpUpdate) {
        self.ytdlp_stage = YtdlpStage::Idle;
        self.ytdlp_awaited = false;
        self.look_again = None;
        // What YouTube said before a download that took minutes tells nothing of the network now.
        self.lost = None;
        let updating = self.tr("Updating yt-dlp…");
        match result {
            tools::YtdlpUpdate::Updated(version) => {
                crate::log::note("yt-dlp", &format!("updated to {version}"));
                self.ytdlp_latest = true;
                self.streams.retain(|_, stream| !stream.url.is_empty());
                if std::mem::take(&mut self.ytdlp_outdated) {
                    self.set_error("", false);
                }
                self.set_status(&arg(&self.tr("yt-dlp updated to %1."), &[&version]));
            }
            tools::YtdlpUpdate::UpToDate => {
                crate::log::note("yt-dlp", "it is the latest one");
                self.ytdlp_latest = true;
            }
            tools::YtdlpUpdate::Failed(why) => crate::log::note("yt-dlp", &format!("couldn't update it: {why}")),
        }
        if self.status == updating {
            self.set_status("");
        }
        if std::mem::take(&mut self.fetch_held) && self.fetch.is_some() {
            self.set_status(&self.tr("Loading playlist…"));
            self.fetch_playlist();
        }
        self.resolve_next();
    }

    /// True if yt-dlp failed reading the browser's cookies, and the radio goes on without them.
    fn cookies_unreadable(&mut self, stderr: &[u8]) -> bool {
        if !self.signed_in() {
            return false;
        }
        let Some(cause) = tools::cookie_error(stderr) else { return false };
        // Chrome and the like on Windows keep theirs from every other app, so the next launch needn't try.
        if cause.contains("DPAPI") {
            self.settings.lock().remove("cookies");
        }
        self.drop_sign_in();
        true
    }

    /// Plays on without the sign-in, which is an extra and no error: only who has just
    /// turned it on is told, in passing. The log has why.
    fn drop_sign_in(&mut self) {
        self.cookies_broken = true;
        self.apply_cookies();
        if std::mem::take(&mut self.cookies_chosen) {
            let status = self.tr("The YouTube sign-in from %1 didn't work, playing without it.");
            self.set_status(&arg(&status, &[tools::browser_name(&self.cookies)]));
        }
        self.emit(changed::COOKIES);
    }

    /// Hands the browser to yt-dlp's runs and to mpv's, unless its cookies failed.
    fn apply_cookies(&mut self) {
        self.io.set_cookies(if self.cookies_broken { "" } else { &self.cookies });
        self.set_mpv_cookies();
    }

    /// Hands the browser to mpv's yt-dlp alone.
    fn set_mpv_cookies(&mut self) {
        let raw = if self.signed_in() { format!("cookies-from-browser={}", self.cookies) } else { String::new() };
        self.io.mpv_command(json!(["set_property", "ytdl-raw-options", raw]));
    }

    fn next_browser(&mut self) {
        let browsers = self.io.browsers();
        if browsers.is_empty() {
            self.set_status(&self.tr("No browser found to take the YouTube sign-in from."));
            return;
        }
        // Off, then each browser in turn, then off again.
        let next = match browsers.iter().position(|b| *b == self.cookies) {
            Some(i) => browsers.get(i + 1).cloned().unwrap_or_default(),
            None if self.cookies.is_empty() => browsers[0].clone(),
            None => String::new(),
        };
        self.cookies = next;
        self.cookies_broken = false;
        self.cookies_chosen = !self.cookies.is_empty();
        self.signed_out_retry = None;
        self.settings.lock().set("cookies", self.cookies.as_str());
        self.apply_cookies();
        self.set_error("", false);
        // Links resolved the other way are dropped, so the next tracks come signed in (or not).
        // A yt-dlp already running is for several of them, and starts again the new way.
        if self.resolving.is_some() {
            self.end_run();
        }
        let current = &self.current.id;
        self.streams.retain(|id, _| id == current);
        let status = if self.cookies.is_empty() {
            self.tr("Not signed in to YouTube: regular quality from the next track.")
        } else {
            arg(
                &self
                    .tr("Signed in to YouTube through %1: Premium quality from the next track, if the account has it."),
                &[tools::browser_name(&self.cookies)],
            )
        };
        self.set_status(&status);
        self.emit(changed::COOKIES);
        self.resolve_next();
    }

    fn set_quality(&mut self, quality: String) {
        if quality != self.quality {
            self.quality = quality;
            self.emit(changed::QUALITY);
        }
    }

    fn stream_resolved(&mut self, id: &str, url: String, quality: String) {
        self.reached(id);
        if self.awaiting_stream && id == self.current.id && self.error == self.tr(UNREACHABLE) {
            self.set_error("", false);
        }
        // A failed track is kept too, or resolve_next would start yt-dlp for it again at once.
        if !id.is_empty() {
            let expiry = self.io.now() + STREAM_LIFE;
            self.streams.insert(id.to_owned(), Stream { url, quality, expiry });
        }
        if self.awaiting_stream && id == self.current.id {
            self.load_current();
        }
        self.resolve_next();
    }

    fn resolve_next(&mut self) {
        if self.resolving.is_some() || self.demo || self.look_again.is_some() {
            return;
        }
        let now = self.io.now();
        // While yt-dlp is replaced, only YouTube's player is asked, resting or not.
        let held = self.ytdlp_held();
        if held && (self.signed_in() || !self.direct) {
            return;
        }
        // Until a watch URL plays, mpv's own yt-dlp is running; a second one doubles the peak memory.
        if !self.awaiting_stream && !self.current.id.is_empty() && !self.loaded_stream && self.position == 0 {
            return;
        }
        // Only links a skip, P or undo can still reach are worth keeping.
        let (current, queue, history) = (&self.current, self.radio.queue(), &self.history);
        let undone = self.undo.as_ref().map(|undo| &undo.track().id);
        let reachable = |id: &str| {
            id == current.id
                || undone.is_some_and(|undone| undone == id)
                || queue.iter().any(|t| t.id == id)
                || history.iter().any(|t| t.id == id)
        };
        self.streams.retain(|id, stream| stream.expiry > now && reachable(id));
        self.missed_links.retain(|id| reachable(id));
        self.missed_direct.retain(|id| reachable(id));
        self.refused_links.retain(|id, _| reachable(id));
        // The track waiting comes first.
        let mut wanted: Vec<String> = self.awaiting_stream.then(|| current.id.clone()).into_iter().collect();
        let ready = queue.iter().take_while(|t| self.streams.contains_key(&t.id)).count();
        if wanted.is_empty() && ready > LINKS_LEFT {
            return;
        }
        // With YouTube out of reach for the track waiting, the next ones are asked about, too, their links
        // had already or not: an answer about any says it isn't the network.
        let doubted = self.awaiting_stream && !self.other_since && self.lost.as_ref() == Some(&current.id);
        let next = queue.iter().take(LINKS_AHEAD).filter(|t| doubted || !self.streams.contains_key(&t.id));
        wanted.extend(next.map(|t| t.id.clone()));
        if held {
            wanted.retain(|id| !self.missed_direct.contains(id));
        }
        let Some(first) = wanted.first() else {
            if held && self.awaiting_stream {
                // An update may take minutes, and the player may only have been out of reach.
                self.look_later();
                self.looked_at = None;
            }
            return;
        };
        // Signed in, each goes the slower way, which finds every format a Premium account gets.
        // Signed out, YouTube's player is asked first, then yt-dlp the quick way, then the slower one.
        if self.signed_in() || (!held && self.missed_links.contains(first)) {
            if doubted && self.signed_in() && wanted.len() > 1 {
                // One at a time, the next one goes first. Signed out, the quick run asked about both.
                wanted.remove(0);
            }
            wanted.truncate(1);
        } else {
            let first_missed_direct = self.missed_direct.contains(first);
            let direct = self.direct_on(now) || held;
            if direct && !first_missed_direct {
                wanted.retain(|id| !self.missed_direct.contains(id));
                let token = self.token();
                self.io.direct_links(token, &wanted);
                self.resolving = Some(Run { token, ids: wanted, started: now, direct: true });
                return;
            }
            // While direct links are on, yt-dlp only looks for those they missed.
            wanted.retain(|id| !self.missed_links.contains(id) && (!direct || self.missed_direct.contains(id)));
            let token = self.token();
            self.io.find_links(token, &wanted);
            self.resolving = Some(Run { token, ids: wanted, started: now, direct: false });
            return;
        }
        if self.signed_out_retry.take().is_some() {
            // The run without the sign-in was ended for a skip; the next one signs in again.
            self.io.set_cookies(&self.cookies);
        }
        let token = self.token();
        self.io.resolve(token, &wanted[0]);
        self.resolving = Some(Run { token, ids: wanted, started: now, direct: false });
    }

    /// The second the current track is at, or is to go on from.
    fn at(&self) -> i64 {
        match self.sought {
            _ if self.resume_at > 0 => self.resume_at,
            Some((second, _)) => second,
            None => self.position,
        }
    }

    fn track_ended(&mut self, failed: bool) {
        let at = self.at();
        if !failed {
            // mpv calls a stream whose connection was lost ended, too.
            if at + CUT_SHORT < self.duration {
                crate::log::note("mpv", &format!("{} stopped at {at} of {} s", self.current.id, self.duration));
                if self.look_anew(at) {
                    return;
                }
            }
            self.ended = true;
            self.set_loading(false);
            self.play_next();
            return;
        }
        let how = if self.loaded_stream { "its stream" } else { "its page" };
        crate::log::note("mpv", &format!("{} failed to play from {how}", self.current.id));
        if self.loaded_stream && self.ytdlp_stage != YtdlpStage::Installing {
            // The link went bad after it was found (they expire after a few hours); try the page instead.
            self.loaded_stream = false;
            self.streams.remove(&self.current.id);
            let url = tools::watch_url(&self.current.id);
            // From where it stopped, or where it was to start.
            self.resume_at = at;
            self.load(&url);
            self.set_quality(String::new());
            return;
        }
        // yt-dlp has had its say on a track it found nothing for. Of another it is asked now: with no
        // network this one is no worse than the next.
        let judged = self.streams.get(&self.current.id).is_some_and(|stream| stream.url.is_empty());
        if judged || !self.look_anew(at) {
            self.skip_failed();
        }
    }

    /// Looks for another link for the current track, which goes on from `at` with it. False if it got no
    /// further with the last one looked for so, or is no video.
    fn look_anew(&mut self, at: i64) -> bool {
        if self.current.id == FILE || self.looked_at.is_some_and(|before| at <= before + CUT_SHORT) {
            return false;
        }
        self.looked_at = Some(at);
        self.streams.remove(&self.current.id);
        self.load_current();
        self.resume_at = at;
        self.resolve_next();
        true
    }

    /// The current track won't play: says so and goes on to the next, unless too many failed in a row.
    fn skip_failed(&mut self) {
        self.ended = true;
        self.set_loading(false);
        self.play_failures += 1;
        if self.play_failures >= MAX_FAILURES {
            // Every track failing means yt-dlp or YouTube is broken; skipping on would never end.
            // Said to be an old yt-dlp, the window keeps saying that, which ends "then press N".
            if !self.ytdlp_outdated {
                self.set_error(&self.tr("Couldn't play several tracks in a row. Press N to try again."), false);
            }
            self.current = Track::default();
            self.cover = None;
            self.emit(changed::CURRENT | changed::PLAYING | changed::COVER);
            return;
        }
        if !self.ytdlp_outdated {
            let error = arg(&self.tr("Couldn't play “%1”, skipped it."), &[&self.current.title]);
            self.set_error(&error, true);
        }
        // Paused while its link was looked for, the next one waits too.
        self.advance(self.paused);
    }

    fn mpv_event(&mut self, event: mpv::Event) {
        match event {
            mpv::Event::Started(number) => self.starting &= number != self.loads,
            // Sent before mpv got the last load, or the "stop" of a track whose link is looked for:
            // taken as this track's, it would use up `resume_at` while there is nothing to seek in.
            mpv::Event::Position(_) if self.starting || self.awaiting_stream => {}
            mpv::Event::Position(value) => {
                let position = value as i64;
                let now = self.io.now();
                self.opening_page = false;
                self.sought
                    .take_if(|(second, at)| position.abs_diff(*second) <= 1 || now.duration_since(*at) >= SEEK_SETTLES);
                if self.resume_at > 0 {
                    let at = std::mem::take(&mut self.resume_at);
                    self.seek_to(at);
                } else {
                    self.hear(value);
                    // Paused, it is ready to play.
                    if value > 0.0 || self.paused {
                        self.set_loading(false);
                    }
                }
                if position > 0 {
                    self.play_failures = 0;
                    // Between resolves and playlists: it asks the old one its version.
                    if self.resolving.is_none() && self.fetch.is_none() {
                        self.update_ytdlp(YTDLP_CHECK_EVERY, false);
                    }
                    if self.error_clears_on_play {
                        self.set_error("", false);
                    }
                }
                self.follow_lyrics(value);
                if position != self.position {
                    self.position = position;
                    self.emit(changed::POSITION);
                    if position > 0 {
                        self.resolve_next();
                    }
                }
            }
            mpv::Event::Duration(value) => {
                self.opening_page &= self.starting;
                if value as i64 != self.duration {
                    self.duration = value as i64;
                    self.emit(changed::DURATION);
                }
            }
            mpv::Event::Paused(paused) => {
                if paused != self.paused {
                    self.paused = paused;
                    self.emit(changed::PLAYING);
                    if paused && !self.awaiting_stream && !self.opening_page {
                        self.set_loading(false);
                    }
                }
            }
            mpv::Event::Volume(value) => {
                if value.round() as i64 != self.volume {
                    self.volume = value.round() as i64;
                    self.emit(changed::VOLUME);
                }
            }
            // The track before's, as this one has yet to be loaded.
            mpv::Event::Ended { .. } if self.awaiting_stream => {}
            mpv::Event::Ended { error } => {
                self.opening_page = false;
                self.track_ended(error);
            }
            mpv::Event::Failed(failure) => {
                self.opening_page = false;
                let message = match failure {
                    Failure::NotInstalled if cfg!(target_os = "macos") => {
                        self.tr("mpv isn't installed. Install it with: brew install mpv")
                    }
                    Failure::NotInstalled => self.tr("mpv isn't installed. Install it with: omarchy-pkg-add mpv"),
                    Failure::NoConnection => self.tr("Couldn't connect to mpv."),
                    Failure::Stopped => self.tr("mpv stopped unexpectedly. Press N to try the next track."),
                };
                self.set_error(&message, false);
                // A track whose link is looked for has yet to be loaded.
                self.ended = !self.awaiting_stream;
                if self.ended {
                    self.set_loading(false);
                }
                // The next track starts another mpv; with none installed there is nothing to set up.
                if !matches!(failure, Failure::NotInstalled) {
                    self.set_up_mpv();
                }
            }
        }
    }

    /// The current track has got to this second: what it played since the last one is heard, and once
    /// that makes a play of a liked song, it is counted.
    fn hear(&mut self, at: f64) {
        if let Some(before) = self.play.at.replace(at) {
            let step = at - before;
            if step > 0.0 && step <= HEARD_STEP {
                self.play.heard += step;
            }
        }
        // The length is the track's own until mpv gives one, and 0 if neither is known.
        let enough = if self.duration > 0 { PLAY_HEARD.min(self.duration as f64 / 2.0) } else { PLAY_HEARD };
        // Looked at to the end, as a song liked late counts for the play it was liked in.
        if !self.play.counted && self.play.heard >= enough && self.likes.played(&self.current.id) {
            self.play.counted = true;
            // Not LIKES: that would draw the Liked list anew under the mouse.
            self.rank_likes();
        }
    }

    fn toggle_pause(&mut self) {
        if self.demo {
            self.paused = !self.paused;
            self.emit(changed::PLAYING);
        } else if !self.current.id.is_empty() {
            let paused = !self.paused;
            self.io.mpv_command(json!(["set_property", "pause", paused]));
            if self.awaiting_stream {
                // mpv may not be running yet, and the load to come has to know.
                self.paused = paused;
                self.emit(changed::PLAYING);
            }
            if self.waiting && self.load_failures > 0 {
                // The track may have ended, with nothing loaded to follow it.
                self.reload();
            }
        } else if self.radio.has_seeds() {
            self.play_next();
        } else if !self.genre.title.is_empty() {
            // The genre's songs failed to load; Play tries again.
            if self.genre_request.is_none() {
                let genre = self.genre.clone();
                self.start_genre(genre);
            }
        } else if !self.playlist_url.is_empty() && self.fetch.is_none() {
            let url = self.playlist_url.clone();
            self.start(&url);
        }
    }

    fn next(&mut self) {
        if self.ytdlp_outdated && !self.ytdlp_latest {
            // The window asked for N to try the update again: at once, not after the hour. Only
            // here, by hand, as a failed update that set off another by itself would never end.
            self.ytdlp_checked = None;
        }
        self.failures = 0;
        self.exhausted = false;
        self.play_failures = 0;
        self.unreached = 0;
        self.set_error("", false);
        let failed = self.load_failures > 0 && !self.radio.has_seeds();
        if failed {
            self.reload();
        }
        if self.radio.has_seeds() || !self.radio.queue().is_empty() {
            self.play_next();
        } else if failed || self.fetch.is_some() || self.genre_request.is_some() {
            // The first song of the playlist or genre plays as soon as it has loaded.
            self.waiting = true;
            if self.status.is_empty() {
                self.set_status(&self.tr("Finding the next track…"));
            }
        }
    }

    fn previous(&mut self) {
        let Some(previous) = self.history.pop() else { return };
        // The track being left comes back right after the one before it, unless it was disliked.
        if !self.current.id.is_empty() && !self.radio.is_disliked(&self.current.id) {
            let current = std::mem::take(&mut self.current);
            self.radio.push_front(current);
        }
        self.radio.push_front(previous);
        self.play_next();
    }

    fn dislike(&mut self) {
        if self.current.id.is_empty() {
            return;
        }
        let id = self.current.id.clone();
        // With nothing to go on to it is still the current one, and a second X has nothing to add.
        let again = self.radio.is_disliked(&id)
            && matches!(&self.undo, Some(Undoable::Disliked { track, .. }) if track.id == id);
        if id != FILE && !again {
            let like = self.likes.position(&id).zip(self.likes.get(&id).cloned());
            let position = self.at();
            let (track, play) = (self.current.clone(), self.play);
            self.set_undo(Some(Undoable::Disliked { track, position, play, like }));
        }
        self.unlike(&id);
        self.radio.dislike(id);
        self.save_dislikes();
        // Up next may be empty now, with no next track to announce that.
        self.emit(changed::UPCOMING);
        self.next();
    }

    fn set_undo(&mut self, undo: Option<Undoable>) {
        if self.undo.is_some() || undo.is_some() {
            self.undo = undo;
            self.emit(changed::UNDO);
        }
    }

    /// Takes back the last removal from Up next or the last dislike.
    fn undo(&mut self) {
        let Some(undo) = self.undo.take() else { return };
        self.emit(changed::UNDO);
        match undo {
            Undoable::Removed { track, row, after, lead } => self.put_back(track, row, &after, lead),
            Undoable::Disliked { track, position, play, like } => self.forgive(track, position, play, like),
        }
    }

    /// Puts a removed song back before those that followed it, or at the end if they have all gone.
    fn put_back(&mut self, track: Track, row: usize, after: &[String], lead: Option<String>) {
        // It leads a song's radio again, unless a mix that came since has moved that on.
        if lead.is_some_and(|lead| self.chain && self.radio.chain_seed().id == lead) {
            self.radio.set_chain_seed(track.clone());
        }
        let index = after.iter().find_map(|id| self.queued_at(id, row)).unwrap_or(usize::MAX);
        self.radio.insert_at(index, track);
        self.queue_changed();
    }

    /// Takes back a dislike, and the song plays on from where it was. The one playing comes after it,
    /// unless it was disliked too.
    /// With nothing to go on to the song may never have stopped, and is left alone.
    fn forgive(&mut self, track: Track, position: i64, mut play: Play, like: Option<(usize, Track)>) {
        if self.radio.undislike(&track.id) {
            self.save_dislikes();
        }
        if let Some((index, liked)) = like {
            self.likes.restore(index, liked);
            // Liked by its id alone, it may have got its name since.
            self.likes.name(&track);
            if self.likes_radio {
                self.follow_likes();
            }
            self.likes_changed();
        }
        if self.current.id == track.id && !self.ended {
            self.waiting = false;
            // A playlist still loading goes on saying so.
            if self.status == self.tr("Finding the next track…") {
                self.set_status("");
            }
            return;
        }
        let current = std::mem::take(&mut self.current);
        if current.id == track.id {
            // It played on to its end after the dislike, and may have been counted there.
            play = self.play;
        } else if !current.id.is_empty() && !self.radio.is_disliked(&current.id) {
            self.radio.push_front(current);
        }
        self.radio.push_front(track);
        self.play_next();
        self.play = play;
        self.resume_at = position;
    }

    fn fetch_mix(&mut self, seed: &Track) {
        self.mix_seed = seed.clone();
        self.seed_queued = false;
        let token = self.token();
        self.mix_request = Some(token);
        let body = json!({"videoId": seed.id, "playlistId": format!("RDAMVM{}", seed.id), "isAudioOnly": true});
        self.io.post(token, Request::new("next", body));
    }

    fn play_queued(&mut self, index: usize) {
        let Some(track) = self.radio.take_at(index) else { return };
        self.set_undo(None);
        if self.genre.album && track.from_playlist {
            // The album goes on from the song picked.
            for _ in 0..index {
                self.radio.take_at(0);
            }
            self.radio.push_front(track);
            self.next();
            return;
        }
        // The tracks it replaces were never heard, so other mixes may bring them back.
        self.radio.drop_unheard();
        self.radio.push_back(track.clone());
        // Its own mix comes next; a playlist's seeds take over after it, a song's radio goes on from it.
        self.fetch_mix(&track);
        if self.chain {
            self.radio.set_chain_seed(track);
        }
        self.next();
    }

    /// Where the song with this id is in Up next. The queue may have moved since the window drew it,
    /// and may hold a song twice: the one nearest to the row `near` is meant.
    fn queued_at(&self, id: &str, near: usize) -> Option<usize> {
        let queue = self.radio.queue().iter().enumerate();
        queue.filter(|(_, track)| track.id == id).map(|(index, _)| index).min_by_key(|index| index.abs_diff(near))
    }

    /// Puts a song in Up next at its top. A song's radio goes on from where it would have.
    fn move_to_top(&mut self, id: &str, row: usize) {
        let Some(track) = self.queued_at(id, row).and_then(|index| self.radio.take_at(index)) else { return };
        self.radio.push_front(track);
        self.queue_changed();
    }

    fn like_queued(&mut self, id: &str) {
        let track = self.queued_at(id, 0).and_then(|index| self.radio.queue().get(index)).cloned();
        if let Some(track) = track {
            self.toggle_like_of(track);
        }
    }

    /// Takes a song out of Up next, and keeps mixes from bringing it straight back.
    fn remove_queued(&mut self, id: &str, row: usize) {
        let Some(row) = self.queued_at(id, row) else { return };
        let Some(track) = self.radio.take_at(row) else { return };
        let after = self.radio.queue().iter().skip(row).map(|track| track.id.clone()).collect();
        let mut lead = None;
        // Previous may have queued it from the radio before, which this one hasn't seen.
        self.radio.mark_seen(&track);
        // A song's radio goes on from one still wanted, not from this one's mix, unless there is no other.
        let last = self.radio.queue().back().unwrap_or(&self.current);
        if self.chain && self.radio.chain_seed().id == track.id && !last.id.is_empty() {
            let seed = last.clone();
            lead = Some(seed.id.clone());
            self.radio.set_chain_seed(seed);
            if self.mix_seed.id == track.id {
                self.mix_request = None;
            }
        }
        self.set_undo(Some(Undoable::Removed { track, row, after, lead }));
        self.queue_changed();
        self.refill();
    }

    fn seek(&mut self, seconds: i64) {
        if !self.current.id.is_empty() {
            self.play.at = None;
            if !self.awaiting_stream {
                self.sought = Some(((self.at() + seconds).max(0), self.io.now()));
            }
            self.io.mpv_command(json!(["seek", seconds, "relative"]));
        }
    }

    fn seek_to(&mut self, seconds: i64) {
        self.seek_exactly(seconds, json!(seconds));
    }

    /// Seeks to this second, or for mpv to this place in it.
    fn seek_exactly(&mut self, seconds: i64, place: Value) {
        // A track still waiting for its stream has nothing to seek in yet; it starts there instead.
        if self.awaiting_stream {
            self.resume_at = seconds;
        } else if !self.current.id.is_empty() {
            self.play.at = None;
            self.sought = Some((seconds, self.io.now()));
            self.io.mpv_command(json!(["seek", place, "absolute"]));
        }
    }

    /// Seeks to the very start of the line: a whole second before it would play the end of the line before.
    fn play_line(&mut self, id: &str, line: usize) {
        let LyricsState::Found(lyrics) = &self.lyrics else { return };
        let Some(start) = lyrics.starts.get(line).copied().filter(|_| id == self.lyrics_of) else { return };
        self.looked_at = None;
        self.seek_exactly(start as i64, json!(start));
    }

    fn set_volume(&mut self, target: i64) {
        let volume = target.clamp(0, 100);
        if volume == self.volume {
            return;
        }
        self.volume = volume;
        self.io.mpv_command(json!(["set_property", "volume", volume]));
        self.settings.lock().set("volume", volume);
        self.emit(changed::VOLUME);
    }

    fn set_normalize(&mut self, normalize: bool) {
        if normalize == self.normalize {
            return;
        }
        self.normalize = normalize;
        self.io.mpv_command(json!(["set_property", "af", if normalize { NORMALIZE } else { "" }]));
        self.settings.lock().set("normalize", normalize);
        self.emit(changed::NORMALIZE);
    }

    fn set_repeat(&mut self, repeat: bool) {
        if repeat == self.repeat {
            return;
        }
        self.repeat = repeat;
        // mpv starts the file over itself, from the stream it has, with no end in between.
        self.io.mpv_command(json!(["set_property", "loop-file", loop_file(repeat)]));
        self.settings.lock().set("repeat", repeat);
        self.emit(changed::REPEAT);
    }

    fn set_status(&mut self, status: &str) {
        if status != self.status {
            status.clone_into(&mut self.status);
            self.emit(changed::STATUS);
        }
    }

    fn set_loading(&mut self, on: bool) {
        let loading = if on { self.tr("Loading…") } else { String::new() };
        if loading != self.loading {
            self.loading = loading;
            if self.status.is_empty() {
                self.emit(changed::STATUS);
            }
        }
    }

    fn set_error(&mut self, error: &str, clears_on_play: bool) {
        self.error_clears_on_play = clears_on_play;
        self.error_clears_on_next = false;
        if error != self.error {
            if !error.is_empty() {
                crate::log::note("error", error);
            }
            error.clone_into(&mut self.error);
            self.emit(changed::ERROR);
        }
        // The error may have said it instead: that YouTube can't be reached.
        if error.is_empty() && self.awaiting_stream {
            self.set_loading(true);
        }
    }

    /// A made-up card.
    fn demo_artist(&mut self, name: &str) {
        let releases = [
            ("First light", "2024"),
            ("A rather long name for an album (Expanded Edition)", "2021"),
            ("Ночь", "2019"),
            ("Demo tapes", "2016"),
            ("Tomorrow", "Single • 2026"),
        ];
        let songs = ["Waka Waka", "Группа крови", "夜に駆ける", "Dynamite", "Plastic Love"];
        self.artist_id = demo_tile("artist", name, "").id;
        self.artist = Some(Arc::new(Artist {
            name: name.to_owned(),
            details: "20.1M monthly audience".into(),
            photo: self.artist_id.clone(),
            playlist: "demo".into(),
            songs: songs.iter().map(|title| Track::new(format!("demo {title}"), *title, name)).collect(),
            releases: releases.iter().map(|(title, details)| demo_tile("release", title, details)).collect(),
            similar: self.artists.iter().filter(|artist| artist.title != name).take(6).cloned().collect(),
        }));
        self.artist_changed();
    }

    /// Made-up tracks in several scripts and a clock, with no mpv and no network, for measuring the window.
    pub fn demo(&mut self, cover: Option<Arc<Cover>>) {
        self.demo = true;
        let titles = [
            ("Waka Waka (This Time for Africa)", "Shakira"),
            ("Группа крови", "Кино"),
            ("夜に駆ける", "YOASOBI"),
            ("Dynamite", "BTS"),
            ("밤편지", "아이유"),
            ("月亮代表我的心", "邓丽君"),
            ("Plastic Love", "竹内まりや"),
            ("Ojitos Lindos", "Bad Bunny"),
            ("Kun Faya Kun", "A.R. Rahman"),
            ("Ya Lili", "Balti"),
        ];
        let track = |i: usize| {
            let (title, artist) = titles[i % titles.len()];
            let title = if i < titles.len() { title.to_owned() } else { format!("{title} {}", i / titles.len() + 1) };
            let mut t = Track::new(format!("demo{i:07}"), title, artist);
            t.duration = 180.0 + (i * 17 % 120) as f64;
            t.from_playlist = i.is_multiple_of(4);
            t
        };
        for i in 1..=30 {
            self.radio.push_back(track(i));
        }
        self.current = track(0);
        self.duration = self.current.duration as i64;
        self.quality = self.quality_text("opus 256");
        self.results = (0..20).map(|i| track(i + 3)).collect();
        self.playlists = (0..6)
            .map(|i| Playlist {
                id: format!("PLdemo{i}"),
                title: format!("{} mix", titles[i].1),
                details: format!("Drift • {}K views", 10 + i * 7),
            })
            .collect();
        self.artists = titles.iter().map(|(_, artist)| demo_tile("artist", artist, "1.2M monthly audience")).collect();
        for i in [6, 2, 1, 7, 0] {
            self.liked_artists.toggle(demo_tile("artist", titles[i].1, ""));
        }
        self.query = "demo".into();
        // The newest like last, each with its plays, so that Home's order isn't the Liked tab's.
        for (i, plays) in [(12, 4), (9, 0), (7, 11), (6, 0), (4, 2), (3, 7), (8, 0), (5, 9), (2, 1), (0, 3)] {
            let song = Track { from_playlist: false, ..track(i) };
            self.likes.add(song.clone());
            for _ in 0..plays {
                self.likes.played(&song.id);
            }
        }
        self.rank_likes();
        let genre = |section: &str, title: &str| Genre {
            title: title.into(),
            section: section.into(),
            params: "demo".into(),
            ..Genre::default()
        };
        self.genres =
            ["Chill", "Commute", "Energy boosters", "Feel good", "Focus", "Party", "Romance", "Sleep", "Workout"]
                .iter()
                .map(|t| genre("Moods & moments", t))
                .chain(
                    [
                        "Blues",
                        "Classical",
                        "Country",
                        "Dance & electronic",
                        "Folk & acoustic",
                        "Hip-hop",
                        "Jazz",
                        "K-pop",
                        "Latin",
                        "Metal",
                        "Pop",
                        "R&B & soul",
                        "Reggae",
                        "Rock",
                    ]
                    .iter()
                    .map(|t| genre("Genres", t)),
                )
                .collect();
        self.cover = cover.map(|c| (self.current.id.clone(), c));
        self.status = "Demo: no network, no mpv".into();
        self.history.push(track(40));
        self.emit(u32::MAX);
    }
}

/// Made-up lyrics for a track of this many seconds: a short, a long and a blank line in turn, with times.
fn demo_lyrics(duration: i64) -> Lyrics {
    let words = [
        "♪",
        "A line of the demo",
        "Another line, which goes on for a good while, so that in a narrow window it takes more than one row",
        "Строка на русском",
        "",
        "夜の歌",
    ];
    let starts: Vec<f64> = (0..duration / 4).map(|i| i as f64 * 4.0).collect();
    let lines = words.iter().cycle().take(starts.len()).map(|line| (*line).to_owned()).collect();
    Lyrics { lines, starts, source: "Demo".into() }
}

/// A made-up release or artist.
fn demo_tile(kind: &str, title: &str, details: &str) -> Tile {
    let id = format!("{kind} {title}");
    Tile { picture: id.clone(), id, title: title.into(), details: details.into() }
}

/// Observers of every new snapshot, called on the engine's thread.
pub type Observer = Arc<dyn Fn(&Arc<Snapshot>) + Send + Sync>;

/// The real effects: threads for the network and yt-dlp, mpv, timers.
struct RealIo {
    send: Sender<Message>,
    mpv: Option<mpv::Mpv>,
    /// Commands for an mpv that isn't running yet.
    pending: Vec<Value>,
    fetch: tools::Job,
    resolve: tools::Job,
    /// Set to stop the direct links run after the video it is on; each run has its own.
    direct_stop: Arc<AtomicBool>,
    /// `--cookies-from-browser` and the browser, or nothing.
    cookies: Vec<String>,
}

impl RealIo {
    fn post_back(&self, work: impl FnOnce() -> Message + Send + 'static) {
        let send = self.send.clone();
        thread::spawn(move || {
            let _ = send.send(work());
        });
    }
}

impl Io for RealIo {
    fn post(&mut self, token: u64, request: Request) {
        self.post_back(move || Message::Reply(token, crate::net::post(&request)));
    }

    fn fetch_playlist(&mut self, token: u64, url: &str) {
        let send = self.send.clone();
        // "--" keeps a pasted link from ever being read as a yt-dlp option.
        // Signed in, a private playlist or Liked music loads too.
        let mut args = ["--flat-playlist", "-J", "--no-warnings"].map(str::to_owned).to_vec();
        args.extend(self.cookies.iter().cloned());
        args.extend(["--".to_owned(), url.to_owned()]);
        self.fetch = tools::Job::ytdlp(args, move |outcome| {
            let _ = send.send(Message::Fetched(token, outcome));
        });
    }

    fn kill_fetch(&mut self) {
        self.fetch.kill();
    }

    fn resolve(&mut self, token: u64, id: &str) {
        let send = self.send.clone();
        let url = tools::watch_url(id);
        // The format first, for the window to show, then the link. Signed in to a Premium
        // account, yt-dlp offers 256 kbps formats, which bestaudio picks.
        let mut args =
            ["-f", "bestaudio/best", "-O", "%(acodec)s %(abr)d", "-O", "urls", "--no-playlist", "--no-warnings"]
                .map(str::to_owned)
                .to_vec();
        args.extend(self.cookies.iter().cloned());
        args.extend(["--".to_owned(), url]);
        let id = id.to_owned();
        self.resolve = tools::Job::ytdlp(args, move |outcome| {
            // A link YouTube refuses is found out here, while the track before still plays.
            let refused = match &outcome {
                Outcome::Finished { success: true, stdout, .. } => {
                    let link = tools::stream_link(stdout);
                    !link.is_empty() && crate::net::refuses_stream(&link)
                }
                _ => false,
            };
            let _ = send.send(Message::Resolved(token, id, outcome, refused));
        });
    }

    fn find_links(&mut self, token: u64, ids: &[String]) {
        let (send, ended) = (self.send.clone(), self.send.clone());
        // Without the HLS and DASH lists, which name no better audio but take a third of the time.
        // A video that has nothing else fails here rather than play a lesser format.
        let mut args = [
            "-f",
            "bestaudio",
            "-O",
            "%(id)s %(acodec)s %(abr)d",
            "-O",
            "urls",
            "--no-playlist",
            "--no-warnings",
            "--extractor-args",
            "youtube:skip=hls,dash",
            "--",
        ]
        .map(str::to_owned)
        .to_vec();
        args.extend(ids.iter().map(|id| tools::watch_url(id)));
        let mut video = None;
        let line = move |line: &str| {
            if !line.starts_with("https://") {
                video = line.split_once(' ').map(|(id, format)| (id.to_owned(), format.to_owned()));
            } else if let Some((id, format)) = video.take() {
                let refused = crate::net::refuses_stream(line);
                let _ = send.send(Message::Link(token, Link { id, format, url: line.to_owned(), refused }));
            }
        };
        self.resolve = tools::Job::ytdlp_lines(args, line, move |outcome| {
            let _ = ended.send(Message::LinksEnded(token, outcome));
        });
    }

    fn direct_links(&mut self, token: u64, ids: &[String]) {
        let stop = Arc::new(AtomicBool::new(false));
        self.direct_stop = Arc::clone(&stop);
        let (ids, send) = (ids.to_vec(), self.send.clone());
        self.post_back(move || {
            // A request can't be taken back: a stopped run ends after the one it is on, whose link
            // still comes, for a token no one waits for.
            for id in ids.into_iter().take_while(|_| !stop.load(Ordering::Relaxed)) {
                match crate::direct::link(&id) {
                    Ok(found) => {
                        let link = Link { id, format: found.format, url: found.url, refused: found.refused };
                        if send.send(Message::Link(token, link)).is_err() {
                            break;
                        }
                    }
                    Err(why) => crate::log::note("direct", &format!("no link for {id}: {why}")),
                }
            }
            Message::DirectEnded(token)
        });
    }

    fn kill_resolve(&mut self) {
        self.resolve.kill();
        self.direct_stop.store(true, Ordering::Relaxed);
    }

    fn set_cookies(&mut self, browser: &str) {
        self.cookies = tools::cookie_args(browser);
    }

    fn browsers(&self) -> Vec<String> {
        tools::installed_browsers().into_iter().map(str::to_owned).collect()
    }

    fn ytdlp_update(&self) -> String {
        tools::ytdlp_update_command()
    }

    fn update_ytdlp(&mut self) -> bool {
        #[cfg(windows)]
        if tools::own_ytdlp().is_some() {
            self.post_back(|| match crate::ytdlp::download() {
                Ok(version) => Message::YtdlpDownloaded(version),
                Err(result) => Message::YtdlpUpdated(result),
            });
            return true;
        }
        false
    }

    fn install_ytdlp(&mut self, version: &str) {
        #[cfg(windows)]
        {
            let version = version.to_owned();
            self.post_back(move || Message::YtdlpUpdated(crate::ytdlp::install_downloaded(&version)));
        }
        #[cfg(not(windows))]
        let _ = version;
    }

    fn mpv_command(&mut self, args: Value) {
        match &self.mpv {
            Some(mpv) if mpv.alive() => mpv.command(args),
            _ => self.pending.push(args),
        }
    }

    fn mpv_load(&mut self, number: u64, url: &str, paused: bool) {
        if self.mpv.as_ref().is_none_or(|mpv| !mpv.alive()) {
            self.mpv = None;
            let send = self.send.clone();
            match mpv::Mpv::start(move |event| {
                let _ = send.send(Message::Mpv(event));
            }) {
                Ok(mpv) => {
                    for args in self.pending.drain(..) {
                        mpv.command(args);
                    }
                    self.mpv = Some(mpv);
                }
                Err(failure) => {
                    let _ = self.send.send(Message::Mpv(mpv::Event::Failed(failure)));
                    return;
                }
            }
        }
        if let Some(mpv) = &self.mpv {
            mpv.load(number, url, paused);
        }
    }

    fn refill_after(&mut self, delay: Duration) {
        self.post_back(move || {
            thread::sleep(delay);
            Message::Refill
        });
    }

    fn look_again_after(&mut self, token: u64, delay: Duration) {
        self.post_back(move || {
            thread::sleep(delay);
            Message::LookAgain(token)
        });
    }

    fn fetch_cover(&mut self, id: &str) {
        let id = id.to_owned();
        self.post_back(move || {
            let cover = crate::net::cover(&id);
            Message::Cover(id, cover)
        });
    }

    fn fetch_picture(&mut self, url: &str, side: u32) {
        let url = url.to_owned();
        self.post_back(move || {
            let picture = crate::net::picture(&url, side);
            Message::Picture((url, side), picture)
        });
    }
}

/// How to start the engine.
#[derive(Default)]
pub struct Options {
    /// Made-up tracks, no network, no mpv; the cover from this JPEG if given.
    pub demo: Option<Option<Arc<Cover>>>,
}

/// The engine's thread. Dropping the handle stops it and mpv.
pub struct Handle {
    sender: CommandSender,
    thread: Option<thread::JoinHandle<()>>,
}

impl Handle {
    /// Starts the engine, which calls `observer` after each change.
    pub fn start(i18n: I18n, settings: settings::Shared, observer: Observer, options: Options) -> Self {
        // Messages from the workers and commands from the window go through one queue.
        let (send, mailbox) = mpsc::channel::<Message>();
        let snapshot = Arc::new(Mutex::new(Arc::new(Snapshot::default())));
        let io = RealIo {
            send: send.clone(),
            mpv: None,
            pending: Vec::new(),
            fetch: tools::Job::default(),
            resolve: tools::Job::default(),
            direct_stop: Arc::default(),
            cookies: Vec::new(),
        };
        let mut backend = Backend::new(io, i18n, settings);
        let demo = options.demo.is_some();
        #[cfg(windows)]
        if !demo {
            crate::ytdlp::mend();
        }
        if let Some(cover) = options.demo {
            backend.demo(cover);
        } else {
            backend.set_likes(Likes::open());
            backend.set_liked_artists(LikedArtists::open());
        }
        let shared = Arc::clone(&snapshot);
        let thread = thread::Builder::new()
            .name("engine".into())
            .spawn(move || run(backend, &mailbox, &shared, &observer, demo))
            .expect("the engine thread starts");
        Self { sender: CommandSender { send, snapshot }, thread: Some(thread) }
    }

    /// Asks the engine for something.
    pub fn send(&self, command: Command) {
        self.sender.send(command);
    }

    /// A sender for other threads.
    pub fn sender(&self) -> CommandSender {
        self.sender.clone()
    }

    /// The latest state.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.sender.snapshot()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.sender.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Sends commands from any thread, and reads the latest state.
#[derive(Clone)]
pub struct CommandSender {
    send: Sender<Message>,
    snapshot: Arc<Mutex<Arc<Snapshot>>>,
}

impl CommandSender {
    /// Asks the engine for something.
    pub fn send(&self, command: Command) {
        let _ = self.send.send(Message::Command(command));
    }

    /// The latest state.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.snapshot.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Stops the engine and mpv, saving where the track is, and waits until they are.
    pub fn stop(&self) {
        let (done, wait) = mpsc::channel();
        if self.send.send(Message::Quit(done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(2));
        }
    }
}

fn run(
    mut backend: Backend<RealIo>,
    mailbox: &Receiver<Message>,
    shared: &Mutex<Arc<Snapshot>>,
    observer: &Observer,
    demo: bool,
) {
    let mut last = Arc::new(Snapshot::default());
    let mut publish = |backend: &mut Backend<RealIo>| {
        let changes = backend.take_changes();
        if changes == 0 {
            return;
        }
        last = Arc::new(backend.snapshot(&last, changes));
        *shared.lock().unwrap_or_else(PoisonError::into_inner) = Arc::clone(&last);
        observer(&last);
    };
    publish(&mut backend);
    loop {
        let message = if demo {
            match mailbox.recv_timeout(Duration::from_secs(1)) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => Message::Tick,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match mailbox.recv() {
                Ok(message) => message,
                Err(_) => return,
            }
        };
        // What came in meanwhile, a run of skips say, is handled before one snapshot of it all.
        let (mut next, mut handled) = (Some(message), 0);
        while let Some(message) = next {
            match message {
                Message::Quit(done) => {
                    backend.shutdown();
                    // Ends mpv.
                    drop(backend);
                    let _ = done.send(());
                    return;
                }
                message => backend.handle(message),
            }
            // A window that never empties still sees changes.
            handled += 1;
            next = if handled < 64 { mailbox.try_recv().ok() } else { None };
        }
        publish(&mut backend);
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
