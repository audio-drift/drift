//! Translations: flat JSON catalogs from English source text to
//! translation, one per Omarchy language code (`drift-radio/i18n/*.json`,
//! embedded at build time). A counted string maps to an object of CLDR
//! plural forms.
//!
//! The language is Omarchy's (`~/.config/omarchy/language`) on Linux and
//! the system's on Windows and macOS.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde_json::{Map, Value};

include!(concat!(env!("OUT_DIR"), "/catalogs.rs"));

/// One language's strings, with English under them.
#[derive(Debug, Default)]
pub struct Catalog {
    language: String,
    strings: HashMap<String, Value>,
}

impl Catalog {
    /// English first (it carries the plural forms), then the base language
    /// and the regional one over it (pt, then pt-BR).
    pub fn load(language: &str) -> Self {
        let mut strings = HashMap::new();
        let base = language.split('-').next().unwrap_or(language);
        let mut codes = vec!["en", base, language];
        codes.dedup();
        for code in codes {
            let Some((_, text)) = CATALOGS.iter().find(|(c, _)| *c == code) else { continue };
            let Ok(map) = serde_json::from_str::<Map<String, Value>>(text) else { continue };
            for (key, value) in map {
                let keep = value.as_str().is_some_and(|s| !s.is_empty()) || value.is_object();
                if keep {
                    strings.insert(key, value);
                }
            }
        }
        Self { language: language.to_owned(), strings }
    }

    /// The translation of `source`, or `source` itself.
    pub fn tr(&self, source: &str) -> String {
        self.form(source, "other").to_owned()
    }

    /// The form of a counted string for `n`, with `%n` replaced by it.
    pub fn trn(&self, source: &str, n: i64) -> String {
        self.form(source, plural_category(&self.language, n)).replace("%n", &n.to_string())
    }

    /// The translation of `source` in plural form `category` (or "other"), or `source` itself.
    fn form<'a>(&'a self, source: &'a str, category: &str) -> &'a str {
        match self.strings.get(source) {
            Some(Value::String(s)) => s,
            Some(Value::Object(forms)) => {
                forms.get(category).or_else(|| forms.get("other")).and_then(Value::as_str).unwrap_or(source)
            }
            _ => source,
        }
    }
}

/// `%1`, `%2`… replaced by the arguments, as `QString::arg` does. In one pass: an argument may have
/// a "%2" of its own, as an encoded link does.
pub fn arg(text: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let number = rest.chars().next().and_then(|c| c.to_digit(10)).unwrap_or(0) as usize;
        if let Some(value) = number.checked_sub(1).and_then(|i| args.get(i)) {
            out.push_str(value);
            rest = &rest[1..];
        } else {
            out.push('%');
        }
    }
    out + rest
}

/// The catalog in use, shared by the engine and the window.
#[derive(Clone, Default)]
pub struct I18n(Arc<RwLock<Catalog>>);

impl I18n {
    /// The catalog for `language`.
    pub fn new(language: &str) -> Self {
        Self(Arc::new(RwLock::new(Catalog::load(language))))
    }

    /// As [`Catalog::tr`].
    pub fn tr(&self, source: &str) -> String {
        self.read(|c| c.tr(source))
    }

    /// As [`Catalog::trn`].
    pub fn trn(&self, source: &str, n: i64) -> String {
        self.read(|c| c.trn(source, n))
    }

    /// The language code.
    pub fn language(&self) -> String {
        self.read(|c| c.language.clone())
    }

    /// Switches language; false if it was already this one.
    pub fn set_language(&self, language: &str) -> bool {
        if self.read(|c| c.language == language) {
            return false;
        }
        *self.0.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Catalog::load(language);
        true
    }

