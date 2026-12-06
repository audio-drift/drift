# The legacy C++ radio core, built -O3 for the A/B parity harness and the baseline benchmark.
QT = core network
CONFIG += c++17 release console
CONFIG -= app_bundle
TARGET = legacy_driver
TEMPLATE = app
QMAKE_CXXFLAGS_RELEASE -= -O2
QMAKE_CXXFLAGS_RELEASE += -O3

INCLUDEPATH += ../../../src
HEADERS += ../../../src/backend.h ../../../src/mpv.h ../../../src/process.h
SOURCES += legacy_driver.cpp ../../../src/backend.cpp ../../../src/mpv.cpp
