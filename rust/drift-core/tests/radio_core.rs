//! The radio-core tests of `tests/drift_tests.cpp`, ported with the same
//! fixtures and run against both JSON backends.
#![forbid(unsafe_code)]

use drift_core::{
    CHAIN_EMPTY_MIXES, Genre, Mode, RadioQueue, SplitMix64, Track, is_link, link_id, merge_genres, simd, song_key,
};

struct Backend {
    entries: fn(&[u8]) -> Vec<Track>,
    radio: fn(&[u8]) -> Vec<Track>,
    search: fn(&[u8]) -> Vec<Track>,
    genres: fn(&[u8]) -> Vec<Genre>,
    playlists: fn(&[u8]) -> Vec<drift_core::Playlist>,
    genre_playlists: fn(&[u8]) -> Vec<String>,
}

const BACKENDS: [Backend; 2] = [
    Backend {
        entries: drift_core::parse_entries,
        radio: drift_core::parse_radio,
        search: drift_core::parse_search,
        genres: drift_core::parse_genres,
        playlists: drift_core::parse_playlists,
        genre_playlists: drift_core::parse_genre_playlists,
    },
    Backend {
        entries: simd::parse_entries,
        radio: simd::parse_radio,
        search: simd::parse_search,
        genres: simd::parse_genres,
        playlists: simd::parse_playlists,
        genre_playlists: simd::parse_genre_playlists,
    },
];

#[test]
fn parses_playlist_entries() {
    for b in &BACKENDS {
        let tracks = (b.entries)(
            br#"{"entries": [
            {"id": "a1", "title": "Song One", "channel": "Band - Topic", "duration": 200},
            {"id": "b2", "title": "[Private video]", "channel": null},
            {"id": "c3", "title": "Other - Song Two (Official Video)", "uploader": "Other"}
        ]}"#,
        );
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].artist, "Band");
        assert!(tracks[0].from_playlist);
        assert_eq!(tracks[0].duration, 200.0);
        assert_eq!(tracks[1].artist, "Other");
    }
}

#[test]
fn parses_youtube_music_radio() {
    for b in &BACKENDS {
        let tracks = (b.radio)(
            r#"{"contents": {"tabs": [{"items": [
            {"playlistPanelVideoRenderer": {"videoId": "pRpeEdMmmQ0",
                "title": {"runs": [{"text": "Waka Waka"}]},
                "longBylineText": {"runs": [{"text": "Shakira"}, {"text": " • 4.8B views"}]},
                "lengthText": {"runs": [{"text": "3:31"}]}}},
            {"automixPreviewVideoRenderer": {}}
        ]}]}}"#
                .as_bytes(),
        );
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0], Track { duration: 211.0, ..Track::new("pRpeEdMmmQ0", "Waka Waka", "Shakira") });
    }
}

#[test]
fn parses_youtube_music_search() {
    for b in &BACKENDS {
        let tracks = (b.search)(
            r#"{"contents": [
            {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "xtxjm7ciwmc"}, "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Группа крови"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Кино"}, {"text": " • "}, {"text": "Группа крови"}, {"text": " • "}, {"text": "4:45"}]}}}
            ]}},
            {"musicResponsiveListItemRenderer": {"flexColumns": []}}
        ]}"#
            .as_bytes(),
        );
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0], Track { duration: 285.0, ..Track::new("xtxjm7ciwmc", "Группа крови", "Кино") });
    }
}

