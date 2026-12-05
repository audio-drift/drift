# Drift radio core → Safe Rust: Architectural Blueprint

Scope: the pure, I/O-free half of `src/backend.cpp`: the YouTube Music / yt-dlp
JSON parsers, song keys, link parsing, the genre catalog merge, and the
seed/queue state machine. The Qt Quick UI, mpv IPC, MPRIS/SMTC/NowPlaying,
Discord, the updater and every network or process call stay in C++. They are
platform glue, and calling Rust from them would need `unsafe` FFI, which this
port rules out (`#![forbid(unsafe_code)]`). Wiring the crate into the app
(for example through `cxx-qt`) is a separate follow-up.

## 1. Codebase audit, legacy census and latent bugs

Census of `src/` from `telemetry.py scan-codebase --phase before`: 19 files,
2317 code LOC, 23.8 % comments, largest file `backend.cpp` (1026 code LOC),
max nesting 5, 224 pointer and memory "hazard" tokens (mostly Qt parent-owned
`new`). The ported surface is about 330 LOC of `backend.cpp` (lines 104–506).

I probed Qt 6.4's actual behaviour with two small programs
(`rust/parity/probe/`) rather than assuming it:

| Behaviour | Qt 6.4 | Consequence for the port |
|---|---|---|
| Object key order | sorted by code point, duplicate key keeps the last | serde_json `BTreeMap` already matches; simd-json objects must be sorted and de-duplicated |
| UTF-8 BOM | skipped | strip it |
| Nesting | up to 1024 levels | serde_json stops at 128: raw-byte depth pre-check plus `unbounded_depth` |
| `"\ud83d"` lone surrogate | kept in the QString | Rust `String` can't hold it: repair to U+FFFD and retry (documented epsilon) |
| `-0.0` | `+0` | normalise zero |
| `1e400`, `1e-400` | whole document rejected | serde rejects `1e400`; `1e-400` → 0 (out of contract, documented) |
| `1.` | accepted | serde rejects (invalid JSON; out of contract, documented) |
| `QString::toInt` | trims ASCII whitespace, `+5` ok, out of range → 0 | `trim_matches(ascii ws)` + `parse::<i32>()` |
| `toLower` | full mapping, no final-sigma rule | map per `char` (`char::to_lowercase`), never `str::to_lowercase` |
| `compare(CaseInsensitive)` | simple case folding (`ß`≠`SS`, `ı`≠`i`, U+1FD3 = U+0390) | simple-folding table, checked against Qt over every code point |
| `\s` in QRegularExpression | ASCII only | explicit ASCII class |
| `simplified()` | Unicode `isSpace` | `char::is_whitespace`, checked over every code point |

Latent bugs found, all logged in `migration_telemetry.json`:

1. **`linkId` lets non-ASCII "video ids" through** (`backend.cpp:445`). The
   regex is case-insensitive, and PCRE2 folds case with Unicode, so
   `drift://play/ſſſſſſſſſſſ` and the Kelvin sign `K` match. Rust matches
   ASCII only. This is the one intentional behaviour change, and the parity
   comparator states it as an explicit rule.
2. **`seconds()` signed overflow is UB** (`backend.cpp:131`). Rust wraps
   explicitly, the same result GCC produces, but defined.
3. **`nextSeed()` with no seeds indexes out of range** (`backend.cpp:461`).
   Rust returns `Option`.
4. **Empty-seed radio wipes the seen set on every empty mix**
   (`backend.cpp:497`). Unreachable today; preserved and documented.

## 2. Target Safe Rust architecture and module graph

Crate `rust/drift-core` (lib + `drift-core` CLI), `#![forbid(unsafe_code)]`
in both roots, each file ≤ 400 LOC:

```
lib.rs ── model.rs      Track, Genre, Playlist
       ├─ node.rs       JsonNode trait + Qt-style accessors (to_string/to_double/to_object)
       ├─ document.rs   bytes → DOM: BOM, depth check, lone-surrogate repair; serde + simd backends
       ├─ walk.rs       collect_renderers (sorted-key traversal)
       ├─ text.rs       runs, seconds, qt_to_int, simplified, song_key, is_link, link_id
       ├─ fold.rs       simple case folding (Qt compare CaseInsensitive)
       ├─ parse.rs      parse_entries/radio/search/genres/playlists/genre_playlists
       ├─ genres.rs     merge_genres
       ├─ rng.rs        SplitMix64 + Fisher–Yates (RandomSource trait)
       └─ queue.rs      RadioQueue: set_seeds, next_seed, add_radio
bin/drift-core.rs       parity <case> | bench <dir> <n> [--simd] | unicode
```

