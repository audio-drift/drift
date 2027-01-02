# Settings, languages and themes

`settings.rs`, `i18n.rs`, `theme.rs`, `watch.rs`, `themes.rs` and `backdrop.rs` in `drift-radio`.

## Settings

`settings.rs`: the settings, keyed as `QSettings` named them; a `settings.json` that can't be parsed or read is treated as `likes.json` is (`settings.json.broken`, or nothing saved); the first run imports the Qt app's (the INI file, the registry, or the `com.drift.drift` defaults domain).

## Languages

`i18n.rs`: flat JSON catalogs in `drift-radio/i18n/<omarchy-lang>.json` (English source text → translation; plural strings map to CLDR-category objects), embedded by `build.rs`. `main.slint` translates through its `Tr` global (`Tr.tr("…")`, `Tr.arg("… %1", value)`), not Slint's `@tr`, and Rust through `I18n::tr` and `trn` (counted strings, `%n`). A string with no translation shows as its English source, so `en.json` holds only the plural forms: add every new string to the other catalogs (`ru.json`), and a counted one to `en.json` too (`every_string_is_in_every_catalog` fails otherwise). The language is Omarchy's (`~/.config/omarchy/language`) on Linux and the system's on Windows and macOS.

## The system's look

`theme.rs` and `watch.rs`: the system's look, which a theme's `auto` takes: the accent (Omarchy's from `~/.local/state/omarchy/current` on Linux, DWM's `AccentColor` on Windows, `AppleAccentColor` on macOS) and Hyprland's window rounding (`default_radius` elsewhere, 8 px), followed live (inotify), as is the language. In the terminal (`--tui`) only the language is followed: the colours are the terminal's.

## Themes and the background

`themes.rs`: themes are CSS files: the built-ins in `drift-radio/themes/*.css` (embedded) and the user's in `themes/` beside the settings (one with a built-in's name replaces it), followed live on Linux and re-read when Settings (T key) opens elsewhere. Only custom properties (`--background`, `--surface`, `--control`, `--control-hover`, `--text`, `--text-muted`, `--text-faint`, `--input`, `--selection`, `--selection-text`, `--border`, `--track`, `--progress`, `--like`, `--accent`, `--accent-text`, `--error`, `--radius`, `--background-image`, `--background-blur`, `--background-dim`, and for the lyrics `--lyrics-current`, `--lyrics-past`, `--lyrics-next`, `--lyrics-size`, `--lyrics-weight`, `--lyrics-gap`, `--lyrics-align`) and `color-scheme` are read; the rest falls back to `Palette::dark()` or `light()`, and the text shades, the search field, the selection, the borders, the bars and the heart left out (or `auto`) come from `--text` and the accent. The lyrics' ones (`LyricsStyle`) left out are each look's own, so `Theme` in `main.slint` has a value for "not set" (0, `-1px`, `LyricsAlign.auto`). The search field is `SearchField` in `main.slint`, not std-widgets' `LineEdit`, whose colours only the style sets. The `theme` setting names the theme; `background` (`theme`, `none`, `cover`, `image`), `background/image`, `background/blur` and `background/dim` override its background. `backdrop.rs` shrinks (≤1920, ≤960 blurred) and blurs the picture or the cover on a thread; `app.rs` drops a result that a later change outdated (`backdrop_generation`) and the picture with the window. The file dialog is `rfd` (the XDG portal through libdbus opened at run time, or zenity; no GTK).