    fn read<T>(&self, read: impl FnOnce(&Catalog) -> T) -> T {
        read(&self.0.read().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

/// Omarchy's language file.
pub fn language_file() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config/omarchy/language"))
}

/// The language to use now.
pub fn current_language() -> String {
    read_language(language_file().as_deref())
}

/// One registry code on the first line of the file; anything else is
/// English. Without the file, Windows and macOS follow the system.
pub fn read_language(path: Option<&Path>) -> String {
    match path.and_then(|p| std::fs::read_to_string(p).ok()) {
        Some(text) => {
            let code = text.lines().next().unwrap_or_default().trim();
            if valid_code(code) { code.to_owned() } else { "en".to_owned() }
        }
        None if cfg!(target_os = "linux") => "en".to_owned(),
        None => sys_locale::get_locale()
            .and_then(|locale| locale.split(['-', '_']).next().map(str::to_lowercase))
            .filter(|code| valid_code(code))
            .unwrap_or_else(|| "en".to_owned()),
    }
}

/// `^[a-z]{2,3}(-[A-Za-z]{2})?$`
fn valid_code(code: &str) -> bool {
    let (base, region) = code.split_once('-').map_or((code, None), |(b, r)| (b, Some(r)));
    (2..=3).contains(&base.len())
        && base.bytes().all(|b| b.is_ascii_lowercase())
        && region.is_none_or(|r| r.len() == 2 && r.bytes().all(|b| b.is_ascii_alphabetic()))
}

/// CLDR cardinal plural categories for whole counts, for Omarchy's languages.
pub fn plural_category(language: &str, count: i64) -> &'static str {
    let n = count.unsigned_abs();
    let (n10, n100) = (n % 10, n % 100);
    let millions = n != 0 && n.is_multiple_of(1_000_000);
    let teens = (12..=14).contains(&n100);
    let is = |codes: &[&str]| codes.contains(&language);
    if is(&["ja", "ko", "zh-CN", "zh-TW", "th", "vi", "id", "ms"]) {
        return "other";
    }
    if is(&["hi", "bn", "fa", "si"]) {
        return if n <= 1 { "one" } else { "other" };
    }
    if is(&["fr", "pt-BR"]) {
        return if n <= 1 {
            "one"
        } else if millions {
            "many"
        } else {
            "other"
        };
    }
    if is(&["ca", "es-MX", "it", "pt"]) {
        return if n == 1 {
            "one"
        } else if millions {
            "many"
        } else {
            "other"
        };
    }
    match language {
        "fil" => return if matches!(n10, 4 | 6 | 9) { "other" } else { "one" },
        "is" => return if n10 == 1 && n100 != 11 { "one" } else { "other" },
        _ => {}
    }
    if is(&["cs", "sk"]) {
        return if n == 1 {
            "one"
        } else if (2..=4).contains(&n) {
            "few"
        } else {
            "other"
        };
    }
    if language == "pl" {
        return if n == 1 {
            "one"
        } else if (2..=4).contains(&n10) && !teens {
            "few"
        } else {
            "many"
        };
    }
    if is(&["ru", "uk", "hr", "sr"]) {
        let last = if is(&["ru", "uk"]) { "many" } else { "other" };
        return if n10 == 1 && n100 != 11 {
            "one"
        } else if (2..=4).contains(&n10) && !teens {
            "few"
        } else {
            last
        };
    }
    match language {
        "sl" => match n100 {
            1 => "one",
            2 => "two",
            3 | 4 => "few",
            _ => "other",
        },
        "lt" if (11..=19).contains(&n100) => "other",
        "lt" if n10 == 1 => "one",
        "lt" if n10 >= 2 => "few",
        "lt" => "other",
        "lv" if n10 == 0 || (11..=19).contains(&n100) => "zero",
        "lv" if n10 == 1 => "one",
        "lv" => "other",
        "ro" if n == 1 => "one",
        "ro" if n == 0 || (1..=19).contains(&n100) => "few",
        "ro" => "other",
        "ar" if n <= 2 => ["zero", "one", "two"][n as usize],
        "ar" if (3..=10).contains(&n100) => "few",
        "ar" if n100 >= 11 => "many",
        "ar" => "other",
        "he" if n == 1 => "one",
        "he" if n == 2 => "two",
        "he" => "other",
        "ga" => match n {
            1 => "one",
            2 => "two",
            3..=6 => "few",
            7..=10 => "many",
            _ => "other",
        },
        _ if n == 1 => "one",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_to_english() {
        let catalog = Catalog::load("xx");
        assert_eq!(catalog.tr("Search"), "Search");
        assert_eq!(catalog.trn("%n tracks in playlist", 1), "1 track in playlist");
        assert_eq!(catalog.trn("%n tracks in playlist", 5), "5 tracks in playlist");
    }

    #[test]
    fn russian_and_its_plurals() {
        let catalog = Catalog::load("ru");
        assert_eq!(catalog.tr("Search"), "Найти");
        assert_eq!(catalog.trn("%n tracks in playlist", 21), "21 трек в плейлисте");
        assert_eq!(catalog.trn("%n tracks in playlist", 3), "3 трека в плейлисте");
        assert_eq!(catalog.trn("%n tracks in playlist", 12), "12 треков в плейлисте");
        assert_eq!(arg(&catalog.tr("Volume %1%"), &["40"]), "Громкость 40%");
    }

    #[test]
    fn an_argument_is_put_in_as_it_is() {
        assert_eq!(arg("Couldn't load %1: %2", &["100%2F", "why"]), "Couldn't load 100%2F: why");
        assert_eq!(arg("%2: %1", &["100%2F", "%1"]), "%1: 100%2F");
        assert_eq!(arg("Volume %1%", &["40"]), "Volume 40%");
        assert_eq!(arg("%1, %3, %0, %é", &["a", "b"]), "a, %3, %0, %é");
    }

    #[test]
    fn reads_the_language_file() {
        let path = std::env::temp_dir().join(format!("drift-language-{}", std::process::id()));
        std::fs::write(&path, "pt-BR\n").unwrap();
        assert_eq!(read_language(Some(&path)), "pt-BR");
        std::fs::write(&path, "not a code\n").unwrap();
        assert_eq!(read_language(Some(&path)), "en");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn plural_rules() {
        assert_eq!(plural_category("pl", 22), "few");
        assert_eq!(plural_category("pl", 25), "many");
        assert_eq!(plural_category("ar", 0), "zero");
        assert_eq!(plural_category("ar", 105), "few");
        assert_eq!(plural_category("ja", 1), "other");
        assert_eq!(plural_category("fr", 0), "one");
        assert_eq!(plural_category("en", 1), "one");
    }

    /// The window's and the Rust side's sources, without comment lines and tests.
    fn sources() -> Vec<(String, String)> {
        let rust = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut sources = Vec::new();
        for dir in ["drift-radio/src", "drift-slint/src", "drift-slint/ui"] {
            for entry in std::fs::read_dir(rust.join(dir)).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if name == "engine_tests.rs" || !(name.ends_with(".rs") || name.ends_with(".slint")) {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
                let code = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
                let lines: Vec<_> = code.lines().filter(|line| !line.trim_start().starts_with("//")).collect();
                sources.push((name, lines.join("\n")));
            }
        }
        sources
    }

    /// The string literal that `text` starts with, unescaped, and its length in the source.
    fn literal(text: &str) -> Option<(String, usize)> {
        let mut chars = text.strip_prefix('"')?.char_indices().peekable();
        let mut out = String::new();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => return Some((out, i + 2)),
                '\\' => match chars.next()?.1 {
                    'n' => out.push('\n'),
                    // A line continued on the next one.
                    '\n' => while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {},
                    other => out.push(other),
                },
                c => out.push(c),
            }
        }
        None
    }

    /// The literals in the first argument of every call of `function`: both sides of
    /// `tr(playing ? "Pause" : "Play")`, but not what a condition compares with.
    fn first_arguments(code: &str, function: &str) -> Vec<String> {
        let mut found = Vec::new();
        for (at, _) in code.match_indices(function) {
            if code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let start = at + function.len();
            let (mut i, mut depth) = (start, 0);
            while let Some(c) = code[i..].chars().next() {
                match c {
                    '"' => {
                        let (text, length) = literal(&code[i..]).expect("a literal that ends");
                        let before = code[start..i].trim_end();
                        if !before.ends_with("==") && !before.ends_with("!=") {
                            found.push(text);
                        }
                        i += length;
                        continue;
                    }
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' if depth == 0 => break,
                    ')' | ']' | '}' => depth -= 1,
                    ',' if depth == 0 => break,
                    _ => {}
                }
                i += c.len_utf8();
            }
        }
        found
    }

    #[test]
    fn finds_the_strings_to_translate() {
        let code = r#"Tr.tr(a == "x" ? "One" : "T\"wo"); self.tr(
            "Three",
        ); Tr.arg("Four %1", "no"); str("no"); tr(title)"#;
        assert_eq!(first_arguments(code, "tr("), ["One", "T\"wo", "Three"]);
        assert_eq!(first_arguments(code, "Tr.arg("), ["Four %1"]);
    }

