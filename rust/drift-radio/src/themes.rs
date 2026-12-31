//! Drift's themes: CSS files that set its colours, its rounding and the
//! window's background. A theme is read for its custom properties alone
//! (`--background: #1e1e2e;`, inside `:root { }` or anywhere), plus
//! `color-scheme: light`, which makes the light theme the base for what the
//! file leaves out; comments are skipped, and anything Drift doesn't know
//! or can't read falls back to the base. The themes Drift comes with are
//! `drift-radio/themes/*.css`; the user's own go in the `themes` folder
//! beside the settings, and one named like a built-in replaces it.
//!
//! ```css
//! /* Nord */
//! :root {
//!   color-scheme: dark;
//!   --background: #2e3440;      /* the window */
//!   --surface: #3b4252;         /* the cover's place, the shortcuts, the pick in a list */
//!   --control: #434c5e;         /* buttons */
//!   --control-hover: #4c566a;
//!   --text: #eceff4;
//!   --text-muted: auto;         /* the artist, headings, hints; auto: --text at 65% */
//!   --text-faint: auto;         /* lengths, the status, the bitrate; auto: --text at 50% */
//!   --input: auto;              /* the search field; auto: --text at 6% */
//!   --selection: auto;          /* selected text in it; auto: the accent */
//!   --selection-text: auto;     /* auto: --accent-text */
//!   --border: auto;             /* the search field's border, lines; auto: --text at 8% */
//!   --track: auto;              /* the bars' empty part; auto: --text at 12% */
//!   --progress: auto;           /* the seek bar's, the volume's and the sliders' filled part */
//!   --like: auto;               /* the heart of a liked track; auto: the accent */
//!   --accent: #88c0d0;          /* or auto: the system's accent */
//!   --accent-text: auto;        /* text on the accent; auto picks black or white */
//!   --error: #bf616a;
//!   --radius: 8px;              /* or auto */
//!   --background-image: none;   /* none, cover (the track's), or url("~/Pictures/sea.jpg") */
//!   --background-blur: 24px;
//!   --background-dim: 60%;      /* how much of the background colour covers the picture */
//!   --lyrics-current: auto;     /* the line being sung; auto: --text, on the wall the accent */
//!   --lyrics-past: auto;        /* the lines before it; auto: --text-faint */
//!   --lyrics-next: auto;        /* the lines after it; auto: --text-muted */
//!   --lyrics-size: auto;        /* the lines' letters, 10px to 64px; auto: each look's own */
//!   --lyrics-weight: auto;      /* the line being sung, 100 to 900 */
//!   --lyrics-gap: auto;         /* between the lines, up to 64px */
//!   --lyrics-align: auto;       /* left or center; auto: each look's own */
//! }
//! ```

use std::path::{Path, PathBuf};

/// A colour, RGBA.
pub type Rgba = [u8; 4];

/// The theme everything starts with, and what a missing theme falls back to.
pub const DEFAULT: &str = "drift";

/// Themes larger than this aren't read; nobody writes a colour scheme this long.
const MAX_SIZE: u64 = 64 * 1024;
/// At most this many of the user's themes are listed.
const MAX_USER_THEMES: usize = 200;

/// The themes Drift comes with, in the order the window lists them.
const BUILT_IN: &[(&str, &str)] = &[
    ("drift", include_str!("../themes/drift.css")),
    ("light", include_str!("../themes/light.css")),
    ("oled", include_str!("../themes/oled.css")),
    ("nord", include_str!("../themes/nord.css")),
    ("catppuccin-mocha", include_str!("../themes/catppuccin-mocha.css")),
    ("gruvbox", include_str!("../themes/gruvbox.css")),
    ("tokyo-night", include_str!("../themes/tokyo-night.css")),
    ("rose-pine", include_str!("../themes/rose-pine.css")),
];

