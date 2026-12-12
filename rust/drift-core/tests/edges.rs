//! Edge cases behind the branches the fixtures don't reach, on both backends.
#![forbid(unsafe_code)]

use drift_core::fold::eq_ignore_case;
use drift_core::{Mode, RadioQueue, SplitMix64, Track, is_link, link_id, simd};

fn both<T: PartialEq + std::fmt::Debug>(serde: fn(&[u8]) -> T, fast: fn(&[u8]) -> T, json: &str) -> T {
    let (a, b) = (serde(json.as_bytes()), fast(json.as_bytes()));
    assert_eq!(a, b, "backends differ on {json}");
    a
}

#[test]
fn entries_edges() {
    let t = both(
        drift_core::parse_entries,
        simd::parse_entries,
        r#"{"entries": [
        {"id": "a", "title": "[x]"}, {"id": "b", "title": "[", "duration": -0.0},
        {"id": "", "title": "t"}, {"id": "c", "title": ""}, {"id": "d", "title": "x]", "channel": "", "uploader": "U - Topic\n"},
        {"id": "e", "title": "y", "duration": 0}, "not an object"]}"#,
    );
    let ids: Vec<&str> = t.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["b", "d", "e"]);
    assert_eq!(t[0].duration.to_bits(), 0); // -0.0 reads as +0, as in Qt
    assert_eq!(t[1].artist, "U\n");
}

#[test]
fn radio_and_search_edges() {
    let r = both(
        drift_core::parse_radio,
        simd::parse_radio,
        r#"{"a": [
        {"playlistPanelVideoRenderer": {"videoId": "a", "title": {"runs": []}}},
        {"playlistPanelVideoRenderer": {"videoId": "", "title": {"runs": [{"text": "t"}]}}},
        {"playlistPanelVideoRenderer": 7},
        {"playlistPanelVideoRenderer": {"videoId": "b", "title": {"runs": [{"text": "t"}]}, "lengthText": {"runs": [{"text": "x:1"}]}}}]}"#,
    );
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].duration, 1.0);
    let s = both(
        drift_core::parse_search,
        simd::parse_search,
        r#"{"a": [
        {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "a"}, "flexColumns": [
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "T"}]}}},
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "4:45"}]}}}]}},
        {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "b"}, "flexColumns": [
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "T"}]}}},
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "A • 3"}]}}}]}},
        {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": ""}, "flexColumns": []}}]}"#,
    );
    assert_eq!(s.iter().map(|t| (t.artist.as_str(), t.duration)).collect::<Vec<_>>(), [("4:45", 0.0), ("A", 0.0)]);
}

#[test]
fn genre_and_playlist_edges() {
    let g = both(
        drift_core::parse_genres,
        simd::parse_genres,
        r#"{"gridRenderer": {"items": [
        {"musicNavigationButtonRenderer": {"buttonText": {"runs": [{"text": "A"}]}, "clickCommand": {"browseEndpoint": {"params": ""}}}},
        {"musicNavigationButtonRenderer": {"buttonText": {}, "clickCommand": {"browseEndpoint": {"params": "p"}}}},
        {"musicNavigationButtonRenderer": {"buttonText": {"runs": [{"text": "B"}]}, "clickCommand": {"browseEndpoint": {"params": "p"}}}}]}}"#,
    );
    assert_eq!(g.len(), 1);
    assert!(g[0].section.is_empty());
    let p = both(
        drift_core::parse_playlists,
        simd::parse_playlists,
        r#"{"a": [
        {"musicTwoRowItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VL"}}}},
        {"musicTwoRowItemRenderer": {"title": {"runs": []}}},
        {"musicResponsiveListItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VLx"}}, "flexColumns": [
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "T"}]}}},
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Album • Playlist"}]}}}]}},
        {"musicResponsiveListItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VLx"}}}}]}"#,
    );
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].details, "Album • Playlist");
}

#[test]
fn documents_with_pairs_and_lone_surrogates() {
    // A valid pair next to a lone surrogate: the retry keeps the pair.
    let json = r#"{"entries": [{"id": "a", "title": "\ud83d\ude00\udc00"}]}"#;
    let t = both(drift_core::parse_entries, simd::parse_entries, json);
    assert_eq!(t[0].title, "\u{1F600}\u{FFFD}");
    // Too deep for Qt, and repaired or not, still too deep.
    let deep = format!("{}\"\\ud800\"{}", "[".repeat(1100), "]".repeat(1100));
    assert!(both(drift_core::parse_radio, simd::parse_radio, &deep).is_empty());
}

