# Drift in Rust

Drift is `drift-slint` on `drift-radio`, both on `drift-core`: the releases
ship it. It was ported from a Qt app, which is in the history before the
port replaced it.

- `drift-core/`: a `#![forbid(unsafe_code)]` port of the I/O-free half of the
  Qt app's backend: the yt-dlp and YouTube Music parsers, `song_key`,
  `is_link`, `link_id`, `merge_genres`, and the seed/queue state machine
  (`set_seeds`, `next_seed`, `add_radio`).
- `drift-radio/`: everything of Drift but the window, on drift-core: the
  engine (on a thread of its own, with YouTube Music, yt-dlp and mpv),
  settings, the JSON catalogs in `i18n/`, Omarchy's look, Discord Rich
  Presence and the updater.
- `drift-slint/`: Drift, the app the releases ship: the window in Slint,
  drawn on the CPU, with single instance and `drift://` links, MPRIS, and on
  Windows the tray, SMTC and hotkeys, on macOS Now Playing; what it cost
  against the Qt app is in its README (`measure.ps1` for Windows). The egui
  prototype it was weighed against is in the history (commit 431fe3f).
- `migration/`: the blueprint, the telemetry ledger and `migration_infographic.html`.

```sh
cd rust && cargo test --workspace && cargo clippy --workspace --all-targets
```

There is one intended behaviour change from the Qt app. `link_id` accepts
only ASCII video ids, whereas the C++ regex also let `ſ` and the Kelvin sign
through via PCRE2's Unicode case folding. Case mapping follows Unicode 16.
