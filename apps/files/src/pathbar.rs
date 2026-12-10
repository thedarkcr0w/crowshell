//! One line of text being edited: the path bar's edit mode (the current folder's full path)
//! and names being changed in place (pure; unit tested). It starts with everything selected,
//! like Explorer's, so the text can be copied at once or replaced by typing or pasting.

use std::ops::Range;
use std::path::Path;

pub struct PathEdit {
    pub text: String,
    /// Byte offset of the caret, always on a character boundary.
    pub caret: usize,
    /// The other end of the selection; at the caret when nothing is selected.
    anchor: usize,
}

impl PathEdit {
    pub fn new(text: String) -> Self {
        Self {
            caret: text.len(),
            text,
            anchor: 0,
        }
    }

    /// What is selected: typing replaces it, copying takes it.
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn select_all(&mut self) {
        self.select(0, self.text.len());
    }

    /// Selects from `from` to `to` (character boundaries), with the caret at `to`.
    pub fn select(&mut self, from: usize, to: usize) {
        self.anchor = from;
        self.caret = to;
    }

    /// What copying takes: the selection, or everything without one.
    pub fn copied(&self) -> &str {
        let s = self.selection();
        if s.is_empty() {
            &self.text
        } else {
            &self.text[s]
        }
    }

    /// Removes the selection; false when there is none.
    fn take_selection(&mut self) -> bool {
        let s = self.selection();
        self.go(s.start, false);
        self.text.replace_range(s.clone(), "");
        !s.is_empty()
    }

    /// Removes the selection, or everything without one (after copying it).
    pub fn cut(&mut self) {
        if !self.take_selection() {
            self.text.clear();
            self.go(0, false);
        }
    }

    pub fn insert(&mut self, s: &str) {
        self.take_selection();
        self.text.insert_str(self.caret, s);
        self.go(self.caret + s.len(), false);
    }

    pub fn backspace(&mut self) {
        if !self.take_selection() {
            self.anchor = self.before(self.caret);
            self.take_selection();
        }
    }

    pub fn delete(&mut self) {
        if !self.take_selection() {
            self.anchor = self.after(self.caret);
            self.take_selection();
        }
    }

    /// The character boundary before `at`.
    fn before(&self, at: usize) -> usize {
        let c = self.text[..at].chars().next_back();
        at - c.map_or(0, char::len_utf8)
    }

    fn after(&self, at: usize) -> usize {
        let c = self.text[at..].chars().next();
        at + c.map_or(0, char::len_utf8)
    }

    /// Moves the caret; `extend` (Shift) selects up to there.
    pub fn go(&mut self, to: usize, extend: bool) {
        self.caret = to;
        if !extend {
            self.anchor = to;
        }
    }

    pub fn left(&mut self, extend: bool) {
        let s = self.selection();
        let to = if extend || s.is_empty() {
            self.before(self.caret)
        } else {
            s.start
        };
        self.go(to, extend);
    }

    pub fn right(&mut self, extend: bool) {
        let s = self.selection();
        let to = if extend || s.is_empty() {
            self.after(self.caret)
        } else {
            s.end
        };
        self.go(to, extend);
    }

    /// To the start of the word before the caret (Ctrl+Left).
    pub fn word_left(&mut self, extend: bool) {
        let mut at = self.caret;
        for word in [false, true] {
            while self.text[..at].chars().next_back().map(is_word) == Some(word) {
                at = self.before(at);
            }
        }
        self.go(at, extend);
    }

    /// To the start of the word after the caret (Ctrl+Right).
    pub fn word_right(&mut self, extend: bool) {
        let mut at = self.caret;
        for word in [true, false] {
            while self.text[at..].chars().next().map(is_word) == Some(word) {
                at = self.after(at);
            }
        }
        self.go(at, extend);
    }

    /// Selects the word at a byte offset (a double click).
    pub fn select_word(&mut self, at: usize) {
        let (mut from, mut to) = (at, at);
        while self.text[..from].chars().next_back().is_some_and(is_word) {
            from = self.before(from);
        }
        while self.text[to..].chars().next().is_some_and(is_word) {
            to = self.after(to);
        }
        self.select(from, to);
    }