#[test]
fn text_edges() {
    assert!(is_link("http://x"));
    assert!(!is_link("ftp://x"));
    assert_eq!(link_id("drift://"), "");
    assert_eq!(link_id("drift://PLAY/abcdefghijk"), "abcdefghijk");
    assert_eq!(link_id("drift://pause/abcdefghij"), "");
    assert!(eq_ignore_case("abc", "ABC"));
    assert!(!eq_ignore_case("abc", "ÀBC"));
    assert!(eq_ignore_case("àbc", "ÀBC"));
}

#[test]
fn queue_edges() {
    // Chain mode with an empty mix keeps its seed; a disliked or seen track is skipped.
    let mut radio = RadioQueue::new(Mode::Chain, SplitMix64::new(1));
    let seed = Track::new("s", "Seed", "");
    radio.dislike("d");
    let update = radio.add_radio(&seed, &[]);
    assert_eq!((update.added, radio.chain_seed().id.as_str()), (0, ""));
    let mix = [Track::new("d", "Disliked", ""), Track::new("a", "A", ""), Track::new("b", "a (live)", "")];
    radio.add_radio(&seed, &mix);
    assert_eq!(radio.queue().iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a"]);
    assert_eq!(radio.chain_seed().id, "a");
    // The seed's own id with a named current track names nothing.
    radio.set_current(Track::new("s", "Playing", ""));
    let update = radio.add_radio(&seed, &[Track::new("s", "Other", "")]);
    assert!(!update.named_current);
    assert_eq!(radio.current().title, "Playing");
    assert_eq!(radio.chain_seed().id, "s");

    // A playlist whose mixes keep coming back empty forgets what it has seen.
    let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(2));
    radio.set_seeds(vec![seed.clone(), Track::new("t", "T", "")]);
    radio.add_radio(&seed, &[Track::new("a", "A", "")]);
    radio.add_radio(&seed, &[Track::new("a", "A", "")]);
    assert_eq!(radio.empty_mixes(), 1);
    radio.add_radio(&seed, &[]);
    assert_eq!(radio.empty_mixes(), 0);
    assert!(radio.seen().is_empty());
    // Second and later passes let playlist songs play again.
    for _ in 0..4 {
        radio.next_seed();
    }
    assert_eq!(radio.cycle(), 1);
}

#[test]
fn seeds_come_and_go_within_a_pass() {
    let songs: Vec<Track> = ["a", "b", "c", "d"].iter().map(|id| Track::new(*id, *id, "")).collect();
    for seed in 0..20 {
        let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(seed));
        radio.set_seeds(songs.clone());
        let mut led: Vec<String> = (0..2).filter_map(|_| radio.next_seed().map(|t| t.id.clone())).collect();
        // One that had its turn goes, one that waits for it goes, and a new one joins.
        let waiting = songs.iter().map(|t| t.id.clone()).find(|id| !led.contains(id)).unwrap_or_default();
        assert!(radio.remove_seed(&led[0]) && radio.remove_seed(&waiting));
        assert!(!radio.remove_seed("unknown"));
        radio.add_seed(Track::new("e", "e", ""));
        led.extend((0..2).filter_map(|_| radio.next_seed().map(|t| t.id.clone())));
        assert_eq!(radio.cycle(), 0);
        led.push(waiting);
        led.sort();
        assert_eq!(led, ["a", "b", "c", "d", "e"]);
        radio.next_seed();
        assert_eq!(radio.cycle(), 1);
    }
}

#[test]
fn chain_start_and_going_back() {
    // A searched song starts its own chain and leads the queue once.
    let mut radio = RadioQueue::new(Mode::Chain, SplitMix64::new(3));
    let song = Track::new("s", "Song", "");
    radio.set_seeds(vec![song.clone()]);
    radio.set_chain_seed(song.clone());
    assert_eq!(radio.chain_seed().id, "s");
    assert!(radio.queue_seed(&song));
    radio.add_radio(&song, &[Track::new("a", "A", ""), Track::new("s", "Song", "")]);
    assert_eq!(radio.queue().iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["s", "a"]);
    // Going back puts the track playing at the head again.
    let first = radio.pop_next().unwrap_or_default();
    radio.push_front(first);
    assert_eq!(radio.queue()[0].id, "s");
}
