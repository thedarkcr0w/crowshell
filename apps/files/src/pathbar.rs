//! The path bar's edit mode: the current folder's full path as editable text (pure; unit
//! tested). It starts with everything selected, like Explorer's address bar, so the path can
//! be copied at once or replaced by typing or pasting another one.

pub struct PathEdit {
    pub text: String,
    /// Byte offset of the caret, always on a character boundary.
    pub caret: usize,
    /// Everything is selected: typing replaces it, copying takes it.
    pub all: bool,
}

impl PathEdit {
    pub fn new(text: String) -> Self {
        Self {
            caret: text.len(),
            text,
            all: true,
        }
    }

    fn take_selection(&mut self) {
        if self.all {
            self.text.clear();
            self.caret = 0;
            self.all = false;
        }
    }

    pub fn insert(&mut self, s: &str) {
        self.take_selection();
        self.text.insert_str(self.caret, s);
        self.caret += s.len();
    }

    pub fn backspace(&mut self) {
        if self.all {
            self.take_selection();
        } else if let Some(c) = self.text[..self.caret].chars().next_back() {
            self.caret -= c.len_utf8();
            self.text.remove(self.caret);
        }
    }

    pub fn delete(&mut self) {
        if self.all {
            self.take_selection();
        } else if self.caret < self.text.len() {
            self.text.remove(self.caret);
        }
    }

    pub fn left(&mut self) {
        if std::mem::take(&mut self.all) {
            self.caret = 0;
        } else if let Some(c) = self.text[..self.caret].chars().next_back() {
            self.caret -= c.len_utf8();
        }
    }

    pub fn right(&mut self) {
        if std::mem::take(&mut self.all) {
            self.caret = self.text.len();
        } else if let Some(c) = self.text[self.caret..].chars().next() {
            self.caret += c.len_utf8();
        }
    }

    pub fn home(&mut self) {
        self.all = false;
        self.caret = 0;
    }

    pub fn end(&mut self) {
        self.all = false;
        self.caret = self.text.len();
    }

    /// Puts the caret at a byte offset (rounded down to a character boundary).
    pub fn set_caret(&mut self, at: usize) {
        self.all = false;
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        self.caret = at;
    }

    /// What was typed, as a path: quotes dropped and environment variables expanded.
    pub fn target(&self) -> String {
        let raw = self.text.trim().trim_matches('"').trim();
        crow_win32::startup::expand_env(raw)
    }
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
    fn typing_replaces_the_selection_then_edits() {
        let mut e = PathEdit::new(r"C:\Users".into());
        assert!(e.all);
        e.insert("D:");
        assert_eq!((e.text.as_str(), e.caret, e.all), ("D:", 2, false));
        e.insert(r"\Gämes");
        e.left();
        e.left();
        e.backspace();
        assert_eq!(e.text, r"D:\Gäes");
        e.home();
        e.delete();
        assert_eq!(e.text, r":\Gäes");
        e.end();
        assert_eq!(e.caret, e.text.len());
        e.set_caret(4); // inside 'ä': rounds down
        assert_eq!(e.caret, 3);
    }

    #[test]
    fn arrows_and_backspace_leave_the_selection() {
        let mut e = PathEdit::new("abc".into());
        e.left();
        assert_eq!((e.caret, e.all), (0, false));
        let mut e = PathEdit::new("abc".into());
        e.backspace();
        assert_eq!(e.text, "");
        assert_eq!(clean_paste("\"C:\\a b\"\r\nmore"), "C:\\a b");
    }
}