#[test]
fn parses_moods_and_genres() {
    for b in &BACKENDS {
        let genres = (b.genres)(
            br#"{"contents": {"sectionListRenderer": {"contents": [
            {"gridRenderer": {"header": {"gridHeaderRenderer": {"title": {"runs": [{"text": "Moods & moments"}]}}}, "items": [
                {"musicNavigationButtonRenderer": {"buttonText": {"runs": [{"text": "Chill"}]},
                    "clickCommand": {"browseEndpoint": {"browseId": "FEmusic_moods_and_genres_category", "params": "chill"}}}},
                {"musicNavigationButtonRenderer": {"buttonText": {"runs": [{"text": "Broken"}]}, "clickCommand": {}}}
            ]}},
            {"gridRenderer": {"header": {"gridHeaderRenderer": {"title": {"runs": [{"text": "Genres"}]}}}, "items": [
                {"musicNavigationButtonRenderer": {"buttonText": {"runs": [{"text": "Rock"}]},
                    "clickCommand": {"browseEndpoint": {"browseId": "FEmusic_moods_and_genres_category", "params": "rock"}}}}
            ]}}
        ]}}}"#,
        );
        assert_eq!(genres.len(), 2);
        assert_eq!((genres[0].title.as_str(), genres[0].params.as_str()), ("Chill", "chill"));
        assert_eq!(genres[0].section, "Moods & moments");
        assert_eq!((genres[1].title.as_str(), genres[1].section.as_str()), ("Rock", "Genres"));
    }
}

#[test]
fn parses_genre_playlists() {
    for b in &BACKENDS {
        let ids = (b.genre_playlists)(
            br#"{"contents": [
            {"musicCarouselShelfRenderer": {"contents": [
                {"musicTwoRowItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VLRDCLAK5uy_one"}}}},
                {"musicTwoRowItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_album"}}}}
            ]}},
            {"gridRenderer": {"items": [
                {"musicTwoRowItemRenderer": {"title": {"runs": [{"text": "Two",
                    "navigationEndpoint": {"browseEndpoint": {"browseId": "VLRDCLAK5uy_two"}}}]}}},
                {"musicTwoRowItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VLRDCLAK5uy_one"}}}},
                {"musicTwoRowItemRenderer": {}}
            ]}}
        ]}"#,
        );
        assert_eq!(ids, ["RDCLAK5uy_one", "RDCLAK5uy_two"]);
        // A search for playlists lists rows; a song among them has no playlist page.
        let found = (b.genre_playlists)(
            br#"{"contents": [
            {"musicResponsiveListItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VLPLphonk"}}}},
            {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "xtxjm7ciwmc"}}}
        ]}"#,
        );
        assert_eq!(found, ["PLphonk"]);
    }
}

#[test]
fn parses_playlist_search() {
    for b in &BACKENDS {
        let playlists = (b.playlists)(
            r#"{"contents": [
            {"musicResponsiveListItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VLPLphonk"}}, "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Phonk Hits"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Playlist"}, {"text": " • "}, {"text": "Phonk Wave"}, {"text": " • "}, {"text": "1.2M views"}]}}}
            ]}},
            {"musicResponsiveListItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "UCartist"}}, "flexColumns": []}},
            {"musicResponsiveListItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "VLRDCLAK5uy_drift"}}, "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Drift Phonk"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "YouTube Music"}]}}}
            ]}}
        ]}"#
            .as_bytes(),
        );
        assert_eq!(playlists.len(), 2);
        assert_eq!((playlists[0].id.as_str(), playlists[0].title.as_str()), ("PLphonk", "Phonk Hits"));
        assert_eq!(playlists[0].details, "Phonk Wave • 1.2M views");
        assert_eq!((playlists[1].id.as_str(), playlists[1].details.as_str()), ("RDCLAK5uy_drift", "YouTube Music"));
    }
}

fn genre(title: &str, params: &str, section: &str) -> Genre {
    Genre { title: title.into(), params: params.into(), section: section.into(), ..Genre::default() }
}