/// What a new themes folder starts with, to copy and change.
const EXAMPLE: &str = r#"/* My theme */
/* A Drift theme: change the colours, save, and pick "My theme" in Appearance (T).
   Each file in this folder is a theme, named by its first comment; a file named
   like one of Drift's own (nord.css, light.css...) replaces it. What a theme
   leaves out comes from Drift's dark theme, or its light one with
   "color-scheme: light". Colours: #rgb, #rrggbb, #rrggbbaa, rgb(), rgba(). */
:root {
  color-scheme: dark;
  --background: #101418;
  --surface: #1b2128;
  --control: #26303a;
  --control-hover: #313d49;
  --text: #e8eef4;
  --text-muted: auto;         /* the artist, headings, hints; auto: --text at 65% */
  --text-faint: auto;         /* lengths, the status, the bitrate; auto: --text at 50% */
  --input: auto;              /* the search field's background; auto: --text at 6% */
  --selection: auto;          /* selected text in the search field; auto: the accent */
  --selection-text: auto;     /* auto: --accent-text */
  --border: auto;             /* the search field's border, lines; auto: --text at 8% */
  --track: auto;              /* the bars' empty part; auto: --text at 12% */
  --progress: auto;           /* the bars' filled part; auto: the accent, the volume's --text */
  --like: auto;               /* the heart of a liked track; auto: the accent */
  --accent: #4fc3f7;          /* or auto: the system's accent */
  --accent-text: auto;        /* text on accent buttons; auto picks black or white */
  --error: #ff6b6b;
  --radius: 8px;              /* corners; auto follows Hyprland, 8px elsewhere */
  --background-image: none;   /* none, cover (the track's cover), or url("~/Pictures/sea.jpg") */
  --background-blur: 24px;
  --background-dim: 60%;      /* how much of the background colour lies over the picture */
  --lyrics-current: auto;     /* the line being sung; auto: --text, on the wall the accent */
  --lyrics-past: auto;        /* the lines before it; auto: --text-faint */
  --lyrics-next: auto;        /* the lines after it; auto: --text-muted */
  --lyrics-size: auto;        /* the lines' letters, like 24px; auto: each look's own */
  --lyrics-weight: auto;      /* the line being sung, 100 to 900 */
  --lyrics-gap: auto;         /* between the lines, like 12px */
  --lyrics-align: auto;       /* left or center; auto: each look's own */
}
"#;

/// What lies under the window's controls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// The background colour alone.
    None,
    /// The cover of the track playing.
    Cover,
    /// A picture on disk.
    Image(PathBuf),
}

/// How the lyrics look, where a theme says so; `None`: as each look has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LyricsStyle {
    /// The line being sung, those before it and those after it.
    pub current: Option<Rgba>,
    pub past: Option<Rgba>,
    pub next: Option<Rgba>,
    /// The letters' size in pixels, [`LYRICS_SIZES`].
    pub size: Option<u32>,
    /// The weight of the line being sung.
    pub weight: Option<u32>,
    /// The pixels between two lines.
    pub gap: Option<u32>,
    pub centered: Option<bool>,
}

/// Smaller letters can't be read, and larger ones don't fit the narrowest window.
const LYRICS_SIZES: (u32, u32) = (10, 64);

