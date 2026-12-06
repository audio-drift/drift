//! Translations, as `translator.cpp` does them for the C++ app: flat JSON
//! catalogs from English source text to translation, one per Omarchy
//! language code, the same files (`src/i18n/*.json`, embedded at build
//! time). A counted string maps to an object of CLDR plural forms.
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

    /// The language code, "en", "ru", "pt-BR".
    pub fn language(&self) -> &str {
        &self.language
    }

    /// The translation of `source`, or `source` itself.
    pub fn tr(&self, source: &str) -> String {
        match self.strings.get(source) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Object(forms)) => forms.get("other").and_then(Value::as_str).unwrap_or(source).to_owned(),
            _ => source.to_owned(),
        }
    }

    /// The form of a counted string for `n`, with `%n` replaced by it.
    pub fn trn(&self, source: &str, n: i64) -> String {
        let text = match self.strings.get(source) {
            Some(Value::Object(forms)) => forms
                .get(plural_category(&self.language, n))
                .or_else(|| forms.get("other"))
                .and_then(Value::as_str)
                .unwrap_or(source)
                .to_owned(),
            Some(Value::String(s)) => s.clone(),
            _ => source.to_owned(),
        };
        text.replace("%n", &n.to_string())
    }
}

/// `%1`, `%2`… replaced by the arguments, as `QString::arg` does.
pub fn arg(text: &str, args: &[&str]) -> String {
    let mut out = text.to_owned();
    for (i, value) in args.iter().enumerate() {
        out = out.replace(&format!("%{}", i + 1), value);
    }
    out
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
        if self.language() == language {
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
    if is(&["ru", "uk"]) || is(&["hr", "sr"]) {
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
}
