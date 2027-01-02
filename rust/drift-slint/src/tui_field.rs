//! The search field of `--tui`: a line of text and the cursor in it. A step is a letter as a reader sees it, whatever
//! it is made of.

use unicode_segmentation::UnicodeSegmentation;

/// More than any search or link has. A paste may be a whole book.
const MOST: usize = 1000;

#[derive(Debug, Default)]
pub struct Field {
    text: String,
    /// The byte the cursor is before, always between two letters.
    at: usize,
}

impl Field {
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How many letters are before the cursor.
    pub fn cursor(&self) -> usize {
        self.text[..self.at].graphemes(true).count()
    }

    /// Writes at the cursor what was typed or pasted, as one line and as far as there is room.
    pub fn insert(&mut self, text: &str) {
        let line = one_line(text);
        let room = MOST.saturating_sub(self.text.graphemes(true).count());
        let fits: String = line.graphemes(true).take(room).collect();
        self.text.insert_str(self.at, &fits);
        self.at += fits.len();
        self.align();
    }

    pub fn left(&mut self) {
        self.at -= self.before();
    }

    pub fn right(&mut self) {
        self.at += self.after();
    }

    pub fn home(&mut self) {
        self.at = 0;
    }

    pub fn end(&mut self) {
        self.at = self.text.len();
    }

    /// Removes the letter before the cursor.
    pub fn backspace(&mut self) {
        self.remove(self.at - self.before(), self.at);
    }

    /// Removes the letter after the cursor.
    pub fn delete(&mut self) {
        self.remove(self.at, self.at + self.after());
    }

    /// Removes the word before the cursor, and the spaces between them.
    pub fn delete_word(&mut self) {
        let words = self.text[..self.at].trim_end();
        let from = words.char_indices().rfind(|(_, c)| c.is_whitespace()).map_or(0, |(at, c)| at + c.len_utf8());
        self.remove(from, self.at);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The bytes of the letter before the cursor.
    fn before(&self) -> usize {
        self.text[..self.at].graphemes(true).next_back().map_or(0, str::len)
    }

    fn after(&self) -> usize {
        self.text[self.at..].graphemes(true).next().map_or(0, str::len)
    }

    fn remove(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        self.at = from;
        self.align();
    }

    /// What came beside each other may be one letter now, as a mark and what it goes on.
    fn align(&mut self) {
        let mut starts = self.text.grapheme_indices(true).map(|(at, _)| at);
        self.at = starts.find(|at| *at >= self.at).unwrap_or(self.text.len());
    }
}

/// A text without line breaks and what else would move the terminal's cursor.
pub fn one_line(text: &str) -> String {
    let text = text.replace("\r\n", " ").replace(['\r', '\n', '\t', '\u{2028}', '\u{2029}'], " ");
    text.replace(char::is_control, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Field {
        let mut field = Field::default();
        text.chars().for_each(|c| field.insert(c.encode_utf8(&mut [0; 4])));
        field
    }

    #[test]
    fn a_letter_is_one_step_whatever_it_is_made_of() {
        // A letter with a mark of its own, a wide one, a family of three, a flag.
        let mut field = typed("Йe\u{301}夜👨‍👩‍👧🇯🇵");
        assert_eq!((field.text(), field.cursor()), ("Йe\u{301}夜👨‍👩‍👧🇯🇵", 5));
        let left: Vec<_> = (0..6)
            .map(|_| {
                field.left();
                field.cursor()
            })
            .collect();
        assert_eq!(left, [4, 3, 2, 1, 0, 0]);
        field.right();
        field.delete();
        assert_eq!(field.text(), "Й夜👨‍👩‍👧🇯🇵");
        field.end();
        field.right();
        field.backspace();
        field.backspace();
        assert_eq!((field.text(), field.cursor()), ("Й夜", 2));
        field.home();
        field.backspace();
        field.end();
        field.delete();
        assert_eq!(field.text(), "Й夜");
    }

    #[test]
    fn it_is_edited_in_the_middle() {
        let mut field = typed("Кно");
        field.left();
        field.left();
        field.insert("и");
        assert_eq!((field.text(), field.cursor()), ("Кино", 2));
        field.home();
        field.insert("Группа ");
        assert_eq!((field.text(), field.cursor()), ("Группа Кино", 7));
        field.clear();
        assert_eq!((field.text(), field.cursor()), ("", 0));
    }

    #[test]
    fn the_cursor_is_never_inside_a_letter() {
        // A mark that comes after the cursor joins what is typed before it.
        let mut field = typed("\u{301}");
        field.home();
        field.insert("e");
        assert_eq!((field.text(), field.cursor()), ("e\u{301}", 1));
        field.backspace();
        assert_eq!(field.text(), "");
    }

    #[test]
    fn the_word_before_the_cursor_goes_with_the_spaces_after_it() {
        let mut field = typed("Группа крови  на");
        let words = [(); 4].map(|()| {
            field.delete_word();
            field.text().to_owned()
        });
        assert_eq!(words, ["Группа крови  ", "Группа ", "", ""]);
        let mut field = typed("one two");
        field.left();
        field.delete_word();
        assert_eq!((field.text(), field.cursor()), ("one o", 4));
    }

    #[test]
    fn it_keeps_to_one_line_and_a_thousand_letters() {
        let mut field = Field::default();
        field.insert("a\r\nb\nc\rd\te\u{1b}[31m\u{7}\u{9b}f");
        assert_eq!(field.text(), "a b c d e[31mf");
        field.clear();
        field.insert(&"e\u{301}".repeat(999));
        field.home();
        field.insert("夜に駆ける");
        assert_eq!((field.text().graphemes(true).count(), field.cursor()), (1000, 1));
        field.insert("x");
        assert!(field.text().starts_with("夜e\u{301}") && field.text().ends_with("e\u{301}"));
    }
}