/// A theme's colours and background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    /// A light theme: the search field and lists are drawn light.
    pub light: bool,
    pub background: Rgba,
    pub surface: Rgba,
    pub control: Rgba,
    pub control_hover: Rgba,
    pub text: Rgba,
    /// Secondary text; `None`: the text, faded.
    pub text_muted: Option<Rgba>,
    /// The faintest text; `None`: the text, faded more.
    pub text_faint: Option<Rgba>,
    /// The search field's background; `None`: a shade of the text.
    pub input: Option<Rgba>,
    /// Selected text's background; `None`: the accent.
    pub selection: Option<Rgba>,
    /// Selected text; `None`: the text on the accent.
    pub selection_text: Option<Rgba>,
    /// The search field's border and the lines; `None`: a shade of the text.
    pub border: Option<Rgba>,
    /// The bars' empty part; `None`: a shade of the text.
    pub track: Option<Rgba>,
    /// The bars' filled part; `None`: the accent, and the text for the volume.
    pub progress: Option<Rgba>,
    /// A liked track's heart; `None`: the accent.
    pub like: Option<Rgba>,
    /// `None`: the system's accent.
    pub accent: Option<Rgba>,
    /// `None`: black or white, whichever reads on the accent.
    pub accent_text: Option<Rgba>,
    pub error: Rgba,
    /// `None`: the system's (Hyprland's) rounding.
    pub radius: Option<u32>,
    pub backdrop: Backdrop,
    /// The background picture's blur, in pixels of the window.
    pub blur: u32,
    /// How much of the background colour lies over the picture, in percent.
    pub dim: u32,
    pub lyrics: LyricsStyle,
}

impl Palette {
    /// Drift's dark look.
    pub fn dark() -> Self {
        Self {
            light: false,
            background: rgb(0x0e0e10),
            surface: rgb(0x1c1c20),
            control: rgb(0x2c2c31),
            control_hover: rgb(0x38383e),
            text: rgb(0xffffff),
            text_muted: None,
            text_faint: None,
            input: None,
            selection: None,
            selection_text: None,
            border: None,
            track: None,
            progress: None,
            like: None,
            accent: None,
            accent_text: None,
            error: rgb(0xff6b6b),
            radius: None,
            backdrop: Backdrop::None,
            blur: 24,
            dim: 60,
            lyrics: LyricsStyle::default(),
        }
    }

    /// Drift's light look.
    pub fn light() -> Self {
        Self {
            light: true,
            background: rgb(0xf4f4f6),
            surface: rgb(0xffffff),
            control: rgb(0xe4e4e9),
            control_hover: rgb(0xd8d8de),
            text: rgb(0x1a1a1e),
            error: rgb(0xd32f2f),
            dim: 45,
            ..Self::dark()
        }
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::dark()
    }
}

const fn rgb(value: u32) -> Rgba {
    [(value >> 16) as u8, (value >> 8) as u8, value as u8, 0xff]
}

/// A theme on the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    /// Its file's name without `.css`; what the `theme` setting keeps.
    pub id: String,
    /// Its first comment, or its id.
    pub name: String,
    pub palette: Palette,
    /// The user's file; `None` for one Drift comes with.
    pub path: Option<PathBuf>,
}

/// `themes` beside the settings.
pub fn themes_dir() -> Option<PathBuf> {
    crate::settings::config_dir().map(|dir| dir.join("themes"))
}

/// Makes the themes folder, with an example theme in it if it has none.
pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let any = std::fs::read_dir(dir)?.filter_map(Result::ok).any(|e| is_css(&e.path()));
    if !any {
        std::fs::write(dir.join("my-theme.css"), EXAMPLE)?;
    }
    Ok(())
}

fn is_css(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("css")) && path.is_file()
}

/// The paths a watcher follows for live changes: the folder and each theme in it.
pub fn watched_paths(dir: &Path) -> Vec<PathBuf> {
    let mut paths = vec![dir.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(dir) {
        paths.extend(entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| is_css(p)).take(MAX_USER_THEMES));
    }
    paths.retain(|p| p.exists());
    paths
}

/// Drift's themes, then the user's from `dir`, sorted by name; a user's
/// theme with a built-in's id takes its place.
pub fn list(dir: Option<&Path>) -> Vec<Theme> {
    let mut themes: Vec<Theme> = BUILT_IN
        .iter()
        .map(|(id, css)| Theme { id: (*id).to_owned(), name: name_of(css, id), palette: parse(css, None), path: None })
        .collect();
    let Some(entries) = dir.and_then(|dir| std::fs::read_dir(dir).ok()) else { return themes };
    let mut files: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| is_css(p)).collect();
    files.sort();
    let mut own = Vec::new();
    for path in files.into_iter().take(MAX_USER_THEMES) {
        let Some(theme) = read(&path) else { continue };
        match themes.iter_mut().find(|t| t.id == theme.id) {
            Some(built_in) => *built_in = theme,
            None => own.push(theme),
        }
    }
    own.sort_by_key(|t| t.name.to_lowercase());
    themes.extend(own);
    themes
}

