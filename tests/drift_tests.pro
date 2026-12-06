QT += core gui network quick quickcontrols2 testlib
CONFIG += c++17 testcase
CONFIG -= app_bundle # macOS: bin/test runs ./drift_tests
TARGET = drift_tests
TEMPLATE = app

INCLUDEPATH += ../src

HEADERS += ../src/backend.h ../src/discord.h ../src/mpv.h ../src/process.h ../src/theme.h ../src/translator.h ../src/updater.h
SOURCES += drift_tests.cpp ../src/backend.cpp ../src/discord.cpp ../src/mpv.cpp ../src/theme.cpp ../src/translator.cpp ../src/updater.cpp

# MPRIS: media keys and Omarchy's bar. Windows gets its own media controls separately.
linux {
    QT += dbus
    HEADERS += ../src/mpris.h
    SOURCES += ../src/mpris.cpp
}

# The same tests on rust/drift-core: on by default on Windows, as in drift.pro.
win32: CONFIG += drift_rust
drift_rust: include(../rust/drift_rust.pri)
