//! Text being written: what a sticky note holds, the caret and the selection. Positions count
//! UTF-16 units, as the layout's do.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    Character,
    Word,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Doing {
    Writing,
    Deleting,
}

#[derive(Default)]
pub struct Edit {
    text: Vec<u16>,
    caret: usize,
    /// The other end of the selection.
    anchor: usize,
    /// What was there before, with the caret.
    undo: Vec<(Vec<u16>, usize)>,
    /// What the last change was, so that writing a word is undone as one.
    doing: Option<Doing>,
}

const UNDOS: usize = 200;

fn is_low(u: u16) -> bool {
    (0xDC00..0xE000).contains(&u)
}

fn is_space(u: u16) -> bool {
    char::from_u32(u32::from(u)).is_some_and(char::is_whitespace)
}

fn is_word(u: u16) -> bool {
    // Halves of a pair are letters of other scripts, or emoji.
    char::from_u32(u32::from(u)).is_none_or(|c| c.is_alphanumeric() || c == '_')
}

impl Edit {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.replace('\r', "").encode_utf16().collect(),
            ..Default::default()
        }
    }

    pub fn units(&self) -> &[u16] {
        &self.text
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// From and to.
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> Option<String> {
        let (a, b) = self.selection();
        (a < b).then(|| String::from_utf16_lossy(&self.text[a..b]))
    }

    /// Moves the caret; `extend` keeps the other end of the selection.
    pub fn go(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.text.len());
        // Never between the halves of a pair.
        if self.caret > 0 && self.text.get(self.caret).is_some_and(|u| is_low(*u)) {
            self.caret -= 1;
        }
        if !extend {
            self.anchor = self.caret;
        }
        self.doing = None;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
        self.doing = None;
    }

    /// The word at a position.
    pub fn select_word(&mut self, at: usize) {
        let at = at.min(self.text.len());
        let from = self.text[..at].iter().rposition(|u| !is_word(*u));
        let to = self.text[at..].iter().position(|u| !is_word(*u));
        self.anchor = from.map_or(0, |i| i + 1);
        self.caret = to.map_or(self.text.len(), |i| at + i);
        self.doing = None;
    }

    fn before(&self, at: usize, reach: Reach) -> usize {
        let t = &self.text;
        let mut i = at;
        match reach {
            Reach::Character => {
                i = i.saturating_sub(1);
                if i > 0 && t.get(i).is_some_and(|u| is_low(*u)) {
                    i -= 1;
                }
            }
            Reach::Word => {
                while i > 0 && !is_word(t[i - 1]) {
                    i -= 1;
                }
                while i > 0 && is_word(t[i - 1]) {
                    i -= 1;
                }
            }
        }
        i
    }

    fn after(&self, at: usize, reach: Reach) -> usize {
        let t = &self.text;
        let mut i = at;
        match reach {
            Reach::Character => {
                i = (i + 1).min(t.len());
                if t.get(i).is_some_and(|u| is_low(*u)) {
                    i += 1;
                }
            }
            Reach::Word => {
                while i < t.len() && is_word(t[i]) {
                    i += 1;
                }
                while i < t.len() && !is_word(t[i]) {
                    i += 1;
                }
            }
        }
        i
    }

    pub fn left(&mut self, reach: Reach, extend: bool) {
        let (a, b) = self.selection();
        let to = if a < b && !extend && reach == Reach::Character {
            a
        } else {
            self.before(self.caret, reach)
        };
        self.go(to, extend);
    }

    pub fn right(&mut self, reach: Reach, extend: bool) {
        let (a, b) = self.selection();
        let to = if a < b && !extend && reach == Reach::Character {
            b
        } else {
            self.after(self.caret, reach)
        };
        self.go(to, extend);
    }

    /// Remembers what is there before a change, unless the change goes on with the last.
    fn changing(&mut self, doing: Option<Doing>) {
        if doing.is_none() || doing != self.doing {
            self.undo.push((self.text.clone(), self.caret));
            if self.undo.len() > UNDOS {
                self.undo.remove(0);
            }
        }
        self.doing = doing;
    }

    fn replace(&mut self, (a, b): (usize, usize), with: &[u16]) {
        self.text.splice(a..b, with.iter().copied());
        self.caret = a + with.len();
        self.anchor = self.caret;
    }

    /// Writes a character typed.
    pub fn write(&mut self, unit: u16) {
        let (a, b) = self.selection();
        let goes_on = a == b && !is_space(unit);
        self.changing(goes_on.then_some(Doing::Writing));
        self.replace((a, b), &[unit]);
    }

    /// Puts text in (pasting).
    pub fn insert(&mut self, text: &str) {
        self.changing(None);
        let units: Vec<u16> = text.replace('\r', "").encode_utf16().collect();
        self.replace(self.selection(), &units);
    }

    /// Deletes the selection, or before or after the caret.
    pub fn delete(&mut self, back: bool, reach: Reach) {
        let (mut a, mut b) = self.selection();
        let some = a < b;
        if !some {
            if back {
                a = self.before(self.caret, reach);
            } else {
                b = self.after(self.caret, reach);
            }
        }
        if a < b {
            let alone = !some && reach == Reach::Character;
            self.changing(alone.then_some(Doing::Deleting));
            self.replace((a, b), &[]);
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some((text, caret)) = self.undo.pop() else {
            return false;
        };
        self.text = text;
        self.caret = caret;
        self.anchor = caret;
        self.doing = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(e: &mut Edit, s: &str) {
        for u in s.encode_utf16() {
            e.write(u);
        }
    }

    #[test]
    fn writes_and_takes_back() {
        let mut e = Edit::new("");
        write(&mut e, "milk and eggs");
        assert_eq!(e.text(), "milk and eggs");
        e.delete(true, Reach::Word);
        assert_eq!(e.text(), "milk and ");
        assert!(e.undo());
        assert_eq!(e.text(), "milk and eggs");
        assert!(e.undo());
        assert_eq!(e.text(), "milk and ");
        while e.undo() {}
        assert!(e.is_empty());
    }

    #[test]
    fn replaces_what_is_selected() {
        let mut e = Edit::new("one two\r\nthree");
        e.select_word(5);
        assert_eq!(e.selected().as_deref(), Some("two"));
        e.insert("2");
        assert_eq!(e.text(), "one 2\nthree");
        e.select_all();
        e.delete(false, Reach::Character);
        assert!(e.is_empty());
    }

    #[test]
    fn goes_over_pairs_and_words() {
        let mut e = Edit::new("a\u{1F600}b");
        e.go(99, false);
        e.left(Reach::Character, false);
        e.left(Reach::Character, false);
        assert_eq!(e.caret(), 1);
        e.right(Reach::Character, true);
        assert_eq!(e.selection(), (1, 3));
        e.go(2, false);
        assert_eq!(e.caret(), 1);
        e.delete(false, Reach::Character);
        assert_eq!(e.text(), "ab");
    }
}