/// A theme from its file.
pub fn read(path: &Path) -> Option<Theme> {
    if std::fs::metadata(path).ok()?.len() > MAX_SIZE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let css = String::from_utf8_lossy(&bytes);
    let css = css.strip_prefix('\u{feff}').unwrap_or(&css);
    let id = path.file_stem()?.to_string_lossy().into_owned();
    Some(Theme { name: name_of(css, &id), palette: parse(css, path.parent()), id, path: Some(path.to_owned()) })
}

/// The theme with this id, or Drift's own.
pub fn find<'a>(themes: &'a [Theme], id: &str) -> Option<&'a Theme> {
    themes.iter().find(|t| t.id == id).or_else(|| themes.iter().find(|t| t.id == DEFAULT))
}

/// The text of the first comment, if it is short and on one line; else `id`.
fn name_of(css: &str, id: &str) -> String {
    let first = css.trim_start();
    first
        .strip_prefix("/*")
        .and_then(|rest| rest.split_once("*/"))
        .map(|(comment, _)| comment.trim())
        .filter(|name| !name.is_empty() && !name.contains('\n') && name.chars().count() <= 40)
        .unwrap_or(id)
        .to_owned()
}

/// `css` without its comments.
fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        out.push(' ');
        rest = rest[start + 2..].split_once("*/").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

/// The declarations of a style sheet, `(name, value)`, names lowercase, in order.
fn declarations(css: &str) -> Vec<(String, String)> {
    strip_comments(css)
        .split(['{', '}', ';'])
        .filter_map(|part| {
            let (name, value) = part.split_once(':')?;
            // A selector before a brace is cut off by the split; what's left of a `:root` is no name.
            let name = name.trim().rsplit(char::is_whitespace).next()?.to_ascii_lowercase();
            let value = value.trim().trim_end_matches("!important").trim();
            (!name.is_empty() && !value.is_empty()).then(|| (name, value.to_owned()))
        })
        .collect()
}

