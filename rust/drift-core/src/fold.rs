//! Case-insensitive equality as `QString::compare(…, Qt::CaseInsensitive)`
//! has it: Unicode *simple* case folding, one code point at a time.
//!
//! Simple folding is not lowercasing: `ς` and `σ` fold together, `ß` does
//! not equal `SS` (that takes full folding), and dotless `ı` stays apart
//! from `i`. Rust's standard library has no case folding, so this uses the
//! Unicode `CaseFolding.txt` C+S table from `unicode-case-mapping`.

/// The simple case folding of one code point.
///
/// ```
/// use drift_core::fold::fold_char;
/// assert_eq!(fold_char('Σ'), 'σ');
/// assert_eq!(fold_char('ς'), 'σ');
/// assert_eq!(fold_char('\u{212A}'), 'k'); // Kelvin sign
/// assert_eq!(fold_char('ß'), 'ß');
/// assert_eq!(fold_char('ı'), 'ı');
/// ```
pub fn fold_char(c: char) -> char {
    unicode_case_mapping::case_folded(c).and_then(|n| char::from_u32(n.get())).unwrap_or(c)
}

/// True if `a` and `b` are equal under simple case folding.
///
/// ```
/// use drift_core::fold::eq_ignore_case;
/// assert!(eq_ignore_case("City Pop", "CITY POP"));
/// assert!(eq_ignore_case("ΣΟΦΊΑ", "σοφία"));
/// assert!(!eq_ignore_case("Straße", "STRASSE"));
/// ```
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars().map(fold_char).eq(b.chars().map(fold_char))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_folding_as_qt() {
        assert!(eq_ignore_case("ΣΟΦΊΑ", "σοφία"));
        assert!(eq_ignore_case("ς", "Σ"));
        assert!(eq_ignore_case("\u{212a}elvin", "kELVIN"));
        assert!(eq_ignore_case("ſoft", "SOFT"));
        assert!(!eq_ignore_case("Straße", "STRASSE"));
        assert!(!eq_ignore_case("ı", "i"));
        assert!(!eq_ignore_case("İ", "i"));
        assert!(!eq_ignore_case("abc", "abcd"));
        assert_eq!(fold_char('A'), 'a');
        assert_eq!(fold_char('日'), '日');
    }
}
