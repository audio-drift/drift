# Drift

![Drift playing radio from a playlist](screenshot.png)

Endless YouTube Music radio from one of your playlists. Paste a playlist link
and Drift takes each song from it in turn, plays it, then plays a few tracks
from YouTube Music's radio for that song, and keeps going forever. Playlist
songs come back after every pass; nothing else repeats.

Or type a song name instead of a link: Drift searches YouTube Music, and the
song you pick starts an endless radio of similar songs that keeps moving from
one related mix to the next. A link to a single song starts the same radio from it.

Or, on Home (G), pick one of YouTube Music's moods or genres, such as Chill,
Workout or Rock: songs from a few of its curated playlists take turns, each
followed by a couple of tracks from its radio, so the stream stays in the mood.
The list joins the catalog for where you are with the US one, and
adds genres YouTube Music doesn't list, such as phonk, shoegaze and city pop.
A search finds playlists as well as songs: under Playlists (← → switch), pick
one and its songs lead the radio, or play "Radio from all of them" for the
three that match best, which makes any word, such as soundcloud or 90s
eurodance, a genre of its own.

Press H (or the heart) to like the track playing. Liked songs are listed under
Liked (F): pick one for endless radio like it, take one off with its cross, or
play "Radio from all of them", where they take turns as a playlist's songs do. They stay on
your computer, in `likes.json` beside the settings (`~/.config/drift`,
`%APPDATA%\drift` on Windows, `~/Library/Application Support/drift` on macOS).

The window has eight layouts, picked under Layout in Settings (T): Classic, the
default, with the track and its controls on top and tabs under them;
Spotify-like, with a menu on the left and the player along the bottom; three
that show the track alone over the background picture; Terminal, all in text;
Palette, one field for everything; and Glass, with panels of frosted glass over the
track's cover. All do the same, and the keys are the same, but
in Palette, where letters are typed into the field.

- Quiet: the track's name, its artist and a thin line of progress. The buttons and
  the search field come while the mouse is in the window.
- Poster: the name in letters as large as fit, which fill as the track plays. A
  click on a letter goes to that part of the track.
- One line: a question. A click on it, or `/`, offers the liked songs played most;
  type to narrow them down, with moods and genres among them, or to search YouTube
  Music. The arrows pick, Enter plays.

- Terminal: the track in one frame, with a cover of a few large pixels, and the page
  in another as a list of rows, in the system's monospace font. J and K go through
  the rows and Enter plays or opens one, so the mouse is not needed. Up next says at
  what time each song starts, and Home how often each liked song played. The search
  is the window's last line.
- Palette: a field, and under it a list of what to play, open and do. Type to find
  your own songs, moods, commands and settings at once, and Enter searches YouTube
  Music for the rest. The arrows pick, Enter takes, Tab opens what else can be done
  with a song, and Esc goes a step back, from the first list to the mini player.
  With nothing typed, Space pauses and ← → seek. In the list of themes each is shown
  as you come to it.
- Glass: the menu, the search field and the player float over the cover of the track
  playing, blurred, and take its colours. The dots in the player have the rest: the
  volume where there is no room for it, the link, "never play again". In a narrow
  window the menu is a row of icons under the player. Under Background in Settings
  another picture or none can be behind it.

In Quiet, Poster and One line the track's buttons and the volume are along the bottom, the button
in the corner opens the menu, and Esc goes to Up next and back. A theme's picture or
the track's cover as the background suits them.

In the Spotify-like layout the menu on the left has Home, Up next, Liked and, at the bottom, Settings; the
search's results and an artist join them while they are open. In a narrow window
it is icons alone, which say their names under the mouse. The player stays along the bottom whatever page is open, and a click on its cover
opens Up next. The field on top searches or takes a link, and "Play my playlist"
on Home starts the last playlist again. Its Liked page has hearts for the crosses,
and "Play all" for the radio from all of them.

An artist's name, under the track playing and in Liked, opens the artist, each
of several their own (A opens the first): their most played songs, albums and
singles, and similar artists. "Play" is a radio of mostly their own songs, a
release plays its songs in order and then radio like them, and a song starts
endless radio like it. A search finds artists too, under Artists.