| Legacy C++ symbol | Rust module and item | Transformation |
|---|---|---|
| `backend.cpp::runs`, `flexColumn`, `seconds` | `text.rs::runs`, `flex_column`, `seconds` | generic over `JsonNode`; defined wrap-around |
| `backend.cpp::collectRenderers` | `walk.rs::collect_renderers` | returns `Vec<&N>` borrows, no copies |
| `Backend::parseEntries/Radio/Search/Genres/Playlists/GenrePlaylists` | `parse.rs::parse_*` | one generic body, two JSON backends |
| `Backend::mergeGenres` | `genres.rs::merge_genres` | simple-fold equality |
| `Backend::isLink/songKey/linkId` | `text.rs::is_link/song_key/link_id` | ASCII-only id guard (bug fix) |
| `Backend::setSeeds/nextSeed/addRadio` + `m_seeds…m_chainSeed` | `queue.rs::RadioQueue` | owned state, `Mode` enum instead of `m_chain` + `m_genre.title`, injected RNG |
| `QRandomGenerator::global()` | `rng.rs::SplitMix64` | deterministic and seedable for tests |

## 3. API ergonomics and call-site modernisation

Before (C++). The mode is spread over two fields, the RNG is global, and
side effects are hidden in `queueChanged()`:

```cpp
const int perSeed = m_chain ? kChainPerSeed : !m_genre.title.isEmpty() ? kGenreRadioPerSeed : kRadioPerSeed;
...
Track Backend::nextSeed() { ... return m_seeds.at(m_seedOrder.at(m_seedCursor++)); } // UB when empty
```

After (Rust). The mode is one enum, the RNG is injected, and the result says
what changed:

```rust
let mut radio = RadioQueue::new(Mode::Playlist, SplitMix64::new(7));
radio.set_seeds(seeds);
if let Some(seed) = radio.next_seed().cloned() {
    let update = radio.add_radio(&seed, &mix);   // AddRadio { added, named_current }
}
```

The parsers take bytes and return owned values:
`drift_core::parse_radio(&bytes) -> Vec<Track>`. The `simd` module offers
the same API on `&mut [u8]`.

## 4. Test harness, property fuzzing and parity strategy

- Unit tests port all of the radio-core tests in `tests/drift_tests.cpp`
  (same JSON fixtures), plus doc-tests on every public item and `proptest`
  properties: parsers never panic on arbitrary bytes; `song_key` is
  idempotent on its output; `link_id` returns only 11 ASCII id characters;
  `next_seed` yields a permutation per cycle; the queue never holds a seen
  duplicate or a disliked id.
- A/B differential parity: `parity/gen_cases.py` makes N = 200 seeded cases
  (malformed bytes, duplicate keys, BOM, 200-level nesting, lone surrogates,
  odd numbers, Unicode titles, queue scripts in all three modes). The C++
  `legacy_driver` and the Rust CLI each print JSON lines, and
  `parity/compare.py` compares them field by field. Exact rules, the
  "epsilon":
  - Durations are compared as IEEE-754 bit patterns: max abs error 0.
  - Shuffle order differs by design (two RNGs), so `next_seed` is compared as
    a multiset per cycle.
  - A random chain re-seed is compared by membership in its mix.
  - Legacy lone surrogates are canonicalised to U+FFFD.
  - Legacy non-ASCII `linkId` results must be empty in Rust (bug fix).
- Unicode table A/B: every code point's `toLower`, simple fold and `isSpace`
  from Qt against Rust, with Unicode-version drift counted and reported.

## 5. 4-stage benchmarking and PGO pipeline plan

Same workload and checksum in both drivers (`bench/`: about 390 KB of
documents plus a 200-mix queue script, 100 iterations, median of 5):

1. `legacy_baseline`: Qt `QJsonDocument` + QString (UTF-16), `-O3`.
2. `safe_rust`: serde_json owned DOM, UTF-8, borrowed renderer walk.
3. `soa_simd`: simd-json borrowed DOM (SIMD structural scan, zero-copy
   strings) plus pre-sized `Vec`s and `HashSet`s in the queue. This domain
   has no numeric arrays to lay out as Struct-of-Arrays, so the data-oriented
   step here is the SIMD tape and the zero-copy, allocation-light walk. That
   is stated plainly rather than forcing an SoA layout.
4. `pgo_lto`: `-Cprofile-generate` → bench workload → `llvm-profdata merge`
   → `-Cprofile-use`, `lto = "fat"`, `codegen-units = 1`.

## 6. Phased execution roadmap

1. Scaffold the crate, model, node, document and text modules, then the
   parsers. Benchmark `safe_rust`.
2. Queue + RNG, then the CLI parity/bench/unicode modes.
3. simd backend. Benchmark `soa_simd`.
4. Test crucible (≤ 5 iterations): cargo test, doc-tests, proptest, clippy
   `-D warnings`, branch coverage via `cargo llvm-cov`.
5. Parity (≤ 5 iterations) across 200 seeds plus the Unicode table.
6. PGO, re-verify tests and parity on the PGO binary, final census,
   infographic.

Open questions:
- Should the app adopt the Rust core (FFI via `cxx-qt`), and with it the
  ASCII-only `linkId` fix?
- Should `mergeGenres` treat `Straße` and `STRASSE` as one genre? Qt's simple
  folding says no; the port keeps that.
