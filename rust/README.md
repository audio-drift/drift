# Drift radio core in safe Rust

`drift-core` is a `#![forbid(unsafe_code)]` port of the I/O-free half of
`src/backend.cpp`: the yt-dlp and YouTube Music parsers, `songKey`, `isLink`,
`linkId`, `mergeGenres`, and the seed/queue state machine (`setSeeds`,
`nextSeed`, `addRadio`). The app itself still uses the C++. Nothing here is
wired into `drift.pro`.

- `drift-core/`: the crate plus a `drift-core` CLI (`parity`, `bench`, `unicode`).
- `parity/legacy/`: a driver that links the untouched `src/backend.cpp`
  (the same three modes).
- `parity/gen_cases.py`, `parity/compare.py`, `parity/measure.py`: seeded
  cases, the A/B comparator and its documented tolerances, and the benchmark
  runner.
- `parity/probe/`: the Qt 6 behaviour probes the port was built against.
- `migration/`: the blueprint, the telemetry ledger and `migration_infographic.html`.

Reproduce (Linux, Qt 6 dev packages, Rust ≥ 1.88):

```sh
cd rust/drift-core && cargo test && cargo clippy --all-targets && cd ..
mkdir -p build/legacy && (cd build/legacy && qmake6 ../../parity/legacy/legacy_driver.pro && make -j)
python3 parity/gen_cases.py cases build/cases 200 && python3 parity/gen_cases.py bench build/bench
cargo build --release --manifest-path drift-core/Cargo.toml
python3 parity/compare.py build/legacy/legacy_driver "drift-core/target/release/drift-core --simd" build/cases/*.json
python3 parity/measure.py 5 -- build/legacy/legacy_driver bench build/bench 100
python3 parity/measure.py 5 -- drift-core/target/release/drift-core bench build/bench 100 --simd
```

There is one intended behaviour change. `link_id` accepts only ASCII video
ids, whereas the C++ regex also lets `ſ` and the Kelvin sign through via
PCRE2's Unicode case folding. Case mapping follows Unicode 16. Qt 6.4's older
tables differ on 85 code points, all added in later Unicode versions;
`drift-core unicode` against `legacy_driver unicode` lists them.