/// A theme's palette; `dir` is its folder, which a relative `url()` starts from.
pub fn parse(css: &str, dir: Option<&Path>) -> Palette {
    let declarations = declarations(css);
    let light = declarations
        .iter()
        .rev()
        .find(|(name, _)| name == "color-scheme")
        .is_some_and(|(_, value)| value.split_whitespace().next().is_some_and(|v| v.eq_ignore_ascii_case("light")));
    let mut palette = if light { Palette::light() } else { Palette::dark() };
    for (name, value) in &declarations {
        let Some(property) = name.strip_prefix("--") else { continue };
        let color = || parse_color(value);
        let auto = value.eq_ignore_ascii_case("auto");
        match property {
            "background" | "background-color" => set(&mut palette.background, color()),
            "surface" | "card" => set(&mut palette.surface, color()),
            "control" => set(&mut palette.control, color()),
            "control-hover" => set(&mut palette.control_hover, color()),
            "text" | "foreground" => set(&mut palette.text, color()),
            "text-muted" | "text-secondary" => set_or_auto(&mut palette.text_muted, auto, color()),
            "text-faint" | "text-tertiary" => set_or_auto(&mut palette.text_faint, auto, color()),
            "input" | "input-background" => set_or_auto(&mut palette.input, auto, color()),
            "selection" | "selection-background" => set_or_auto(&mut palette.selection, auto, color()),
            "selection-text" | "selection-foreground" => set_or_auto(&mut palette.selection_text, auto, color()),
            "border" | "line" => set_or_auto(&mut palette.border, auto, color()),
            "track" => set_or_auto(&mut palette.track, auto, color()),
            "progress" => set_or_auto(&mut palette.progress, auto, color()),
            "like" | "heart" => set_or_auto(&mut palette.like, auto, color()),
            "error" => set(&mut palette.error, color()),
            "accent" => set_or_auto(&mut palette.accent, auto, color()),
            "accent-text" | "accent-foreground" => set_or_auto(&mut palette.accent_text, auto, color()),
            "radius" => set_or_auto(&mut palette.radius, auto, parse_length(value).map(|r| r.min(64))),
            "background-image" => set(&mut palette.backdrop, parse_backdrop(value, dir)),
            "background-blur" => set(&mut palette.blur, parse_length(value).map(|b| b.min(100))),
            "background-dim" => set(&mut palette.dim, parse_fraction(value)),
            "lyrics-current" => set_or_auto(&mut palette.lyrics.current, auto, color()),
            "lyrics-past" => set_or_auto(&mut palette.lyrics.past, auto, color()),
            "lyrics-next" => set_or_auto(&mut palette.lyrics.next, auto, color()),
            "lyrics-size" => {
                let size = parse_length(value).map(|size| size.clamp(LYRICS_SIZES.0, LYRICS_SIZES.1));
                set_or_auto(&mut palette.lyrics.size, auto, size);
            }
            "lyrics-weight" => set_or_auto(&mut palette.lyrics.weight, auto, parse_weight(value)),
            "lyrics-gap" => set_or_auto(&mut palette.lyrics.gap, auto, parse_length(value).map(|gap| gap.min(64))),
            "lyrics-align" => set_or_auto(&mut palette.lyrics.centered, auto, parse_centered(value)),
            _ => {}
        }
    }
    palette
}

fn set<T>(slot: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *slot = value;
    }
}

/// A value that `auto` leaves to Drift; one that can't be read changes nothing.
fn set_or_auto<T>(slot: &mut Option<T>, auto: bool, value: Option<T>) {
    if auto {
        *slot = None;
    } else if value.is_some() {
        *slot = value;
    }
}

/// A colour with its alpha scaled by `amount`.
pub fn fade([r, g, b, a]: Rgba, amount: f32) -> Rgba {
    [r, g, b, (f32::from(a) * amount).round() as u8]
}

/// `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb(…)`, `rgba(…)`, `black`, `white`.
pub fn parse_color(value: &str) -> Option<Rgba> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digit = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok().map(|d| d * 17);
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        return match hex.len() {
            3 => Some([digit(0)?, digit(1)?, digit(2)?, 0xff]),
            4 => Some([digit(0)?, digit(1)?, digit(2)?, digit(3)?]),
            6 => Some([byte(0)?, byte(2)?, byte(4)?, 0xff]),
            8 => Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]),
            _ => None,
        };
    }
    let lower = value.to_ascii_lowercase();
    match lower.as_str() {
        "black" => return Some([0, 0, 0, 0xff]),
        "white" => return Some([0xff, 0xff, 0xff, 0xff]),
        _ => {}
    }
    let inner = lower.strip_prefix("rgba(").or_else(|| lower.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split([',', ' ', '/']).filter(|p| !p.is_empty()).collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    // A finite number, a percentage taken through `percent`.
    let number = |part: &str, percent: fn(f64) -> f64| -> Option<f64> {
        let v = match part.strip_suffix('%') {
            Some(digits) => percent(digits.parse::<f64>().ok()?),
            None => part.parse::<f64>().ok()?,
        };
        v.is_finite().then_some(v)
    };
    let channel = |part: &str| number(part, |p| p * 2.55).map(|v| v.round().clamp(0.0, 255.0) as u8);
    let alpha = match parts.get(3) {
        Some(part) => (number(part, |p| p / 100.0)?.clamp(0.0, 1.0) * 255.0).round() as u8,
        None => 0xff,
    };
    Some([channel(parts[0])?, channel(parts[1])?, channel(parts[2])?, alpha])
}

