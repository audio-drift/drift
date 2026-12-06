//! `bench <dir> <iterations> [--simd]`: the workload `legacy_driver bench`
//! runs, with the same checksum, so the two are timed on identical work.

use std::time::Instant;

use drift_core::{Mode, RadioQueue, SplitMix64, Track, merge_genres, simd, song_key};
use serde_json::Value;

use super::track_from;

type Parse<T> = fn(&[u8]) -> Vec<T>;

struct Parsers {
    radio: Parse<Track>,
    search: Parse<Track>,
    entries: Parse<Track>,
    genres: Parse<drift_core::Genre>,
    playlists: Parse<drift_core::Playlist>,
    genre_playlists: Parse<String>,
}

const SERDE: Parsers = Parsers {
    radio: drift_core::parse_radio,
    search: drift_core::parse_search,
    entries: drift_core::parse_entries,
    genres: drift_core::parse_genres,
    playlists: drift_core::parse_playlists,
    genre_playlists: drift_core::parse_genre_playlists,
};

const SIMD: Parsers = Parsers {
    radio: simd::parse_radio,
    search: simd::parse_search,
    entries: simd::parse_entries,
    genres: simd::parse_genres,
    playlists: simd::parse_playlists,
    genre_playlists: simd::parse_genre_playlists,
};

/// Runs the workload and prints `{"impl", "iterations", "checksum", "kernel_ms"}`.
///
/// # Errors
/// If a workload file is missing.
pub fn run(dir: &str, iterations: usize, use_simd: bool) -> Result<(), String> {
    let read = |name: &str| std::fs::read(format!("{dir}/{name}")).map_err(|e| format!("{dir}/{name}: {e}"));
    let (radio, search, genres) = (read("radio.json")?, read("search.json")?, read("genres.json")?);
    let (playlists, entries) = (read("playlists.json")?, read("entries.json")?);
    let script: Value = serde_json::from_slice(&read("queue.json")?).map_err(|e| e.to_string())?;
    let seeds: Vec<Track> = script["seeds"].as_array().into_iter().flatten().map(track_from).collect();
    let mixes: Vec<Vec<Track>> = script["mixes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| m.as_array().into_iter().flatten().map(track_from).collect())
        .collect();
    let p = if use_simd { &SIMD } else { &SERDE };
    let mut radio_queue = RadioQueue::new(Mode::Playlist, SplitMix64::new(1));
    radio_queue.set_current(Track::new("zzzzzzzzzzz", "", ""));

    let start = Instant::now();
    let mut checksum = 0usize;
    for _ in 0..iterations {
        let mut all = (p.radio)(&radio);
        all.extend((p.search)(&search));
        all.extend((p.entries)(&entries));
        checksum += all.iter().map(|t| song_key(t).len()).sum::<usize>() + all.len();
        let mut catalog = Vec::new();
        merge_genres(&mut catalog, &(p.genres)(&genres), "US");
        checksum += catalog.len() + (p.playlists)(&playlists).len() + (p.genre_playlists)(&playlists).len();
        radio_queue.clear();
        radio_queue.set_seeds(seeds.clone());
        for mix in &mixes {
            let seed = radio_queue.next_seed().cloned().unwrap_or_default();
            radio_queue.add_radio(&seed, mix);
        }
        checksum += radio_queue.queue().len() + radio_queue.seen().len();
    }
    let kernel_ms = start.elapsed().as_secs_f64() * 1000.0;
    let name = if use_simd { "rust_simd" } else { "rust_serde" };
    println!(r#"{{"impl":"{name}","iterations":{iterations},"checksum":{checksum},"kernel_ms":{kernel_ms:.3}}}"#);
    Ok(())
}