The heart on an artist's card likes the artist: they come first under Liked,
and a click opens their card again. They are kept in `artists.json`, beside
`likes.json`, and change nothing in what the radio picks.

Drift opens on Home, with up to eight liked songs, those played most first: a
click starts endless radio like one, and "Play all" is the radio from all of
them. A liked song counts as played once half of it, or four minutes, has been
heard, and repeating it (R) adds nothing more. The counts stay on your computer
with the likes and are sent nowhere.

Lyrics (W) has the words of the track playing, as YouTube Music has them. Where
they come with times, the line being sung stands out and stays in the middle, and
a click on a line plays from there. Not every track has lyrics. They are asked for
only while the page is open, and are not saved.

Settings has six looks for them: List, Focus (the line and its neighbours alone),
With the cover, Poster (one line in large letters over the cover), Calm (small
ones) and Wall (all in large letters). Lyrics without times stay a list in Focus
and Poster, as there is no telling which line is sung. Poster fits its letters to
the window, whatever the theme's size and gap, and is a list in a very low one.

Up next can be shaped without stopping the music: with the mouse over a song,
the arrow plays it next, the heart likes it and the cross takes it out this
time. For eight seconds after a song is taken out, or after X, a bar offers to
undo that (Z).

Audio plays through `mpv` with video off and a small buffer, and `yt-dlp`
reads the playlist, so the whole thing stays around 200 MB.

## Shortcuts

| Key | Action |
| --- | --- |
| Space | Play or pause |
| N P | Next or previous track |
| X | Never play this track again |
| Z | Undo a removal from Up next or "never play again", while the bar offers it |
| H | Like this track, or take the like back |
| C | Copy a link to this track, for a friend with or without Drift |
| F | Liked songs and their radio |
| A | This track's artist, or back to Up next |
| W | This track's lyrics, or back to Up next |
| ← → | Seek 10 seconds |
| ↑ ↓ | Volume |
| L | Level the loudness of tracks, off by default |
| Enter | Search, or play the picked song |
| J K | Next or previous row, in the Terminal layout and in the terminal |
| Tab | What else to do with the song, in the Palette layout |
| / or Ctrl+F | Search or change playlist (Ctrl+L too) |
| G | Home: your most played, moods and genres |
| Esc | Close the artist or the search results, go to Up next, leave the field |
| D | Show the track in Discord, on by default |
| S | Sign in to YouTube through a browser, for Premium quality; again for the next browser, then off |
| B | Report a bug |
| T | Settings: themes, the background and more |
| I | Mini player and back |
| ? | Show shortcuts |
| Q | Quit |

The terminal (`drift --tui`) has all of these but T, I, B and Tab.

## Themes and background

T (or the gear) opens Settings, which also has the switches for
loudness and Discord and the YouTube account. Drift comes with eight themes: its
own dark one, Light, OLED, Nord, Catppuccin Mocha, Gruvbox, Tokyo Night and Rosé
Pine. Under them, the window's background: the theme's
own, none, the cover of the track playing, or a picture from disk (Picture…,
or drop one onto the window on Windows and macOS), with sliders for its blur
and for how much the background colour dims it.

A theme is a CSS file. "Open the themes folder" opens `~/.config/drift/themes`
(`%APPDATA%\drift\themes` on Windows, `~/Library/Application Support/drift/themes`
on macOS) with an example in it; each `.css` there is a theme, named by its
first comment, and one named like a built-in (`nord.css`) replaces it. Drift
reads the custom properties and `color-scheme`; what a theme leaves out comes
from the dark theme, or the light one with `color-scheme: light`:

```css
/* Sunset */
:root {
  color-scheme: dark;
  --background: #101418;
  --surface: rgba(20, 10, 30, 0.6);   /* the cover's place, panels, the pick in a list */
  --control: #26303a;                 /* buttons */
  --control-hover: #313d49;
  --text: #e8eef4;
  --accent: #ff8a3d;                  /* auto: Omarchy's on Linux, the system's on Windows and macOS */
  --accent-text: auto;                /* text on the accent: black or white, whichever reads */
  --error: #ff6b6b;
  --radius: 12px;                     /* auto: Hyprland's rounding, 8px elsewhere */
  --background-image: url("~/Pictures/sea.jpg");   /* none, cover, or url(); relative to the theme */
  --background-blur: 24px;
  --background-dim: 60%;
  --lyrics-current: #ffffff;          /* the line being sung */
  --lyrics-past: #6b6b6b;             /* the lines before it */
  --lyrics-next: #a0a0a0;             /* the lines after it */
  --lyrics-size: 24px;
  --lyrics-weight: 700;               /* the line being sung */
  --lyrics-gap: 12px;                 /* between the lines */
  --lyrics-align: left;               /* or center */
}
```

On Linux a theme changes in the window as soon as its file is saved; on Windows
and macOS when Settings opens, or with Reload.

## Mini player

Press I (or the button beside the gear, at the player's right end in the
Spotify-like layout) and a small window takes the
place of Drift's: the track with its cover, the heart, pause, next and the progress bar.
I, Esc or its last button brings the full window back as it was. The playback
keys work in both. Drag the mini player by anything that isn't a button or the
bar. It stays above other windows and remembers its place, and Drift always
launches in the full window.

On Omarchy, Wayland lets no app keep itself above others or choose its place, so
Hyprland has to do both. This rule is for versions with the Lua config, and
hasn't been tried yet:

```lua
hl.window_rule({
    name = "drift-mini",
    match = { title = "^Drift mini$" },
    float = true,
    pin = true,
    size = { 360, 100 },
    move = { "monitor_w - 384", "monitor_h - 124" },
})
```

## In the background

Close the window while music plays and Drift keeps playing with its window
and interface unloaded; launch it again to bring the window back, on the page it
was closed on. Q quits. Closing the window with nothing playing quits too. The
next launch starts playing the track Drift quit on, from the same second, and
its radio after it.

On Linux Drift is an MPRIS player, so the keyboard's media keys, `playerctl`,
and Omarchy's media bar widget play, pause, and skip without switching to it.
On Windows the media keys and the media flyout do the same, and on macOS the
media keys and Control Center's Now Playing. On Windows a tray icon brings
back a closed window, pauses, skips and quits, and Alt+X (play or pause),
Alt+C (next) and Alt+V / Alt+B (volume down / up) work from any app, games
included. On macOS closing the window minimizes it to the Dock instead, where a
click brings it back.

## In the terminal

On Linux and macOS Drift also runs in a terminal, without its window:

```sh
drift --tui
/Applications/Drift.app/Contents/MacOS/Drift --tui   # on macOS, where it is inside the app
```

It needs no display, so it works over SSH and on a bare console too; the sound
comes from the computer Drift runs on. The colours are the terminal's own.

The settings, the likes and the place in the track are the window's. Drift opens on
Up next if something plays, and on Home otherwise. The pages and the keys are those
of the Terminal layout: J and K go through the rows, Enter plays or opens one,
`/` takes a search or a link, and `?` lists the keys. C asks the terminal to copy
the link to the track and shows it as well, as some terminals don't take it. There
are no covers, themes, Settings, mini player, bug reports or news of updates, and
what the window does with the mouse alone, such as taking a song out of Up next, is
left to it.

Q, Ctrl+C or closing the terminal ends Drift: unlike the window, it doesn't play on
once closed. The next launch, in the window or in the terminal, goes on from the
same second.

Only one Drift runs at a time. If there is one already, `drift --tui` says so and
ends, and a link given to it plays in the one running. A Drift link opened while
Drift is in the terminal plays there.

After `--tui` there can be a link to a song or a playlist on YouTube or YouTube
Music, which then plays instead of the last track, `--demo` for made-up tracks, or
`--play <file or URL>` for one thing outside the radio. Put the link in quotes, as
shells have their own use for `?` and `&`:

```sh
drift --tui "https://music.youtube.com/playlist?list=..."
```

## Premium quality

