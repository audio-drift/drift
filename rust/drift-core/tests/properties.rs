//! Property tests: invariants that must hold for any input, not just the fixtures.
#![forbid(unsafe_code)]

use std::collections::HashSet;

use drift_core::{Mode, RadioQueue, SplitMix64, Track, link_id, simd, song_key};
use proptest::prelude::*;

fn title() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-zA-Z0-9 ()\\[\\]-]{0,24}",
        "\\PC{0,16}",
        Just("Artist - Song (Official Video) [4K]".to_owned()),
        Just("ΑΣ σς İı ß \u{a0}\u{3000}(x)".to_owned()),
    ]
}

fn track() -> impl Strategy<Value = Track> {
    ("[a-zA-Z0-9_-]{11}", title()).prop_map(|(id, title)| Track::new(id, title, "A"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Malformed bytes yield nothing, never a panic, and both backends agree.
    #[test]
    fn parsers_never_panic_and_agree(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
        prop_assert_eq!(drift_core::parse_radio(&bytes), simd::parse_radio(&bytes));
        prop_assert_eq!(drift_core::parse_search(&bytes), simd::parse_search(&bytes));
        prop_assert_eq!(drift_core::parse_entries(&bytes), simd::parse_entries(&bytes));
        prop_assert_eq!(drift_core::parse_genres(&bytes), simd::parse_genres(&bytes));
        prop_assert_eq!(drift_core::parse_playlists(&bytes), simd::parse_playlists(&bytes));
        prop_assert_eq!(drift_core::parse_artist(&bytes), simd::parse_artist(&bytes));
        prop_assert_eq!(drift_core::parse_artists(&bytes), simd::parse_artists(&bytes));
        prop_assert_eq!(drift_core::parse_track_artists(&bytes), simd::parse_track_artists(&bytes));
        prop_assert_eq!(drift_core::parse_lyrics_page(&bytes), simd::parse_lyrics_page(&bytes));
        prop_assert_eq!(drift_core::parse_lyrics(&bytes), simd::parse_lyrics(&bytes));
    }

    /// Valid JSON of any shape: the two backends see the same renderers.
    #[test]
    fn backends_agree_on_any_json(json in arb_json()) {
        let raw = json.to_string();
        let b = raw.as_bytes();
        prop_assert_eq!(drift_core::parse_radio(b), simd::parse_radio(b));
        prop_assert_eq!(drift_core::parse_search(b), simd::parse_search(b));
        prop_assert_eq!(drift_core::parse_playlists(b), simd::parse_playlists(b));
        prop_assert_eq!(drift_core::parse_genres(b), simd::parse_genres(b));
        prop_assert_eq!(drift_core::parse_entries(b), simd::parse_entries(b));
        prop_assert_eq!(drift_core::parse_artist(b), simd::parse_artist(b));
        prop_assert_eq!(drift_core::parse_artists(b), simd::parse_artists(b));
        prop_assert_eq!(drift_core::parse_track_artists(b), simd::parse_track_artists(b));
        prop_assert_eq!(drift_core::parse_lyrics_page(b), simd::parse_lyrics_page(b));
        prop_assert_eq!(drift_core::parse_lyrics(b), simd::parse_lyrics(b));
    }

    /// A song key is never empty; a key built from a key is the same key.
    #[test]
    fn song_key_is_stable(t in track()) {
        let key = song_key(&t);
        prop_assert!(!key.is_empty());
        // The id fallback is case-sensitive; re-keying it as a title would lowercase it.
        prop_assume!(key != t.id);
        let again = song_key(&Track::new(t.id.clone(), key.clone(), ""));
        prop_assert!(again == key || key.contains(" - "), "{:?} -> {:?}", key, again);
    }

    /// Only 11 ASCII id characters ever come out of a link.
    #[test]
    fn link_ids_are_ascii(link in "\\PC{0,40}", id in "[a-zA-Z0-9_-]{11}") {
        let got = link_id(&link);
        prop_assert!(got.is_empty() || (got.len() == 11 && got.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')));
        let built = format!("drift://play/{id}");
        prop_assert_eq!(link_id(&built), id);
    }

    /// Each pass leads with every seed exactly once, in some order.
    #[test]
    fn seed_passes_are_permutations(n in 1usize..12, passes in 1usize..4, seed in any::<u64>()) {
        let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(seed));
        radio.set_seeds((0..n).map(|i| Track::new(i.to_string(), format!("s{i}"), "")).collect());
        for _ in 0..passes {
            let mut ids: Vec<usize> = (0..n).map(|_| radio.next_seed().unwrap().id.parse().unwrap()).collect();
            ids.sort_unstable();
            prop_assert_eq!(ids, (0..n).collect::<Vec<_>>());
        }
    }

    /// The queue never holds a disliked track, the seed itself, or two of one song.
    #[test]
    fn queue_invariants(mixes in proptest::collection::vec(proptest::collection::vec(track(), 0..12), 1..8),
                        mode in prop_oneof![Just(Mode::Playlist), Just(Mode::Genre), Just(Mode::Chain)],
                        seed in any::<u64>()) {
        let mut radio = RadioQueue::new(mode, SplitMix64::new(seed));
        let disliked: HashSet<String> = mixes.iter().flatten().step_by(5).map(|t| t.id.clone()).collect();
        for id in &disliked {
            radio.dislike(id.clone());
        }
        let seeds: Vec<Track> = mixes.iter().filter_map(|m| m.first().cloned()).collect();
        radio.set_seeds(seeds);
        for mix in &mixes {
            let seed = radio.next_seed().cloned().unwrap_or_default();
            let before = radio.queue().len();
            let update = radio.add_radio(&seed, mix);
            prop_assert!(update.added <= mode.per_seed());
            prop_assert_eq!(radio.queue().len(), before + update.added);
            for t in radio.queue().iter().skip(before) {
                prop_assert!(!disliked.contains(&t.id));
                prop_assert_ne!(&t.id, &seed.id);
            }
            let keys: Vec<String> = radio.queue().iter().skip(before).map(song_key).collect();
            let unique: HashSet<&String> = keys.iter().collect();
            prop_assert_eq!(unique.len(), keys.len());
        }
    }
}

fn arb_json() -> impl Strategy<Value = serde_json::Value> {
    use serde_json::{Value, json};
    let keys = prop_oneof![
        Just("playlistPanelVideoRenderer"),
        Just("musicResponsiveListItemRenderer"),
        Just("gridRenderer"),
        Just("musicTwoRowItemRenderer"),
        Just("musicNavigationButtonRenderer"),
        Just("runs"),
        Just("text"),
        Just("title"),
        Just("videoId"),
        Just("flexColumns"),
        Just("entries"),
        Just("id"),
        Just("items"),
        Just("navigationEndpoint"),
        Just("browseEndpoint"),
        Just("browseId"),
        Just("z"),
        Just("a"),
    ];
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i32>().prop_map(Value::from),
        any::<f64>().prop_filter("finite", |f| f.is_finite()).prop_map(Value::from),
        prop_oneof![Just("VLPL1".to_owned()), Just("3:31".to_owned()), Just("a • b • 1:00".to_owned()), "\\PC{0,8}"]
            .prop_map(Value::from),
    ];
    leaf.prop_recursive(6, 64, 6, move |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..5).prop_map(Value::from),
            proptest::collection::vec((keys.clone(), inner), 0..5)
                .prop_map(|kv| Value::Object(kv.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())),
        ]
    })
    .prop_map(|v| json!({"contents": v}))
}
