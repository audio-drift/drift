//! Calls every export through its C signature, the way `rustcore.cpp` does.

use super::*;

fn s(text: &str) -> DriftStr {
    DriftStr::of(text)
}

unsafe fn owned(text: DriftStr) -> String {
    // SAFETY: the strings handed to callbacks are valid for the call.
    unsafe { text.text() }.into_owned()
}

unsafe extern "C" fn push_track(ctx: *mut c_void, track: *const DriftTrack) {
    // SAFETY: `ctx` is the `Vec` each test passes, `track` lives for the call.
    let (out, t) = unsafe { (&mut *ctx.cast::<Vec<Track>>(), &*track) };
    // SAFETY: as above.
    let mut track = unsafe { Track::new(owned(t.id), owned(t.title), owned(t.artist)) };
    track.duration = t.duration;
    track.from_playlist = t.from_playlist;
    out.push(track);
}

unsafe extern "C" fn push_genre(ctx: *mut c_void, genre: *const DriftGenre) {
    // SAFETY: as in `push_track`.
    let (out, g) = unsafe { (&mut *ctx.cast::<Vec<[String; 3]>>(), &*genre) };
    // SAFETY: as in `push_track`.
    out.push(unsafe { [owned(g.title), owned(g.params), owned(g.section)] });
}

unsafe extern "C" fn push_playlist(ctx: *mut c_void, playlist: *const DriftPlaylist) {
    // SAFETY: as in `push_track`.
    let (out, p) = unsafe { (&mut *ctx.cast::<Vec<[String; 3]>>(), &*playlist) };
    // SAFETY: as in `push_track`.
    out.push(unsafe { [owned(p.id), owned(p.title), owned(p.details)] });
}

unsafe extern "C" fn push_str(ctx: *mut c_void, text: DriftStr) {
    // SAFETY: as in `push_track`.
    unsafe { (*ctx.cast::<Vec<String>>()).push(owned(text)) };
}

unsafe extern "C" fn push_slot(ctx: *mut c_void, added: bool, index: usize) {
    // SAFETY: as in `push_track`.
    unsafe { (*ctx.cast::<Vec<(bool, usize)>>()).push((added, index)) };
}

fn ctx<T>(out: &mut Vec<T>) -> *mut c_void {
    std::ptr::from_mut(out).cast()
}

#[test]
#[cfg_attr(miri, ignore = "simd-json's runtime CPU detection is outside Miri")]
fn tracks_cross_with_every_field() {
    let json = r#"{"entries": [{"id": "a", "title": "Söng", "channel": "Ar - Topic", "duration": 61.5}]}"#;
    let mut out = Vec::<Track>::new();
    // SAFETY: a live buffer, a matching callback and context.
    let n = unsafe { drift_parse_tracks(DRIFT_ENTRIES, json.as_ptr(), json.len(), Some(push_track), ctx(&mut out)) };
    assert_eq!(n, 1);
    assert_eq!((out[0].title.as_str(), out[0].artist.as_str(), out[0].duration), ("Söng", "Ar", 61.5));
    assert!(out[0].from_playlist);

    let radio = r#"{"x": {"playlistPanelVideoRenderer": {"videoId": "b", "title": {"runs": [{"text": "T"}]}}}}"#;
    let search = r#"{"x": {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "c"},
        "flexColumns": [{"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "S"}]}}}]}}}"#;
    for (kind, json, id) in [(DRIFT_RADIO, radio, "b"), (DRIFT_SEARCH, search, "c")] {
        let mut out = Vec::<Track>::new();
        // SAFETY: as above.
        assert_eq!(unsafe { drift_parse_tracks(kind, json.as_ptr(), json.len(), Some(push_track), ctx(&mut out)) }, 1);
        assert_eq!(out[0].id, id);
    }
    // SAFETY: as above; a null callback is skipped.
    assert_eq!(unsafe { drift_parse_tracks(DRIFT_RADIO, radio.as_ptr(), radio.len(), None, std::ptr::null_mut()) }, 1);
}

#[test]
fn bad_input_is_empty_not_a_crash() {
    // SAFETY: null with length 0 is allowed; an unknown kind reads nothing.
    unsafe {
        assert_eq!(drift_parse_tracks(7, std::ptr::null(), 0, None, std::ptr::null_mut()), -1);
        assert_eq!(drift_parse_genres(std::ptr::null(), 0, None, std::ptr::null_mut()), 0);
        assert_eq!(drift_parse_playlists(std::ptr::null(), 0, None, std::ptr::null_mut()), 0);
        assert!(!drift_is_link(DriftStr { ptr: std::ptr::null(), len: 0 }));
    }
}

#[test]
#[cfg_attr(miri, ignore = "simd-json's runtime CPU detection is outside Miri")]
fn genres_and_playlists_cross() {
    let genres = r#"{"gridRenderer": {"header": {"gridHeaderRenderer": {"title": {"runs": [{"text": "Moods"}]}}},
        "items": [{"musicNavigationButtonRenderer": {"buttonText": {"runs": [{"text": "Chill"}]},
        "clickCommand": {"browseEndpoint": {"params": "p1"}}}}]}}"#;
    let mut out = Vec::<[String; 3]>::new();
    // SAFETY: as in `tracks_cross_with_every_field`.
    assert_eq!(unsafe { drift_parse_genres(genres.as_ptr(), genres.len(), Some(push_genre), ctx(&mut out)) }, 1);
    assert_eq!(out[0], ["Chill", "p1", "Moods"].map(String::from));

    let playlists = r#"{"musicTwoRowItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VLpl"}},
        "title": {"runs": [{"text": "Mix"}]}, "subtitle": {"runs": [{"text": "1M views"}]}}}"#;
    let mut out = Vec::<[String; 3]>::new();
    // SAFETY: as above.
    let n = unsafe { drift_parse_playlists(playlists.as_ptr(), playlists.len(), Some(push_playlist), ctx(&mut out)) };
    assert_eq!(n, 1);
    assert_eq!(out[0], ["pl", "Mix", "1M views"].map(String::from));
    // SAFETY: as above, with no callback.
    unsafe {
        assert_eq!(drift_parse_genres(genres.as_ptr(), genres.len(), None, std::ptr::null_mut()), 1);
        assert_eq!(drift_parse_playlists(playlists.as_ptr(), playlists.len(), None, std::ptr::null_mut()), 1);
    }
}

