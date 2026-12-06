# Drift radio core in safe Rust

`drift-core` is a `#![forbid(unsafe_code)]` port of the I/O-free half of
`src/backend.cpp`: the yt-dlp and YouTube Music parsers, `songKey`, `isLink`,
`linkId`, `mergeGenres`, and the seed/queue state machine (`setSeeds`,
`nextSeed`, `addRadio`).

The Windows build of Drift runs on it: `drift-ffi` wraps the parsers, the
text functions and `mergeGenres` in a C ABI, `drift_rust.pri` has qmake's
Makefile build it with `cargo build --release -p drift-ffi` and link the
static library, and `src/rustcore.cpp` implements those `Backend` statics on
it. On Linux and macOS it is opt-in (`qmake6 CONFIG+=drift_rust`). The queue
state machine is ported and tested here but the app still runs the C++ one.

- `drift-core/`: the crate plus a `drift-core` CLI (`parity`, `bench`, `unicode`).
- `drift-ffi/`: the C ABI (`include/drift_core.h`), unit-tested through its
  C signatures, and under Miri where simd-json allows.
- `drift-radio/`: the radio behind the two window prototypes: the engine
  thread on drift-core's queue, YouTube Music, yt-dlp and mpv.
- `drift-egui/`, `drift-slint/`: prototypes of the window in egui and in
  Slint, both drawn on the CPU, and what they cost in memory against the Qt
  one (their READMEs; `measure.ps1` for Windows).
- `drift_rust.pri`: the qmake side, included by `drift.pro` and
  `tests/drift_tests.pro`.
- `parity/legacy/`: a driver that links the untouched `src/backend.cpp`
  (the same three modes).
- `parity/gen_cases.py`, `parity/compare.py`, `parity/measure.py`: seeded
  cases, the A/B comparator and its documented tolerances, and the benchmark
  runner.
- `parity/probe/`: the Qt 6 behaviour probes the port was built against.
- `migration/`: the blueprint, the telemetry ledger and `migration_infographic.html`.

Reproduce (Linux, Qt 6 dev packages, Rust ≥ 1.88):

```sh
cd rust && cargo test --workspace && cargo clippy --workspace --all-targets
cargo +nightly miri test -p drift-ffi
mkdir -p build/legacy && (cd build/legacy && qmake6 ../../parity/legacy/legacy_driver.pro && make -j)
python3 parity/gen_cases.py cases build/cases 200 && python3 parity/gen_cases.py bench build/bench
cargo build --release -p drift-core
python3 parity/compare.py build/legacy/legacy_driver "target/release/drift-core --simd" build/cases/*.json
python3 parity/measure.py 5 -- build/legacy/legacy_driver bench build/bench 100
python3 parity/measure.py 5 -- target/release/drift-core bench build/bench 100 --simd
```

There is one intended behaviour change. `link_id` accepts only ASCII video
ids, whereas the C++ regex also lets `ſ` and the Kelvin sign through via
PCRE2's Unicode case folding. Case mapping follows Unicode 16. Qt 6.4's older
tables differ on 85 code points, all added in later Unicode versions;
`drift-core unicode` against `legacy_driver unicode` lists them.

The app's tests on the Rust core, on Linux, from the repository root:

```sh
mkdir -p build/rust-tests && cd build/rust-tests
qmake6 CONFIG+=drift_rust ../../tests/drift_tests.pro && make -j
QT_QPA_PLATFORM=offscreen ./drift_tests
```
