//! The C ABI that `src/rustcore.cpp` calls in place of the C++ parsers,
//! `songKey`, `isLink`, `linkId` and `mergeGenres` (`rust/drift_rust.pri`
//! links it into drift).
//!
//! Strings cross as UTF-8 pointer and length pairs ([`DriftStr`]), never
//! NUL-terminated. Results come back through a callback with a context
//! pointer, one call per item, their strings borrowed for that call only:
//! the C++ copies them into `QString`s, so no allocation ever crosses the
//! boundary and nothing has to be freed on the other side.
//!
//! The only `unsafe` here turns the caller's pointers into slices and calls
//! its callbacks; every rule they rely on is written on the function.
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

use std::borrow::Cow;
use std::ffi::c_void;

use drift_core::genres::{MergeSlot, merge_plan};
use drift_core::{Genre, Playlist, Track, simd};

/// UTF-8 text: `len` bytes at `ptr`. `ptr` may be null when `len` is 0.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DriftStr {
    /// The first byte.
    pub ptr: *const u8,
    /// The length in bytes.
    pub len: usize,
}

impl DriftStr {
    fn of(text: &str) -> Self {
        Self { ptr: text.as_ptr(), len: text.len() }
    }

    /// # Safety
    /// `ptr` must point to `len` readable bytes that outlive `'a`, or `len` must be 0.
    unsafe fn text<'a>(self) -> Cow<'a, str> {
        // SAFETY: as this function's contract.
        String::from_utf8_lossy(unsafe { slice(self.ptr, self.len) })
    }
}

/// A track, as `struct Track` in `backend.h`.
#[repr(C)]
#[derive(Debug)]
pub struct DriftTrack {
    /// The YouTube video id.
    pub id: DriftStr,
    /// The title.
    pub title: DriftStr,
    /// The artist or channel.
    pub artist: DriftStr,
    /// The length in seconds, 0 if unknown.
    pub duration: f64,
    /// True if it came from the playlist itself.
    pub from_playlist: bool,
}

/// A mood or genre as `parseGenres` finds it.
#[repr(C)]
#[derive(Debug)]
pub struct DriftGenre {
    /// Its name.
    pub title: DriftStr,
    /// The `browse` params that open its page.
    pub params: DriftStr,
    /// The section it is listed under.
    pub section: DriftStr,
}

/// A playlist as `parsePlaylists` finds it.
#[repr(C)]
#[derive(Debug)]
pub struct DriftPlaylist {
    /// Its id, without the `VL` prefix.
    pub id: DriftStr,
    /// Its title.
    pub title: DriftStr,
    /// "Phonk Wave • 1.2M views".
    pub details: DriftStr,
}

/// The two fields of a genre that `mergeGenres` reads.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DriftTitled {
    /// Compared case-insensitively.
    pub title: DriftStr,
    /// Compared exactly.
    pub section: DriftStr,
}

/// `yt-dlp --flat-playlist -J` output: `parseEntries`.
pub const DRIFT_ENTRIES: i32 = 0;
/// A `youtubei/v1/next` response: `parseRadio`.
pub const DRIFT_RADIO: i32 = 1;
/// A `youtubei/v1/search` response: `parseSearch`.
pub const DRIFT_SEARCH: i32 = 2;

/// Receives one track.
pub type DriftTrackFn = Option<unsafe extern "C" fn(ctx: *mut c_void, track: *const DriftTrack)>;
/// Receives one genre.
pub type DriftGenreFn = Option<unsafe extern "C" fn(ctx: *mut c_void, genre: *const DriftGenre)>;
/// Receives one playlist.
pub type DriftPlaylistFn = Option<unsafe extern "C" fn(ctx: *mut c_void, playlist: *const DriftPlaylist)>;
/// Receives one string.
pub type DriftStrFn = Option<unsafe extern "C" fn(ctx: *mut c_void, text: DriftStr)>;
/// Receives one slot of a merged catalog: an index into the added list if
/// `added`, else into the catalog.
pub type DriftSlotFn = Option<unsafe extern "C" fn(ctx: *mut c_void, added: bool, index: usize)>;

/// # Safety
/// `ptr` must point to `len` readable, initialised `T`s that outlive `'a`, or `len` must be 0.
unsafe fn slice<'a, T>(ptr: *const T, len: usize) -> &'a [T] {
    if len == 0 || ptr.is_null() {
        return &[];
    }
    // SAFETY: non-null, and the caller vouches for `len` items that live long enough.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// # Safety
/// As [`drift_merge_genres`]'s `catalog`.
unsafe fn titled<'a>(ptr: *const DriftTitled, len: usize) -> Vec<(Cow<'a, str>, Cow<'a, str>)> {
    // SAFETY: as this function's contract, for the list and for each string in it.
    unsafe { slice(ptr, len) }.iter().map(|g| unsafe { (g.title.text(), g.section.text()) }).collect()
}