    pub fn home(&mut self, extend: bool) {
        self.go(0, extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.go(self.text.len(), extend);
    }

    /// Puts the caret at a byte offset (rounded down to a character boundary).
    pub fn set_caret(&mut self, at: usize) {
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        self.go(at, false);
    }

    /// Whether the caret is at the end, with nothing selected.
    pub fn at_end(&self) -> bool {
        self.selection().is_empty() && self.caret == self.text.len()
    }

    /// The end of what is being typed, selected: typing on replaces it.
    pub fn offer(&mut self, rest: &str) {
        let at = self.text.len();
        self.text.push_str(rest);
        self.select(self.text.len(), at);
    }

    /// A character is typed. A backslash takes the end that was [`PathEdit::offer`]ed.
    pub fn type_in(&mut self, c: char) {
        let s = self.selection();
        let offered = self.caret < self.anchor && s.end == self.text.len();
        if matches!(c, '\\' | '/') && offered && s.start > 0 {
            self.go(s.end, false);
        }
        self.insert(c.encode_utf8(&mut [0; 4]));
    }
}

/// A path as it was typed, or given on the command line, as Windows' shell wants it: "D:",
/// "C:/Users" and what is relative to `cwd`, where that is there, become whole ones. What is
/// no path stays as it is.
pub fn whole(typed: &str, cwd: &Path) -> String {
    if typed.contains("://") || typed.starts_with("::") {
        return typed.to_string();
    }
    let mut t = typed.replace('/', "\\");
    if let [drive, b':'] = t.as_bytes()
        && drive.is_ascii_alphabetic()
    {
        t.push('\\');
    }
    let p = Path::new(&t);
    let p = match p.is_absolute() {
        true => p.to_path_buf(),
        false => {
            let there = cwd.join(p);
            if t.is_empty() || !there.exists() {
                return typed.to_string();
            }
            there
        }
    };
    match std::path::absolute(&p) {
        Ok(full) => full.to_string_lossy().into_owned(),
        Err(_) => t,
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Clipboard text made fit for a one-line path: line breaks and surrounding quotes dropped.
pub fn clean_paste(s: &str) -> String {
    let one_line = s.lines().next().unwrap_or("").trim();
    one_line.trim_matches('"').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_becomes_a_whole_path() {
        let here = std::env::temp_dir();
        let dir = here.join(format!("crow-typed-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let sub = dir.join("sub").to_string_lossy().into_owned();
        assert_eq!(whole("sub", &dir), sub);
        assert_eq!(whole(".\\sub", &dir), sub);
        assert_eq!(whole("..", &dir.join("sub")), dir.to_string_lossy());
        assert_eq!(whole(&sub.replace('\\', "/"), &here), sub);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(whole("D:", &here), "D:\\");
        assert_eq!(whole("c:/Windows/System32", &here), r"c:\Windows\System32");
        assert_eq!(whole(r"\\server\share\a", &here), r"\\server\share\a");
        // What is no path, or is not there.
        for t in [
            "",
            "https://a.b/c",
            "shell:startup",
            "::{645FF040}",
            "nothing here",
        ] {
            assert_eq!(whole(t, &dir), t);
        }
    }

    #[test]
    fn typing_replaces_the_selection_then_edits() {
        let mut e = PathEdit::new(r"C:\Users".into());
        assert_eq!(e.selection(), 0..8);
        e.insert("D:");
        assert_eq!((e.text.as_str(), e.caret, e.selection()), ("D:", 2, 2..2));
        e.insert(r"\Gämes");
        e.left(false);
        e.left(false);
        e.backspace();
        assert_eq!(e.text, r"D:\Gäes");
        e.home(false);
        e.delete();
        assert_eq!(e.text, r":\Gäes");
        e.end(false);
        assert_eq!(e.caret, e.text.len());
        e.set_caret(4); // inside 'ä': rounds down
        assert_eq!(e.caret, 3);
    }

    #[test]
    fn the_rest_of_a_name_is_offered() {
        let mut e = PathEdit::new(String::new());
        for c in r"C:\Wi".chars() {
            e.type_in(c);
        }
        assert!(e.at_end());
        e.offer("ndows");
        assert_eq!((e.text.as_str(), e.copied()), (r"C:\Windows", "ndows"));
        // Typed on, and taken with a backslash.
        e.type_in('n');
        assert_eq!(e.text, r"C:\Win");
        e.offer("dows");
        e.type_in('\\');
        assert_eq!(e.text, r"C:\Windows\");
        assert!(e.at_end());
        // Typed over.
        e.select_all();
        e.type_in('\\');
        assert_eq!(e.text, "\\");
    }

    #[test]
    fn arrows_and_backspace_leave_the_selection() {
        let mut e = PathEdit::new("abc".into());
        e.left(false);
        assert_eq!((e.caret, e.selection()), (0, 0..0));
        let mut e = PathEdit::new("abc".into());
        e.backspace();
        assert_eq!(e.text, "");
        assert_eq!(clean_paste("\"C:\\a b\"\r\nmore"), "C:\\a b");
    }

    #[test]
    fn shift_selects_and_words_are_found() {
        let mut e = PathEdit::new("New folder (2)".into());
        assert_eq!(e.copied(), "New folder (2)");
        e.home(false);
        e.word_right(true);
        assert_eq!(e.copied(), "New ");
        e.right(true);
        assert_eq!(e.copied(), "New f");
        e.right(false);
        assert_eq!((e.caret, e.selection()), (5, 5..5));
        e.word_left(false);
        assert_eq!(e.caret, 4);
        e.select_word(7);
        assert_eq!(e.copied(), "folder");
        e.insert("f");
        assert_eq!(e.text, "New f (2)");
        e.delete();
        assert_eq!(e.text, "New f(2)");
        e.cut();
        assert_eq!((e.text.as_str(), e.caret), ("", 0));
    }
}