/// `12px` or `12`, whole pixels.
fn parse_length(value: &str) -> Option<u32> {
    let number = value.trim().strip_suffix("px").unwrap_or(value).trim().parse::<f64>().ok()?;
    (number.is_finite() && number >= 0.0).then(|| number.round().min(f64::from(u32::MAX)) as u32)
}

/// `100` to `900`, `normal` or `bold`.
fn parse_weight(value: &str) -> Option<u32> {
    match value.to_ascii_lowercase().as_str() {
        "normal" => Some(400),
        "bold" => Some(700),
        number => number.parse().ok().map(|weight: u32| weight.clamp(100, 900)),
    }
}

/// `center`, or `left` for not.
fn parse_centered(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "center" => Some(true),
        "left" | "start" => Some(false),
        _ => None,
    }
}

/// `60%` or `0.6`, as a whole percent, at most 100.
fn parse_fraction(value: &str) -> Option<u32> {
    let value = value.trim();
    let percent = match value.strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f64>().ok()?,
        None => value.parse::<f64>().ok()? * 100.0,
    };
    percent.is_finite().then(|| percent.round().clamp(0.0, 100.0) as u32)
}

/// `none`, `cover`, or `url("path")`: `~/` is the home folder, a relative path starts from `dir`.
fn parse_backdrop(value: &str, dir: Option<&Path>) -> Option<Backdrop> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") {
        return Some(Backdrop::None);
    }
    if value.eq_ignore_ascii_case("cover") {
        return Some(Backdrop::Cover);
    }
    let inner = value.strip_prefix("url(").or_else(|| value.strip_prefix("URL("))?.strip_suffix(')')?.trim();
    let path = inner
        .strip_prefix('"')
        .and_then(|p| p.strip_suffix('"'))
        .or_else(|| inner.strip_prefix('\'').and_then(|p| p.strip_suffix('\'')))
        .unwrap_or(inner);
    let path = path.strip_prefix("file://").unwrap_or(path);
    if path.is_empty() {
        return None;
    }
    Some(Backdrop::Image(expand(path, dir)))
}

/// `~/…` from the home folder, a relative path from `dir`.
pub fn expand(path: &str, dir: Option<&Path>) -> PathBuf {
    let home = || std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"))
        && let Some(home) = home()
    {
        return home.join(rest);
    }
    let path = PathBuf::from(path);
    match dir {
        Some(dir) if path.is_relative() => dir.join(path),
        _ => path,
    }
}