/// Parses `len` bytes of JSON at `json` as `kind` ([`DRIFT_ENTRIES`],
/// [`DRIFT_RADIO`] or [`DRIFT_SEARCH`]) and calls `emit` once per track, in
/// order. Returns the number of tracks, or -1 for an unknown kind.
///
/// # Safety
/// `json` must point to `len` readable bytes (or `len` be 0). `emit`, if not
/// null, must be safe to call with `ctx`; the track and its strings live only
/// for that call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drift_parse_tracks(
    kind: i32,
    json: *const u8,
    len: usize,
    emit: DriftTrackFn,
    ctx: *mut c_void,
) -> isize {
    // SAFETY: as this function's contract.
    let json = unsafe { slice(json, len) };
    let tracks: Vec<Track> = match kind {
        DRIFT_ENTRIES => simd::parse_entries(json),
        DRIFT_RADIO => simd::parse_radio(json),
        DRIFT_SEARCH => simd::parse_search(json),
        _ => return -1,
    };
    for track in &tracks {
        let item = DriftTrack {
            id: DriftStr::of(&track.id),
            title: DriftStr::of(&track.title),
            artist: DriftStr::of(&track.artist),
            duration: track.duration,
            from_playlist: track.from_playlist,
        };
        if let Some(emit) = emit {
            // SAFETY: the caller vouches for `emit` and `ctx`; `item` outlives the call.
            unsafe { emit(ctx, &item) };
        }
    }
    tracks.len() as isize
}

/// Parses a `browse` response for `FEmusic_moods_and_genres` and calls
/// `emit` once per mood or genre. Returns their number.
///
/// # Safety
/// As [`drift_parse_tracks`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drift_parse_genres(
    json: *const u8,
    len: usize,
    emit: DriftGenreFn,
    ctx: *mut c_void,
) -> usize {
    // SAFETY: as this function's contract.
    let genres: Vec<Genre> = simd::parse_genres(unsafe { slice(json, len) });
    for genre in &genres {
        let item = DriftGenre {
            title: DriftStr::of(&genre.title),
            params: DriftStr::of(&genre.params),
            section: DriftStr::of(&genre.section),
        };
        if let Some(emit) = emit {
            // SAFETY: as in `drift_parse_tracks`.
            unsafe { emit(ctx, &item) };
        }
    }
    genres.len()
}

/// Parses a genre page or a search response and calls `emit` once per
/// playlist. Returns their number.
///
/// # Safety
/// As [`drift_parse_tracks`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drift_parse_playlists(
    json: *const u8,
    len: usize,
    emit: DriftPlaylistFn,
    ctx: *mut c_void,
) -> usize {
    // SAFETY: as this function's contract.
    let playlists: Vec<Playlist> = simd::parse_playlists(unsafe { slice(json, len) });
    for playlist in &playlists {
        let item = DriftPlaylist {
            id: DriftStr::of(&playlist.id),
            title: DriftStr::of(&playlist.title),
            details: DriftStr::of(&playlist.details),
        };
        if let Some(emit) = emit {
            // SAFETY: as in `drift_parse_tracks`.
            unsafe { emit(ctx, &item) };
        }
    }
    playlists.len()
}

/// True if `text` is a link rather than a search (`Backend::isLink`).
///
/// # Safety
/// `text` must be valid for [`DriftStr`]'s rules.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drift_is_link(text: DriftStr) -> bool {
    // SAFETY: as this function's contract.
    drift_core::is_link(&unsafe { text.text() })
}

/// Calls `emit` once with the key that tells the same song's uploads apart
/// from other songs (`Backend::songKey`).
///
/// # Safety
/// `id` and `title` as [`drift_is_link`]; `emit` as [`drift_parse_tracks`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drift_song_key(id: DriftStr, title: DriftStr, emit: DriftStrFn, ctx: *mut c_void) {
    // SAFETY: as this function's contract.
    let track = Track::new(unsafe { id.text() }, unsafe { title.text() }, "");
    let key = drift_core::song_key(&track);
    if let Some(emit) = emit {
        // SAFETY: as in `drift_parse_tracks`.
        unsafe { emit(ctx, DriftStr::of(&key)) };
    }
}

/// Calls `emit` once with the video id of a `drift://play/<id>` link, empty
/// for anything else (`Backend::linkId`).
///
/// # Safety
/// As [`drift_song_key`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drift_link_id(link: DriftStr, emit: DriftStrFn, ctx: *mut c_void) {
    // SAFETY: as this function's contract.
    let id = drift_core::link_id(&unsafe { link.text() });
    if let Some(emit) = emit {
        // SAFETY: as in `drift_parse_tracks`.
        unsafe { emit(ctx, DriftStr::of(&id)) };
    }
}

/// Merges `genres` into `catalog` as `Backend::mergeGenres` does and calls
/// `emit` once per genre of the result, in order, saying where each comes from.
///
/// # Safety
/// `catalog` and `genres` must point to `catalog_len` and `genres_len`
/// [`DriftTitled`]s whose strings follow [`DriftStr`]'s rules (or the
/// lengths be 0); `emit` as [`drift_parse_tracks`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drift_merge_genres(
    catalog: *const DriftTitled,
    catalog_len: usize,
    genres: *const DriftTitled,
    genres_len: usize,
    emit: DriftSlotFn,
    ctx: *mut c_void,
) {
    // SAFETY: as this function's contract.
    let (catalog, genres) = unsafe { (titled(catalog, catalog_len), titled(genres, genres_len)) };
    fn pairs<'a>(list: &'a [(Cow<'_, str>, Cow<'_, str>)]) -> Vec<(&'a str, &'a str)> {
        list.iter().map(|(t, s)| (&**t, &**s)).collect()
    }
    for slot in merge_plan(&pairs(&catalog), &pairs(&genres)) {
        let (added, index) = match slot {
            MergeSlot::Catalog(i) => (false, i),
            MergeSlot::Added(i) => (true, i),
        };
        if let Some(emit) = emit {
            // SAFETY: as in `drift_parse_tracks`.
            unsafe { emit(ctx, added, index) };
        }
    }
}

#[cfg(test)]
mod tests;
