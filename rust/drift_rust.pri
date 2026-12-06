# Builds rust/drift-ffi with cargo and links it, so Backend's parsers, songKey,
# isLink, linkId and mergeGenres run on rust/drift-core (src/rustcore.cpp)
# instead of their C++ in backend.cpp. Included by drift.pro and
# tests/drift_tests.pro under CONFIG drift_rust: on by default on Windows,
# `qmake CONFIG+=drift_rust` elsewhere. Needs cargo on PATH (Rust >= 1.88).

DRIFT_RUST = $$PWD
DEFINES += DRIFT_RUST_CORE
INCLUDEPATH += $$DRIFT_RUST/drift-ffi/include
HEADERS += $$DRIFT_RUST/drift-ffi/include/drift_core.h
SOURCES += $$DRIFT_RUST/../src/rustcore.cpp

win32 {
    DRIFT_RUST_LIB = $$DRIFT_RUST/target/release/drift_ffi.lib
    # rustc --print native-static-libs for x86_64-pc-windows-msvc; Rust's std
    # takes the /MD CRT, the same as Qt's release build.
    DRIFT_RUST_SYSLIBS = -lkernel32 -lntdll -luserenv -lws2_32 -ldbghelp
} else {
    DRIFT_RUST_LIB = $$DRIFT_RUST/target/release/libdrift_ffi.a
    macx: DRIFT_RUST_SYSLIBS = -lc -lm -liconv
    else: DRIFT_RUST_SYSLIBS = -lpthread -ldl -lm -lutil -lrt
}

# A path relative to the build folder: nmake reads a drive letter's colon in a target as a separator.
DRIFT_RUST_TARGET = $$relative_path($$DRIFT_RUST_LIB, $$OUT_PWD)
drift_rust_lib.target = $$shell_path($$DRIFT_RUST_TARGET)
drift_rust_lib.commands = cargo build --release --locked -p drift-ffi \
    --manifest-path $$shell_quote($$shell_path($$DRIFT_RUST/Cargo.toml))
drift_rust_lib.depends = \
    $$DRIFT_RUST/Cargo.toml $$DRIFT_RUST/Cargo.lock \
    $$DRIFT_RUST/drift-core/Cargo.toml $$DRIFT_RUST/drift-ffi/Cargo.toml \
    $$files($$DRIFT_RUST/drift-core/src/*.rs, true) $$files($$DRIFT_RUST/drift-ffi/src/*.rs)
QMAKE_EXTRA_TARGETS += drift_rust_lib
PRE_TARGETDEPS += $$drift_rust_lib.target
LIBS += $$shell_quote($$shell_path($$DRIFT_RUST_TARGET)) $$DRIFT_RUST_SYSLIBS