#[test]
fn text_functions_cross() {
    let mut out = Vec::<String>::new();
    // SAFETY: borrowed `&str`s and a matching callback.
    unsafe {
        assert!(drift_is_link(s("  https://music.youtube.com/watch?v=x")));
        assert!(!drift_is_link(s("кино")));
        drift_song_key(s("id"), s("Artist - Song (Official Video)"), Some(push_str), ctx(&mut out));
        drift_song_key(s("id"), s("(Live)"), Some(push_str), ctx(&mut out));
        drift_link_id(s(" drift://play/abcdefghijk/ "), Some(push_str), ctx(&mut out));
        drift_link_id(s("drift://play/abcdefghij\u{17f}"), Some(push_str), ctx(&mut out));
        drift_link_id(s("x"), None, std::ptr::null_mut());
        drift_song_key(s("x"), s("x"), None, std::ptr::null_mut());
    }
    assert_eq!(out, ["song", "id", "abcdefghijk", ""]);
    // Invalid UTF-8 is replaced, not trusted.
    let bad = [b'h', 0xff, b'i'];
    let mut out = Vec::<String>::new();
    // SAFETY: a live 3-byte buffer.
    unsafe { drift_song_key(s(""), DriftStr { ptr: bad.as_ptr(), len: 3 }, Some(push_str), ctx(&mut out)) };
    assert_eq!(out, ["h\u{fffd}i"]);
}

#[test]
fn merge_reports_the_order() {
    let titled = |title, section| DriftTitled { title: s(title), section: s(section) };
    let catalog = [titled("Chill", "Moods"), titled("Pop", "Genres")];
    let genres = [titled("POP", "Genres"), titled("Focus", "Moods"), titled("Jazz", "Genres"), titled("K", "New")];
    let mut out = Vec::<(bool, usize)>::new();
    // SAFETY: live arrays and a matching callback.
    unsafe {
        drift_merge_genres(catalog.as_ptr(), 2, genres.as_ptr(), 4, Some(push_slot), ctx(&mut out));
        drift_merge_genres(std::ptr::null(), 0, std::ptr::null(), 0, Some(push_slot), ctx(&mut out));
        drift_merge_genres(catalog.as_ptr(), 2, std::ptr::null(), 0, None, std::ptr::null_mut());
    }
    assert_eq!(out, [(false, 0), (true, 1), (false, 1), (true, 2), (true, 3)]);
}