/// Opens a folder in the system's file manager.
pub fn open_folder(dir: &Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(dir).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_colours() {
        assert_eq!(parse_color("#fff"), Some([255, 255, 255, 255]));
        assert_eq!(parse_color("#1e1e2e"), Some([0x1e, 0x1e, 0x2e, 0xff]));
        assert_eq!(parse_color("#1e1e2e80"), Some([0x1e, 0x1e, 0x2e, 0x80]));
        assert_eq!(parse_color("#f008"), Some([0xff, 0, 0, 0x88]));
        assert_eq!(parse_color("rgb(10, 20, 30)"), Some([10, 20, 30, 255]));
        assert_eq!(parse_color("rgba(10,20,30,0.5)"), Some([10, 20, 30, 128]));
        assert_eq!(parse_color("rgb(10 20 30 / 50%)"), Some([10, 20, 30, 128]));
        assert_eq!(parse_color("RGB(300, -5, 100%)"), Some([255, 0, 255, 255]));
        assert_eq!(parse_color("White"), Some([255; 4]));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("#ggg"), None);
        assert_eq!(parse_color("rgb(1, 2)"), None);
        assert_eq!(parse_color("teal"), None);
    }

    #[test]
    fn reads_a_theme() {
        let css = r#"
            /* Nord */
            :root {
              --background: #2e3440;   /* the window */
              --surface:#3b4252;
              --accent: #88c0d0 !important;
              --radius: 8px;
              --background-image: url("pictures/sea.jpg");
              --background-blur: 12px;
              --background-dim: 0.3;
              --unknown: 5;
              --text: not a colour;
            }
        "#;
        let palette = parse(css, Some(Path::new("/themes")));
        assert!(!palette.light);
        assert_eq!(palette.background, [0x2e, 0x34, 0x40, 0xff]);
        assert_eq!(palette.surface, [0x3b, 0x42, 0x52, 0xff]);
        assert_eq!(palette.accent, Some([0x88, 0xc0, 0xd0, 0xff]));
        assert_eq!(palette.radius, Some(8));
        assert_eq!(palette.backdrop, Backdrop::Image(Path::new("/themes").join("pictures/sea.jpg")));
        assert_eq!(palette.blur, 12);
        assert_eq!(palette.dim, 30);
        // What can't be read stays the base's.
        assert_eq!(palette.text, Palette::dark().text);
        assert_eq!(palette.control, Palette::dark().control);
        assert_eq!(name_of(css, "nord"), "Nord");
    }

    #[test]
    fn reads_text_shades() {
        let palette = parse(
            ":root { --text-muted: #a6adc8; --text-tertiary: #6c7086; --input: rgba(0,0,0,0.5); \
             --selection: #ff0000; --selection-text: nope }",
            None,
        );
        assert_eq!(palette.text_muted, Some([0xa6, 0xad, 0xc8, 0xff]));
        assert_eq!(palette.text_faint, Some([0x6c, 0x70, 0x86, 0xff]));
        assert_eq!(palette.input, Some([0, 0, 0, 128]));
        assert_eq!(palette.selection, Some([255, 0, 0, 255]));
        assert_eq!(palette.selection_text, None);
        let palette = parse(":root { --line: #010203; --track: #040506; --progress: #070809; --heart: #ff0000 }", None);
        assert_eq!(palette.border, Some([1, 2, 3, 255]));
        assert_eq!(palette.track, Some([4, 5, 6, 255]));
        assert_eq!(palette.progress, Some([7, 8, 9, 255]));
        assert_eq!(palette.like, Some([255, 0, 0, 255]));
        let palette = parse(":root { --text-muted: #fff; --text-muted: auto }", None);
        assert_eq!(palette.text_muted, None);
        assert_eq!(fade([255, 255, 255, 255], 0.5), [255, 255, 255, 128]);
    }

    #[test]
    fn reads_the_lyrics_look() {
        let lyrics = |css: &str| parse(css, None).lyrics;
        let all = ":root { --lyrics-current: #fff; --lyrics-past: #010203; --lyrics-next: rgba(0,0,0,0.5); \
                   --lyrics-size: 28px; --lyrics-weight: 800; --lyrics-gap: 14px; --lyrics-align: Center }";
        let read = LyricsStyle {
            current: Some([255; 4]),
            past: Some([1, 2, 3, 255]),
            next: Some([0, 0, 0, 128]),
            size: Some(28),
            weight: Some(800),
            gap: Some(14),
            centered: Some(true),
        };
        assert_eq!(lyrics(all), read);
        // What is out of bounds goes to the nearest there is, and what can't be read changes nothing.
        let edges = lyrics("--lyrics-size: 500px; --lyrics-gap: 999; --lyrics-weight: 5; --lyrics-align: justify");
        assert_eq!((edges.size, edges.gap, edges.weight, edges.centered), (Some(64), Some(64), Some(100), None));
        assert_eq!(lyrics("--lyrics-size: 1px; --lyrics-weight: bold").size, Some(10));
        assert_eq!(lyrics("--lyrics-size: big; --lyrics-weight: heavy; --lyrics-gap: -4px"), LyricsStyle::default());
        assert_eq!(lyrics("--lyrics-align: center; --lyrics-align: auto").centered, None);
        // The example lists them all, and changes nothing by it.
        assert_eq!(lyrics(EXAMPLE), LyricsStyle::default());
        assert_eq!(EXAMPLE.matches("--lyrics-").count(), 7);
    }

    #[test]
    fn light_is_the_base_of_a_light_theme() {
        let palette = parse("html { color-scheme: light; --accent: #ff0000 }", None);
        assert!(palette.light);
        assert_eq!(palette.background, Palette::light().background);
        assert_eq!(palette.accent, Some([255, 0, 0, 255]));
        let palette = parse(":root{--accent:auto;--radius:auto;--background-image:cover}", None);
        assert_eq!(palette, Palette { backdrop: Backdrop::Cover, ..Palette::dark() });
    }

    #[test]
    fn reads_backgrounds() {
        assert_eq!(parse_backdrop("none", None), Some(Backdrop::None));
        assert_eq!(parse_backdrop("url('/a b.png')", None), Some(Backdrop::Image(PathBuf::from("/a b.png"))));
        assert_eq!(parse_backdrop("url(/a.png)", None), Some(Backdrop::Image(PathBuf::from("/a.png"))));
        assert_eq!(parse_backdrop("url(file:///a.png)", None), Some(Backdrop::Image(PathBuf::from("/a.png"))));
        assert_eq!(parse_backdrop("url()", None), None);
        assert_eq!(parse_backdrop("linear-gradient(red, blue)", None), None);
        if let Some(home) = std::env::var_os("HOME").filter(|_| !cfg!(windows)) {
            assert_eq!(
                parse_backdrop("url(~/sea.jpg)", None),
                Some(Backdrop::Image(PathBuf::from(home).join("sea.jpg")))
            );
        }
    }

    #[test]
    fn comments_dont_count() {
        let palette = parse("/* --accent: #ff0000; */ :root { /* --background: #fff */ }", None);
        assert_eq!(palette, Palette::dark());
        assert_eq!(name_of("/* two\nlines */", "mine"), "mine");
        assert_eq!(name_of(":root {}", "mine"), "mine");
        // An unclosed comment hides the rest.
        assert_eq!(parse(":root { /* --accent: #ff0000;", None), Palette::dark());
    }

    #[test]
    fn built_in_themes_read() {
        let themes = list(None);
        assert_eq!(themes.len(), BUILT_IN.len());
        assert_eq!(themes[0].id, DEFAULT);
        assert_eq!(themes[0].name, "Drift");
        assert_eq!(themes[0].palette, Palette::dark());
        assert_eq!(find(&themes, "light").map(|t| t.palette.light), Some(true));
        assert_eq!(find(&themes, "gone").map(|t| t.id.as_str()), Some(DEFAULT));
        for theme in &themes {
            assert_ne!(theme.name, theme.id, "{} has a name", theme.id);
        }
    }

    #[test]
    fn user_themes_join_and_replace() {
        let dir = std::env::temp_dir().join(format!("drift-themes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ensure_dir(&dir).unwrap();
        assert!(dir.join("my-theme.css").is_file());
        std::fs::write(dir.join("nord.css"), "/* My Nord */ :root { --accent: #ffffff; }").unwrap();
        std::fs::write(dir.join("zz.css"), "\u{feff}:root { --accent: #000; }").unwrap();
        std::fs::write(dir.join("notes.txt"), "--accent: #000").unwrap();
        let themes = list(Some(&dir));
        assert_eq!(themes.len(), BUILT_IN.len() + 2);
        let nord = find(&themes, "nord").unwrap();
        assert_eq!(nord.name, "My Nord");
        assert_eq!(nord.palette.accent, Some([255; 4]));
        assert_eq!(nord.path.as_deref(), Some(dir.join("nord.css").as_path()));
        let names: Vec<_> = themes[BUILT_IN.len()..].iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["My theme", "zz"]);
        assert_eq!(find(&themes, "zz").unwrap().palette.accent, Some([0, 0, 0, 255]));
        // A second look leaves the example alone.
        ensure_dir(&dir).unwrap();
        assert_eq!(watched_paths(&dir).len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
