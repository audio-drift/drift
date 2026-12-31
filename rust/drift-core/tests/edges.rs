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

/// An artist's page: this header, these top songs, and shelves of cards.
fn artist_page(header: &str, songs: &str, shelves: &[&str]) -> String {
    let shelves: String = shelves
        .iter()
        .map(|cards| format!(r#", {{"musicCarouselShelfRenderer": {{"contents": [{cards}]}}}}"#))
        .collect();
    format!(
        r#"{{"header": {{{header}}}, "contents": [{{"musicShelfRenderer": {{"contents": [{songs}],
            "bottomEndpoint": {{"browseEndpoint": {{"browseId": "VLOLAKtop"}}}}}}}}{shelves}]}}"#
    )
}

/// A card that opens this page, and plays this playlist.
fn card(page: &str, title: &str, playlist: &str) -> String {
    format!(
        r#"{{"musicTwoRowItemRenderer": {{"title": {{"runs": [{{"text": "{title}"}}]}},
            "subtitle": {{"runs": [{{"text": "Сингл"}}, {{"text": " • "}}, {{"text": "2026"}}]}},
            "navigationEndpoint": {{"browseEndpoint": {{"browseId": "{page}"}}}},
            "thumbnailRenderer": {{"musicThumbnailRenderer": {{"thumbnail": {{"thumbnails": [
                {{"url": "https://p/small"}}, {{"url": "https://p/{title}"}}]}}}}}},
            "thumbnailOverlay": {{"play": {{"watchPlaylistEndpoint": {{"playlistId": "{playlist}"}}}}}}}}}}"#
    )
}

#[test]
fn an_artists_page() {
    let song = |i: usize| {
        format!(
            r#"{{"musicResponsiveListItemRenderer": {{"playlistItemData": {{"videoId": "s{i}"}}, "flexColumns": [
            {{"musicResponsiveListItemFlexColumnRenderer": {{"text": {{"runs": [{{"text": "Песня {i}"}}]}}}}}},
            {{"musicResponsiveListItemFlexColumnRenderer": {{"text": {{"runs": [{{"text": "Кино"}}]}}}}}}]}}}}"#
        )
    };
    let songs = (0..7).map(song).collect::<Vec<_>>().join(",");
    let header = |more: &str| {
        format!(
            r#""musicImmersiveHeaderRenderer": {{"title": {{"runs": [{{"text": "Кино"}}]}},
            "monthlyListenerCount": {{"runs": [{{"text": "20,1 млн слушателей в месяц"}}]}},
            "thumbnail": {{"musicThumbnailRenderer": {{"thumbnail": {{"thumbnails": [{{"url": "https://p/kino"}}]}}}}}}{more}}}"#
        )
    };
    let albums: Vec<String> = (0..9).map(|i| card(&format!("MPREb_{i}"), &format!("Альбом {i}"), "OLAKa")).collect();
    let shelves = [
        albums.join(","),
        // Without a playlist there is nothing to play.
        format!("{},{}", card("MPREb_s", "Дождь", "OLAKs"), card("MPREb_x", "Пусто", "")),
        // Neither playlists nor podcasts are the artist's releases.
        format!("{},{}", card("VLPL1", "Клипы", "PL1"), card("MPSPPL2", "Подкаст", "PL2")),
        card("UCdts", "Чиж & Co", ""),
    ];
    let shelves: Vec<&str> = shelves.iter().map(String::as_str).collect();
    let play = r#", "playButton": {"b": {"watchEndpoint": {"videoId": "v", "playlistId": "RDAOkino"}}}"#;
    let page = artist_page(&header(play), &songs, &shelves);
    let artist = both(drift_core::parse_artist, simd::parse_artist, &page).expect("an artist");
    assert_eq!((artist.name.as_str(), artist.details.as_str()), ("Кино", "20,1 млн слушателей в месяц"));
    assert_eq!((artist.photo.as_str(), artist.playlist.as_str()), ("https://p/kino", "RDAOkino"));
    assert_eq!(artist.songs.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["s0", "s1", "s2", "s3", "s4"]);
    assert_eq!((artist.songs[0].title.as_str(), artist.songs[0].artist.as_str()), ("Песня 0", "Кино"));
    // Eight of the nine albums, then the single.
    assert_eq!(artist.releases.len(), 9);
    let single = &artist.releases[8];
    assert_eq!(
        [&single.id, &single.title, &single.details, &single.picture],
        ["OLAKs", "Дождь", "Сингл • 2026", "https://p/Дождь"]
    );
    assert_eq!(artist.similar.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["UCdts"]);

    // No play button: all of the top songs. Nothing but a name is an artist too.
    let page = artist_page(&header(""), "", &[]);
    let artist = both(drift_core::parse_artist, simd::parse_artist, &page).expect("an artist");
    assert_eq!((artist.playlist.as_str(), artist.songs.len(), artist.releases.len()), ("OLAKtop", 0, 0));

    // A plain channel's page isn't one.
    let channel = artist_page(r#""musicVisualHeaderRenderer": {"title": {"runs": [{"text": "jawed"}]}}"#, "", &[]);
    for json in [channel.as_str(), "{}", "[]", "5"] {
        assert_eq!(both(drift_core::parse_artist, simd::parse_artist, json), None);
    }
}