#[test]
fn merges_regional_catalogs() {
    let mut catalog =
        vec![genre("Chill", "chill", "Moods"), genre("Rock", "rock", "Genres"), genre("Metal", "metal", "Genres")];
    let us = [
        genre("chill", "chill-us", "Moods"),
        genre("Hip-hop", "hiphop", "Genres"),
        genre("Holiday", "holiday", "Seasonal"),
    ];
    merge_genres(&mut catalog, &us, "US");
    let titles: Vec<&str> = catalog.iter().map(|g| g.title.as_str()).collect();
    assert_eq!(titles, ["Chill", "Rock", "Metal", "Hip-hop", "Holiday"]);
    assert!(catalog[0].region.is_empty());
    assert_eq!(catalog[3].region, "US");
}

#[test]
fn tells_links_from_searches() {
    assert!(is_link(" https://music.youtube.com/playlist?list=PLx "));
    assert!(is_link("music.youtube.com/playlist?list=PLx"));
    assert!(!is_link("кино группа крови"));
}

#[test]
fn song_key_ignores_upload_variants() {
    let video = Track::new("x", "Rick Astley - Never Gonna Give You Up (Official Video) [4K]", "Rick Astley");
    let audio = Track::new("y", "Never Gonna Give You Up", "Rick Astley");
    assert_eq!(song_key(&video), song_key(&audio));
    assert_eq!(song_key(&Track::new("z", "(Intro)", "")), "z");
}

#[test]
fn reads_a_drift_link() {
    assert_eq!(link_id("drift://play/pRpeEdMmmQ0"), "pRpeEdMmmQ0");
    assert_eq!(link_id("drift://play/pRpeEdMmmQ0/\n"), "pRpeEdMmmQ0");
    assert_eq!(link_id("drift://play/a_b-c_d-e_f"), "a_b-c_d-e_f");
    for no in [
        "",
        "--from-setup",
        "https://music.youtube.com/watch?v=pRpeEdMmmQ0",
        "drift://play/pRpeEdMmmQ0x",
        "drift://play/short",
        "drift://play/--exec rm -",
        "drift://play/\u{212a}aaaaaaaaaa",
    ] {
        assert_eq!(link_id(no), "", "{no:?}");
    }
}

fn mix_of(n: usize) -> Vec<Track> {
    (0..n).map(|i| Track::new(format!("m{i}"), format!("Mix {i}"), "C")).collect()
}

#[test]
fn radio_skips_seed_and_repeats_and_caps() {
    let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(1));
    let seed = Track::new("s", "Seed Song", "A");
    let mut mix = vec![seed.clone(), Track::new("d1", "Dup", "B"), Track::new("d2", "B - Dup (Lyrics)", "B")];
    mix.extend(mix_of(10));
    radio.add_radio(&seed, &mix);
    assert_eq!(radio.queue().len(), 5);
    assert_eq!((radio.queue()[0].id.as_str(), radio.queue()[1].id.as_str()), ("d1", "m0"));
    radio.add_radio(&seed, &mix);
    assert_eq!(radio.queue().len(), 10);
    assert_eq!(radio.queue()[5].id, "m4");
}

#[test]
fn seeds_cycle_through_whole_playlist() {
    let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(2));
    radio.set_seeds((0..6).map(|i| Track::new(i.to_string(), format!("Song {i}"), "A")).collect());
    let pass = |radio: &mut RadioQueue<SplitMix64>| {
        let mut ids: Vec<String> = (0..6).map(|_| radio.next_seed().unwrap().id.clone()).collect();
        ids.sort();
        ids
    };
    let first = pass(&mut radio);
    assert_eq!(first, ["0", "1", "2", "3", "4", "5"]);
    assert_eq!(pass(&mut radio), first);
    assert_eq!(radio.cycle(), 1);
}

#[test]
fn small_playlist_radio_starts_over_when_mixes_run_dry() {
    let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(3));
    let seed = Track::new("s", "Seed", "A");
    radio.set_seeds(vec![seed.clone()]);
    radio.add_radio(&seed, &mix_of(5));
    radio.add_radio(&seed, &mix_of(5));
    assert_eq!(radio.queue().len(), 5);
    radio.add_radio(&seed, &mix_of(5));
    assert_eq!(radio.queue().len(), 10);
}

