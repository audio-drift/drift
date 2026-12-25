//! Drift's radio core, ported from `src/backend.cpp` to 100% safe Rust.
//!
//! Drift plays endless YouTube Music radio. This crate is the part of its
//! backend that does no I/O at all:
//!
//! - [`parse`]: the YouTube Music (`youtubei/v1/next`, `/search`, `/browse`)
//!   and yt-dlp (`--flat-playlist -J`) response parsers;
//! - [`text`]: song keys, `drift://` links, clock strings;
//! - [`genres`]: merging several regions' mood and genre catalogs;
//! - [`queue`]: the seed and queue state machine that keeps the radio
//!   close to the playlist's taste without repeating itself.
//!
//! Every function reproduces the Qt 6 behaviour of the C++ original,
//! including Qt's JSON quirks (sorted keys, BOM, 1024-level nesting) and
//! QString's case rules, as an A/B harness against the C++ checked across
//! seeded random inputs while it was ported. The one intended difference is
//! [`text::link_id`], which accepts only ASCII video ids.
//!
//! ```
//! let json = r#"{"contents": [{"playlistPanelVideoRenderer": {
//!     "videoId": "pRpeEdMmmQ0", "title": {"runs": [{"text": "Waka Waka"}]},
//!     "longBylineText": {"runs": [{"text": "Shakira • 4.8B views"}]},
//!     "lengthText": {"runs": [{"text": "3:31"}]}}}]}"#;
//! let tracks = drift_core::parse_radio(json.as_bytes());
//! assert_eq!(tracks[0].artist, "Shakira");
//! assert_eq!(tracks[0].duration, 211.0);
//! ```
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod document;
pub mod fold;
pub mod genres;
pub mod model;
pub mod node;
pub mod parse;
pub mod queue;
pub mod rng;
pub mod simd;
pub mod text;
pub mod walk;

pub use genres::merge_genres;
pub use model::{Artist, Genre, Lyrics, Playlist, Tile, Track};
pub use parse::{
    parse_artist, parse_artists, parse_entries, parse_genre_playlists, parse_genres, parse_lyrics, parse_lyrics_page,
    parse_playlists, parse_radio, parse_search, parse_track_artists,
};
pub use queue::{AddRadio, CHAIN_EMPTY_MIXES, Mode, RadioQueue};
pub use rng::{RandomSource, SplitMix64};
pub use text::{is_link, is_video_id, link_id, share_link, song_key, video_link_id};