#[test]
fn artists_found_and_of_a_track() {
    let found = both(
        drift_core::parse_artists,
        simd::parse_artists,
        r#"{"a": [
        {"musicResponsiveListItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "UCkino"}}, "flexColumns": [
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Кино"}]}}},
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Исполнитель • 20 млн"}]}}}]}},
        {"musicResponsiveListItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "UCb"}}, "flexColumns": [
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "B"}]}}},
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Artist"}]}}}]}},
        {"musicResponsiveListItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VLx"}}, "flexColumns": [
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "T"}]}}}]}}]}"#,
    );
    let found: Vec<_> = found.iter().map(|a| (a.id.as_str(), a.title.as_str(), a.details.as_str())).collect();
    assert_eq!(found, [("UCkino", "Кино", "20 млн"), ("UCb", "B", "")]);

    let run = |name: &str, id: &str, kind: &str| {
        format!(
            r#"{{"text": "{name}", "navigationEndpoint": {{"browseEndpoint": {{"browseId": "{id}",
            "browseEndpointContextSupportedConfigs": {{"browseEndpointContextMusicConfig": {{"pageType": "MUSIC_PAGE_TYPE_{kind}"}}}}}}}}}}"#
        )
    };
    let text = |text: &str| format!(r#"{{"text": "{text}"}}"#);
    let (duo, other) = (run("Simon & Garfunkel", "UCa", "ARTIST"), run("Егор Крид", "UCb", "ARTIST"));
    let (channel, album) = (run("jawed", "UCc", "USER_CHANNEL"), run("Album", "MPREb_a", "ALBUM"));
    let (comma, and, dot) = (text(", "), text(" & "), text(" • "));
    let cases: [(String, &[(&str, &str)]); 4] = [
        (
            [&duo, &comma, &text("No link"), &and, &other, &dot, &album].map(String::as_str).join(","),
            &[("Simon & Garfunkel", "UCa"), ("No link", ""), ("Егор Крид", "UCb")],
        ),
        ([&channel, &dot, &album].map(String::as_str).join(","), &[("jawed", "")]),
        (text("Shakira • 4.8B views"), &[]),
        (String::new(), &[]),
    ];
    for (runs, artists) in cases {
        let json = format!(r#"{{"a": {{"playlistPanelVideoRenderer": {{"longBylineText": {{"runs": [{runs}]}}}}}}}}"#);
        let found = both(drift_core::parse_track_artists, simd::parse_track_artists, &json);
        assert_eq!(found.iter().map(|(name, id)| (name.as_str(), id.as_str())).collect::<Vec<_>>(), artists);
    }
}

#[test]
fn lyrics_with_times_and_without() {
    let page = r#"{"tabs": [{"tabRenderer": {"title": "Up next"}},
        {"tabRenderer": {"endpoint": {"browseEndpoint": {"browseId": "MPLYt_x-1"}}}},
        {"tabRenderer": {"endpoint": {"browseEndpoint": {"browseId": "MPTRt_x-1"}}}}]}"#;
    assert_eq!(both(drift_core::parse_lyrics_page, simd::parse_lyrics_page, page), "MPLYt_x-1");
    assert_eq!(both(drift_core::parse_lyrics_page, simd::parse_lyrics_page, r#"{"tabs": []}"#), "");

    let timed = |lines: &[(&str, &str)]| {
        let line = |(text, at): &(&str, &str)| {
            format!(r#"{{"lyricLine": "{text}", "cueRange": {{"startTimeMilliseconds": {at}}}}}"#)
        };
        let lines: Vec<String> = lines.iter().map(line).collect();
        let json = format!(
            r#"{{"a": {{"lyricsData": {{"timedLyricsData": [{}], "sourceMessage": "Source: X"}}}}}}"#,
            lines.join(",")
        );
        both(drift_core::parse_lyrics, simd::parse_lyrics, &json)
    };
    let lyrics =
        timed(&[("♪", r#""0""#), ("One ", r#""1500""#), ("", r#""3000""#), ("Two", r#""4000""#)]).expect("lyrics");
    assert_eq!((lyrics.lines.join("|").as_str(), lyrics.source.as_str()), ("♪|One||Two", "Source: X"));
    assert_eq!(lyrics.starts, [0.0, 1.5, 3.0, 4.0]);
    let at = [-1.0, 0.0, 1.49, 1.5, 3.9, 400.0].map(|second| lyrics.line_at(second));
    assert_eq!(at, [None, Some(0), Some(0), Some(1), Some(2), Some(3)]);
    // Times that go back are no times, but the lines are still lyrics.
    let lyrics = timed(&[("One", r#""5000""#), ("Two", r#""1000""#)]).expect("lyrics");
    assert_eq!((lyrics.lines.len(), lyrics.starts.len(), lyrics.line_at(9.0)), (2, 0, None));
    assert_eq!(timed(&[]), None);
    // Nor are some of them, or none, as YouTube Music sends for some songs: no line is lit then.
    let lyrics = timed(&[("One", r#""0""#), ("Two", "null")]).expect("lyrics");
    assert_eq!((lyrics.lines.len(), lyrics.starts.len()), (2, 0));
    let bare = r#"{"a": {"lyricsData": {"timedLyricsData": [{"lyricLine": "One"}, {"lyricLine": "Two"}]}}}"#;
    let lyrics = both(drift_core::parse_lyrics, simd::parse_lyrics, bare).expect("lyrics");
    assert_eq!((lyrics.lines.join("|").as_str(), lyrics.line_at(60.0)), ("One|Two", None));

    let plain = r#"{"a": {"musicDescriptionShelfRenderer": {
        "description": {"runs": [{"text": "One\r\n\r\nTwo\n"}]}, "footer": {"runs": [{"text": "Source: Y"}]}}}}"#;
    let lyrics = both(drift_core::parse_lyrics, simd::parse_lyrics, plain).expect("lyrics");
    assert_eq!((lyrics.lines.join("|").as_str(), lyrics.source.as_str()), ("One||Two", "Source: Y"));
    assert_eq!(lyrics.line_at(9.0), None);
    let none = r#"{"contents": {"messageRenderer": {"text": {"runs": [{"text": "Lyrics not available"}]}}}}"#;
    assert_eq!(both(drift_core::parse_lyrics, simd::parse_lyrics, none), None);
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
