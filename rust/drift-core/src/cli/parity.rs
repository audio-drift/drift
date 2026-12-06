//! `parity <case.json>`: one JSON line per checked result, in the order and
//! shape `legacy_driver parity` prints, for `parity/compare.py`.

use std::io::Write;

use drift_core::{Genre, Mode, RadioQueue, SplitMix64, Track, is_link, link_id, merge_genres, song_key};
use serde_json::{Value, json};

use super::{track_from, track_json};

fn base64_decode(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for byte in text.bytes() {
        let Some(digit) = ALPHABET.iter().position(|&a| a == byte) else { continue };
        acc = (acc << 6) | digit as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn tracks(list: &[Track]) -> Value {
    list.iter().map(track_json).collect()
}

fn genre_from(v: &Value) -> Genre {
    let text = |key: &str| v[key].as_str().unwrap_or_default().to_owned();
    Genre {
        title: text("title"),
        params: text("params"),
        section: text("section"),
        query: text("query"),
        region: text("region"),
        playlist: text("playlist"),
    }
}

fn genres(list: &[Genre]) -> Value {
    list.iter()
        .map(|g| {
            json!({"title": g.title, "params": g.params, "section": g.section, "query": g.query,
                        "region": g.region, "playlist": g.playlist})
        })
        .collect()
}

fn parse_doc(kind: &str, raw: &[u8], simd: bool) -> Value {
    use drift_core::simd as s;
    let pick =
        |serde: fn(&[u8]) -> Vec<Track>, fast: fn(&[u8]) -> Vec<Track>| if simd { fast(raw) } else { serde(raw) };
    match kind {
        "radio" => json!({"tracks": tracks(&pick(drift_core::parse_radio, s::parse_radio))}),
        "search" => json!({"tracks": tracks(&pick(drift_core::parse_search, s::parse_search))}),
        "entries" => json!({"tracks": tracks(&pick(drift_core::parse_entries, s::parse_entries))}),
        "genres" if simd => json!({"genres": genres(&s::parse_genres(raw))}),
        "genres" => json!({"genres": genres(&drift_core::parse_genres(raw))}),
        "genre_playlists" if simd => json!({"ids": s::parse_genre_playlists(raw)}),
        "genre_playlists" => json!({"ids": drift_core::parse_genre_playlists(raw)}),
        _ => {
            let found = if simd { s::parse_playlists(raw) } else { drift_core::parse_playlists(raw) };
            let list: Vec<Value> =
                found.iter().map(|p| json!({"id": p.id, "title": p.title, "details": p.details})).collect();
            json!({"playlists": list})
        }
    }
}

fn with(mut line: Value, extra: Value) -> Value {
    if let (Some(line), Value::Object(extra)) = (line.as_object_mut(), extra) {
        line.extend(extra);
    }
    line
}

fn queue_lines(q: &Value, seed: u64, out: &mut impl FnMut(Value)) {
    let mode = match q["mode"].as_str() {
        Some("chain") => Mode::Chain,
        Some("genre") => Mode::Genre,
        _ => Mode::Playlist,
    };
    let mut radio = RadioQueue::new(mode, SplitMix64::new(seed));
    radio.set_current(track_from(&q["current"]));
    for id in q["disliked"].as_array().into_iter().flatten() {
        radio.dislike(id.as_str().unwrap_or_default());
    }
    radio.set_seeds(q["seeds"].as_array().into_iter().flatten().map(track_from).collect());
    for (i, op) in q["ops"].as_array().into_iter().flatten().enumerate() {
        let mut line = json!({"sec": "queue", "i": i, "op": op["op"]});
        if op["op"] == "next_seed" {
            line = with(line, json!({"id": radio.next_seed().map(|t| t.id.clone())}));
        } else {
            let mix: Vec<Track> = op["mix"].as_array().into_iter().flatten().map(track_from).collect();
            let update = radio.add_radio(&track_from(&op["seed"]), &mix);
            let random = mode == Mode::Chain && update.added == 0 && !mix.is_empty();
            line = with(line, json!({"chain_seed": radio.chain_seed().id, "chain_random": random}));
            if random {
                line = with(line, json!({"mix_ids": mix.iter().map(|t| t.id.as_str()).collect::<Vec<_>>()}));
            }
        }
        let seen: Vec<&String> = radio.seen().iter().collect();
        let state = json!({"queue": radio.queue().iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            "seen": seen, "empty_mixes": radio.empty_mixes(), "cycle": radio.cycle(),
            "current_title": radio.current().title, "current_artist": radio.current().artist});
        out(with(line, state));
    }
}

/// Runs one case file, parsing with simd-json if `simd`, else serde_json.
///
/// # Errors
/// If the case file can't be read or isn't JSON.
pub fn run(path: &str, simd: bool) -> Result<(), String> {
    let text = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let case: Value = serde_json::from_slice(&text).map_err(|e| format!("{path}: {e}"))?;
    let mut stdout = std::io::BufWriter::new(std::io::stdout().lock());
    let mut emit = |line: Value| {
        let _ = writeln!(stdout, "{line}");
    };
    let list = |key: &str| case[key].as_array().cloned().unwrap_or_default();
    for (i, doc) in list("docs").iter().enumerate() {
        let kind = doc["kind"].as_str().unwrap_or_default();
        let raw = base64_decode(doc["b64"].as_str().unwrap_or_default());
        emit(with(json!({"sec": "parse", "i": i, "kind": kind}), parse_doc(kind, &raw, simd)));
    }
    for (i, key) in list("keys").iter().enumerate() {
        emit(json!({"sec": "key", "i": i, "key": song_key(&track_from(key))}));
    }
    for (i, link) in list("links").iter().enumerate() {
        let link = link.as_str().unwrap_or_default();
        emit(json!({"sec": "link", "i": i, "is_link": is_link(link), "id": link_id(link)}));
    }
    for (i, merge) in list("merges").iter().enumerate() {
        let mut catalog: Vec<Genre> = merge["catalog"].as_array().into_iter().flatten().map(genre_from).collect();
        let more: Vec<Genre> = merge["genres"].as_array().into_iter().flatten().map(genre_from).collect();
        merge_genres(&mut catalog, &more, merge["region"].as_str().unwrap_or_default());
        emit(json!({"sec": "merge", "i": i, "catalog": genres(&catalog)}));
    }
    let seed = case["seed"].as_u64().unwrap_or(0);
    queue_lines(&case["queue"], seed, &mut emit);
    Ok(())
}