#[test]
fn genre_radio_returns_to_its_songs_sooner() {
    let mut radio = RadioQueue::new(Mode::Genre, SplitMix64::new(4));
    let seed = Track::new("s", "Seed", "A");
    radio.set_seeds(vec![seed.clone()]);
    radio.add_radio(&seed, &mix_of(5));
    assert_eq!(radio.queue().len(), 2);
}

#[test]
fn chain_radio_follows_the_newest_track() {
    let mut radio = RadioQueue::new(Mode::Chain, SplitMix64::new(5));
    let seed = Track::new("s", "Seed", "A");
    radio.add_radio(&seed, &mix_of(12));
    assert_eq!(radio.queue().len(), 10);
    assert_eq!(radio.chain_seed().id, "m9");
    // Nothing new: hop to a random track of the mix rather than get stuck.
    radio.add_radio(&seed, &mix_of(3));
    assert!(["m0", "m1", "m2"].contains(&radio.chain_seed().id.as_str()));
    assert_eq!(radio.mode(), Mode::Chain);
}

#[test]
fn a_chain_with_nothing_new_left_repeats_what_was_heard() {
    let mut radio = RadioQueue::new(Mode::Chain, SplitMix64::new(5));
    let seed = Track::new("s", "Seed", "A");
    assert!(radio.queue_seed(&seed));
    assert!(!radio.add_radio(&seed, &mix_of(4)).forgotten);
    for _ in 0..3 {
        radio.pop_next();
    }
    // "s", "m0" and "m1" were heard; "m2" and "m3" are still to come.
    for _ in 1..CHAIN_EMPTY_MIXES {
        let update = radio.add_radio(&seed, &mix_of(4));
        assert_eq!((update.added, update.forgotten), (0, false));
    }
    assert!(radio.add_radio(&seed, &mix_of(4)).forgotten);
    assert_eq!(radio.add_radio(&seed, &mix_of(4)).added, 2);
    let ids: Vec<&str> = radio.queue().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["m2", "m3", "m0", "m1"]);

    // The one playing doesn't follow itself.
    let mut radio = RadioQueue::new(Mode::Chain, SplitMix64::new(5));
    radio.set_current(Track::new("m1", "Mix 1", "C"));
    radio.add_radio(&seed, &mix_of(3));
    let ids: Vec<&str> = radio.queue().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["m0", "m2"]);
}

#[test]
fn an_id_only_track_is_named_by_its_mix_and_dislikes_stay_out() {
    let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(6));
    radio.set_current(Track::new("abcdefghijk", "", ""));
    radio.dislike("m1");
    let seed = Track::new("abcdefghijk", "", "");
    let mut mix = vec![Track::new("abcdefghijk", "Named", "Artist")];
    mix.extend(mix_of(4));
    let update = radio.add_radio(&seed, &mix);
    assert!(update.named_current);
    assert_eq!((radio.current().title.as_str(), radio.current().artist.as_str()), ("Named", "Artist"));
    assert!(radio.queue().iter().all(|t| t.id != "m1"));
    assert!(radio.seen().contains("named"));
    assert_eq!(radio.pop_next().map(|t| t.id), Some("m0".to_owned()));
    radio.clear();
    assert!(radio.queue().is_empty() && radio.seen().is_empty());
    assert_eq!(radio.empty_mixes(), 0);
}

#[test]
fn a_dislike_takes_every_copy_off_the_queue() {
    let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(6));
    for id in ["a", "b", "a", "c", "a"] {
        radio.push_back(Track::new(id, id, ""));
    }
    radio.dislike("a");
    let ids: Vec<&str> = radio.queue().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["b", "c"]);
}

#[test]
fn no_seeds_means_no_seed() {
    let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::from_entropy());
    assert!(radio.next_seed().is_none());
    assert_eq!(radio.cycle(), -1);
}