Without an account YouTube streams music at about 130–160 kbps (Opus). With
YouTube Premium (or YouTube Music Premium) it streams 256 kbps, and Drift gets
it by borrowing your sign-in from a browser: press S and `yt-dlp` reads that
browser's YouTube cookies for every track. Each press moves on to the next
browser Drift finds (Firefox, Chrome, Chromium, Brave, Edge, Opera, Vivaldi,
Whale, Safari), and after the last turns it off. Sign in to YouTube in that
browser first; the codec and bitrate of the track playing show beside the
volume, so you can see it worked. Signed in, private playlists and Liked music
(`https://music.youtube.com/playlist?list=LM`) load too.

If the sign-in doesn't work, Drift plays on without it until the next launch, and
`drift.log` says why. On Windows, Chrome and Edge lock their cookies away from other
apps, so use Firefox there. On Linux, Chromium-based browsers keep the key to
their cookies in the keyring, which `yt-dlp` reaches with `python-secretstorage`.

## Discord

While a track plays, Drift shows it in your Discord status with its cover and
a progress bar, and two buttons: "Listen in Drift", which opens the same track
in a friend's Drift, and "Listen on YouTube Music". Pausing clears it, and D
turns it off. It talks to the Discord app on the same computer, and to clients
that stand in for it, such as Yapfast with its game activity sharing on.

## Build

Drift is written in Rust (`rust/drift-slint`, its window in Slint). With
Rust 1.95 or later:

```sh
cd rust && cargo run --release -p drift-slint   # rust/target/release/drift
bin/install    # makepkg -fsi, adds Drift to the app launcher
```

Needs `mpv` and `yt-dlp`. The playlist must be public or unlisted, unless
you're signed in (S). Drift started as a Qt app; it is in the history before
the Rust port replaced it.

## Debian, Ubuntu

The `Release` workflow builds `drift_<version>_amd64.deb` for Ubuntu 22.04
and later, Debian 12 and later and the distributions built on them (Mint 21,
Pop!_OS 22.04, ...):

```sh
sudo apt install ./drift_*_amd64.deb
```

apt brings `mpv` along, and `yt-dlp` too, but the distributions' `yt-dlp`
often falls behind YouTube; if tracks don't start, install the current one
(`pipx install yt-dlp`, or its release binary in `~/.local/bin`), which Drift
takes from `PATH`. `bin/deb` packs the `drift` built in `rust/target/release`
into a `.deb`.

## macOS

The `Release` workflow builds
`Drift-macos.dmg` for Intel and Apple silicon; drag Drift to Applications and
install the two programs it drives:

```sh
brew install mpv yt-dlp
```

The app isn't notarized, so the first launch of a downloaded copy has to be
allowed in System Settings → Privacy & Security → Open Anyway (or
`xattr -dr com.apple.quarantine /Applications/Drift.app`). After that Drift
updates itself from new releases. It follows the macOS language.

To build by hand, `bin/build-macos` builds the same `Drift.app` into `dist/`,
for this Mac's architecture only.

## Windows

The `Release` GitHub Actions workflow builds `Drift-setup-x64.exe`, an
installer that needs no admin rights and adds Drift to the Start menu, and
`Drift-windows-x64.zip`, the same files to unzip anywhere. Both bundle
`mpv.exe` and yt-dlp (the folder `yt-dlp`) beside `drift.exe`. Run it from the Actions tab,
or push a `v*` tag to attach both to a release. Drift follows the Windows
display language. The installer script is `windows/drift.iss`.
The same tag also gets the Arch package (`drift-<version>-x86_64.pkg.tar.zst`)
and the `.deb` (`drift_<version>_amd64.deb`);
keep `pkgver` in `pkgbuild/PKGBUILD` and the version in
`rust/drift-slint/Cargo.toml` in step with the tag.

To build by hand: `cargo build --release -p drift-slint` in `rust/` (MSVC
toolchain), and put `mpv.exe` and `yt-dlp.exe` beside `drift.exe` (or on
`PATH`). yt-dlp starts several times faster from the folder its
`yt-dlp_win.zip` unpacks to, put there as `yt-dlp`, and Drift keeps that
one up to date; `bin\build-windows.ps1` does all of it.

An installed Drift checks GitHub for a new release at launch and every six hours,
downloads the installer, and offers "Restart and update"; the zip and the
packages only point to the new release's page.
