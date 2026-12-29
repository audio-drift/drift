# The release

`.github/workflows/windows.yml`, `windows/drift.iss`, `pkgbuild/`, `bin/deb`, `bin/build-macos`. `/prepare-release` makes the version's PR.

`.github/workflows/windows.yml` builds the app (`cargo build --release -p drift-slint`) into:
- `Drift-setup-x64.exe` (Inno Setup, `windows/drift.iss`, version from `pkgver`) and `Drift-windows-x64.zip`: `drift.exe` with the C runtime linked in (`+crt-static`), and the bundled `mpv.exe` and yt-dlp (the folder `yt-dlp`, from `yt-dlp_win.zip`). `drift.iss`'s `[InstallDelete]` removes the Qt app's DLLs and plugin folders when it updates over a Qt install, and the single `yt-dlp.exe` of Drift up to 0.9.4.
- the Arch package (`pkgbuild/PKGBUILD`, cargo in `build()`).
- `drift_<version>_amd64.deb`: built on `ubuntu-22.04` (a binary needs a glibc and OpenSSL at least as new as those it was built with, so it runs on Ubuntu 22.04+ and Debian 12+) and packed by `bin/deb`, which takes the library depends from `dpkg-shlibdeps` and adds `mpv` and what winit opens at run time; `yt-dlp` is only recommended. CI installs it with apt and starts it under Xvfb.
- `Drift-macos.dmg`: a universal `Drift.app`, built by `bin/build-macos aarch64-apple-darwin x86_64-apple-darwin` (`lipo` of the aarch64 and x86_64 builds, `macos/Info.plist` with its `${...}` placeholders filled by `sed`, `drift.icns`, ad-hoc signed, no bundled mpv/yt-dlp: those come from Homebrew).

It runs for a tag, and on master only when `Cargo.toml`, `Cargo.lock`, a `build.rs` or the packaging changes: that tries the packaging and saves the caches, which a tag can restore from master only. A merged version bump is such a change. Other code is compiled by `checks.yml` alone, so a mistake that only a release build shows turns up at the tag, before anything is published; to look earlier, start the workflow by hand.

Only master saves caches, in both workflows: GitHub keeps 10 GB for the repository and drops the oldest used.

Actions are pinned to a commit, and only the `release` job may write to the repository.

Each but the Arch package smoke-starts the binary for five seconds. Pushing a `v*` tag attaches all five to a release. The updater takes `Drift-setup-x64.exe` on Windows and `Drift-macos.dmg` on macOS by those exact names. Keep `pkgver` in `pkgbuild/PKGBUILD` and `version` in `rust/drift-slint/Cargo.toml` in step with the tag (the workflow checks both).