    /// A string that a catalog lacks shows in English, and nothing else says so.
    #[test]
    fn every_string_is_in_every_catalog() {
        let (mut plain, mut counted) = (Vec::new(), Vec::new());
        for (file, code) in sources() {
            for function in ["tr(", "tr_with(", "Tr.arg("] {
                plain.extend(first_arguments(&code, function).into_iter().map(|text| (file.clone(), text)));
            }
            counted.extend(first_arguments(&code, "trn(").into_iter().map(|text| (file.clone(), text)));
        }
        // These reach tr() by name, not as literals.
        plain.push(("engine.rs".into(), crate::engine::UNREACHABLE.into()));
        plain.extend(crate::engine::MORE_GENRES.iter().map(|(title, _)| ("engine.rs".into(), (*title).into())));
        let undo = [
            "This track won't play again",
            "Removed from Up next",
            "“%1” won't play again",
            "“%1” removed from Up next",
        ];
        plain.extend(undo.map(|text| ("app.rs".into(), text.into())));
        let lyrics = [
            "These lyrics come without times, so they don't follow the song",
            "Nothing is playing",
            "Loading…",
            "YouTube Music has no lyrics for this track",
            "Couldn't load the lyrics. Press W twice to try again.",
        ];
        plain.extend(lyrics.map(|text| ("terminal.rs".into(), text.into())));
        assert!(plain.len() > 100 && !counted.is_empty(), "the search finds the strings no more");

        let mut missing = Vec::new();
        for (language, text) in CATALOGS {
            let catalog: Map<String, Value> = serde_json::from_str(text).unwrap();
            for (file, string) in &plain {
                if *language != "en" && catalog.get(string).and_then(Value::as_str).is_none_or(str::is_empty) {
                    missing.push(format!("{language}.json: {string:?} ({file})"));
                }
            }
            for (file, string) in &counted {
                for n in 0..=100 {
                    let form = plural_category(language, n);
                    if catalog.get(string).and_then(|forms| forms.get(form)).and_then(Value::as_str).is_none() {
                        missing.push(format!("{language}.json: {string:?}, the form {form:?} ({file})"));
                    }
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "not translated:\n{}", missing.join("\n"));
    }
}
