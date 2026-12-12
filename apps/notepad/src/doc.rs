//! One open file: its text, where the caret is, what can be undone, and whether it is saved.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::file::{self, Encoding, Eol, Loaded};
use crate::text::Text;

/// Typing within this long of the last key is undone together.
const PAUSE: Duration = Duration::from_millis(1500);
/// What is replaced is kept as pieces instead of text from this size on.
const WHOLE: usize = 256 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    Type,
    Backspace,
    Delete,
    Other,
}

struct Step {
    at: usize,
    gone: Text,
    new: Text,
    /// Caret and anchor.
    before: (usize, usize),
    after: (usize, usize),
    /// Versions of the document.
    was: u64,
    is: u64,
    how: How,
    when: Instant,
}

/// How far a tab is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    Ready,
    /// Not read yet: the tab was not looked at.
    Asleep,
    Loading,
    Failed(String),
}

pub struct Doc {
    /// Its number, which the file that keeps its unsaved text is named after.
    pub id: u64,
    pub path: Option<PathBuf>,
    pub text: Text,
    pub encoding: Encoding,
    pub eol: Eol,
    pub state: State,
    /// When the file was last written, as far as is known here.
    pub stamp: Option<SystemTime>,
    /// The file was changed by another program, and that was not answered yet.
    pub changed_outside: bool,
    /// There is a file with its unsaved text.
    pub stored: bool,
    pub caret: usize,
    pub anchor: usize,
    /// Where up and down go back to on longer lines (DIPs).
    pub goal: Option<f32>,
    /// What is at the top of the window, how far it is scrolled off, how far sideways.
    pub top: usize,
    pub dy: f32,
    pub dx: f32,
    undo: Vec<Step>,
    redo: Vec<Step>,
    version: u64,
    saved: u64,
    /// Versions given out.
    count: u64,
    /// Goes up whenever the text is another one.
    pub edits: u64,
    /// `edits` when the unsaved text was last kept.
    pub kept: u64,
}

impl Doc {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            path: None,
            text: Text::default(),
            encoding: Encoding::Utf8,
            eol: Eol::Crlf,
            state: State::Ready,
            stamp: None,
            changed_outside: false,
            stored: false,
            caret: 0,
            anchor: 0,
            goal: None,
            top: 0,
            dy: 0.0,
            dx: 0.0,
            undo: Vec::new(),
            redo: Vec::new(),
            version: 0,
            saved: 0,
            count: 0,
            edits: 0,
            kept: 0,
        }
    }

    pub fn name(&self) -> String {
        if let Some(n) = self.path.as_deref().and_then(Path::file_name) {
            return n.to_string_lossy().into_owned();
        }
        // What is on the first line that says something.
        let start = self.text.slice(0..self.text.floor(400));
        let line = start.lines().map(str::trim).find(|l| !l.is_empty());
        match line {
            Some(l) if l.chars().count() > 24 => l.chars().take(23).chain(['…']).collect(),
            Some(l) => l.to_string(),
            None => "Untitled".into(),
        }
    }

    /// Something would be lost if it went away.
    pub fn dirty(&self) -> bool {
        match self.state {
            State::Ready if self.path.is_none() => !self.text.is_empty(),
            State::Ready => self.version != self.saved,
            _ => self.stored,
        }
    }

    /// A new tab nothing was done with.
    pub fn untouched(&self) -> bool {
        self.path.is_none() && self.text.is_empty() && self.state == State::Ready
    }

    /// Was read; `unsaved` when it came from what was kept rather than from its own file.
    pub fn loaded(&mut self, l: Loaded, unsaved: bool) {
        self.text = l.text;
        if unsaved {
            self.count += 1;
            self.version = self.count;
        } else {
            (self.encoding, self.eol, self.stamp) = (l.encoding, l.eol, l.stamp);
            self.saved = self.version;
        }
        self.state = State::Ready;
        self.changed_outside = false;
        (self.undo, self.redo) = (Vec::new(), Vec::new());
        self.edits += 1;
        if unsaved {
            self.kept = self.edits;
        }
        self.caret = self.text.floor(self.caret);
        self.anchor = self.text.floor(self.anchor);
        self.top = self.text.floor(self.top);
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn saved_as(&mut self, version: u64, stamp: Option<SystemTime>) {
        self.saved = version;
        self.stamp = stamp;
        self.changed_outside = false;
    }

    /// Marks it as not saved (its encoding is another one now).
    pub fn touch(&mut self) {
        self.count += 1;
        self.version = self.count;
        self.edits += 1;
    }

    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn select(&mut self, r: Range<usize>) {
        self.anchor = r.start;
        self.caret = r.end;
        self.goal = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Puts `with` in place of a stretch, with the caret after it.
    pub fn edit(&mut self, r: Range<usize>, with: &str, how: How) {
        let (r, with) = (r.start..r.end.min(self.text.len()), with);
        if r.is_empty() && with.is_empty() {
            return;
        }
        let before = (self.caret, self.anchor);
        let gone = if r.len() >= WHOLE {
            self.text.part(r.clone())
        } else {
            Text::from(self.text.slice(r.clone()))
        };
        self.text.replace(r.clone(), with);
        let at = r.start + with.len();
        (self.caret, self.anchor) = (at, at);
        self.done(r.start, gone, Text::from(with), before, how);
    }

    /// Puts another text in place of all of it.
    pub fn replace_all(&mut self, with: Text) {
        let before = (self.caret, self.anchor);
        let gone = std::mem::replace(&mut self.text, with.clone());
        self.caret = self.text.floor(self.caret);
        self.anchor = self.caret;
        self.done(0, gone, with, before, How::Other);
    }

    fn done(&mut self, at: usize, gone: Text, new: Text, before: (usize, usize), how: How) {
        self.redo.clear();
        self.goal = None;
        self.edits += 1;
        let was = self.version;
        self.count += 1;
        self.version = self.count;
        let after = (self.caret, self.anchor);
        if let Some(s) = self.undo.last_mut()
            && s.how == how
            && s.is == was
            && self.saved != was
            && s.when.elapsed() < PAUSE
        {
            let line_break = new.lines() > 1;
            let joins = match how {
                How::Type => at == s.at + s.new.len() && gone.is_empty() && !line_break,
                How::Backspace => at + gone.len() == s.at,
                How::Delete => at == s.at,
                How::Other => false,
            };
            if joins {
                match how {
                    How::Type => s.new.replace_with(s.new.len()..s.new.len(), new),
                    How::Backspace => {
                        s.gone.replace_with(0..0, gone);
                        s.at = at;
                    }
                    _ => s.gone.replace_with(s.gone.len()..s.gone.len(), gone),
                }
                (s.is, s.after, s.when) = (self.version, after, Instant::now());
                return;
            }
        }
        self.undo.push(Step {
            at,
            gone,
            new,
            before,
            after,
            was,
            is: self.version,
            how,
            when: Instant::now(),
        });
    }

    /// Takes back the last edit; whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else {
            return false;
        };
        let end = s.at + s.new.len();
        self.text.replace_with(s.at..end, s.gone.clone());
        (self.caret, self.anchor) = s.before;
        self.version = s.was;
        self.after_step();
        self.redo.push(s);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else {
            return false;
        };
        let end = s.at + s.gone.len();
        self.text.replace_with(s.at..end, s.new.clone());
        (self.caret, self.anchor) = s.after;
        self.version = s.is;
        self.after_step();
        self.undo.push(s);
        true
    }

    fn after_step(&mut self) {
        self.edits += 1;
        self.goal = None;
        self.top = self.text.floor(self.top);
        // Typing on does not join what was undone.
        if let Some(s) = self.undo.last_mut() {
            s.how = How::Other;
        }
    }

    /// The lines the selection is on.
    fn lines(&self) -> Range<usize> {
        let r = self.selection();
        let first = self.text.line_of(r.start);
        let mut last = self.text.line_of(r.end);
        // Not the line whose start it only touches.
        if last > first && self.text.line_start(last) == r.end {
            last -= 1;
        }
        first..last + 1
    }

    /// Tab with several lines selected, and Shift+Tab.
    pub fn indent(&mut self, out: bool) {
        let lines = self.lines();
        let start = self.text.line_start(lines.start);
        let end = self.text.line_end(lines.end - 1);
        let old = self.text.slice(start..end);
        let new: String = old
            .split_inclusive('\n')
            .map(|l| {
                if out {
                    let spaces = l.bytes().take(4).take_while(|&b| b == b' ').count();
                    let n = if l.starts_with('\t') { 1 } else { spaces };
                    l[n..].to_string()
                } else if l.trim().is_empty() {
                    l.to_string()
                } else {
                    format!("\t{l}")
                }
            })
            .collect();
        if new != old {
            self.edit(start..end, &new, How::Other);
            self.select(start..start + new.len());
        }
    }

    /// The word, or run of something else, at a place.
    pub fn word(&self, at: usize) -> Range<usize> {
        let line = self.text.line_of(at);
        let (ls, le) = (self.text.line_start(line), self.text.line_end(line));
        let a = self.text.floor(at.saturating_sub(2000)).max(ls);
        let b = self.text.floor(at + 2000).min(le);
        let s = self.text.slice(a..b);
        let o = at.min(b) - a;
        let kind = |c: char| match c {
            c if c.is_alphanumeric() || c == '_' => 0,
            c if c.is_whitespace() => 1,
            _ => 2,
        };
        // Of two words that meet here, or a word and a gap, the word.
        let next = s[o..].chars().next();
        let prev = s[..o].chars().next_back();
        let k = match (prev, next) {
            (Some(p), Some(n)) if kind(n) == 1 && kind(p) == 0 => 0,
            (_, Some(n)) => kind(n),
            (Some(p), None) => kind(p),
            (None, None) => return at..at,
        };
        let start = s[..o]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| kind(c) == k)
            .last()
            .map_or(o, |(i, _)| i);
        let end = s[o..]
            .char_indices()
            .find(|&(_, c)| kind(c) != k)
            .map_or(s.len(), |(i, _)| o + i);
        a + start..a + end
    }

    /// A line with its line break.
    pub fn whole_line(&self, at: usize) -> Range<usize> {
        let l = self.text.line_of(at);
        self.text.line_start(l)..self.text.line_start(l + 1).max(self.text.line_end(l))
    }

    /// Where Ctrl+Left and Ctrl+Right go.
    pub fn word_step(&self, at: usize, forward: bool) -> usize {
        let t = &self.text;
        let line = t.line_of(at);
        if forward {
            let end = t.line_end(line);
            if at >= end {
                return t.line_start(line + 1);
            }
            let s = t.slice(at..t.floor(at + 4000).min(end));
            at + crow_ui::app::field::word_after(&s, 0)
        } else {
            let start = t.line_start(line);
            if at <= start {
                return if line == 0 { 0 } else { t.line_end(line - 1) };
            }
            let a = t.floor(at.saturating_sub(4000)).max(start);
            let s = t.slice(a..at);
            a + crow_ui::app::field::word_before(&s, s.len())
        }
    }

    /// Whether another program wrote the file since it was read.
    pub fn check_outside(&mut self) {
        if self.state != State::Ready {
            return;
        }
        if let Some(p) = &self.path {
            let now = file::stamp(p);
            self.outside(now);
        }
    }

    /// The same, with when the file was written as it was looked at (on a thread, for a file
    /// that may keep whoever looks waiting).
    pub fn outside(&mut self, now: Option<SystemTime>) {
        if self.state == State::Ready
            && let Some(now) = now
            && self.stamp.is_some_and(|s| s != now)
        {
            self.changed_outside = true;
            self.stamp = Some(now); // said once
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(s: &str) -> Doc {
        let mut d = Doc::new(1);
        d.path = Some(PathBuf::from("x.txt"));
        d.loaded(
            Loaded {
                text: Text::from(s),
                encoding: Encoding::Utf8,
                eol: Eol::Crlf,
                stamp: None,
            },
            false,
        );
        d
    }

    fn all(d: &Doc) -> String {
        d.text.slice(0..d.text.len())
    }

    #[test]
    fn typing_is_undone_together() {
        let mut d = doc("one");
        d.caret = 3;
        d.anchor = 3;
        for (i, c) in [" ", "t", "w", "o"].iter().enumerate() {
            d.edit(3 + i..3 + i, c, How::Type);
        }
        assert!(d.dirty());
        assert!(d.undo());
        assert_eq!((all(&d).as_str(), d.caret), ("one", 3));
        assert!(!d.dirty());
        assert!(!d.undo());
        assert!(d.redo());
        assert_eq!((all(&d).as_str(), d.caret), ("one two", 7));
        assert!(!d.redo());
    }

    #[test]
    fn deleting_is_undone_together() {
        let mut d = doc("abcdef");
        for i in [5, 4, 3] {
            d.edit(i..i + 1, "", How::Backspace);
        }
        d.edit(0..1, "", How::Delete);
        d.edit(0..1, "", How::Delete);
        assert_eq!(all(&d), "c");
        d.undo();
        assert_eq!(all(&d), "abc");
        d.undo();
        assert_eq!(all(&d), "abcdef");
    }

    #[test]
    fn saving_in_between_keeps_count() {
        let mut d = doc("");
        d.edit(0..0, "a", How::Type);
        let v = d.version();
        d.saved_as(v, None);
        d.edit(1..1, "b", How::Type);
        assert!(d.dirty());
        d.undo();
        assert!(!d.dirty()); // just what was saved
        d.undo();
        assert!(d.dirty());
        d.redo();
        assert!(!d.dirty());
    }

    #[test]
    fn words_and_lines() {
        let d = doc("let x_1 = 5;\r\nnext");
        assert_eq!(d.word(5), 4..7);
        assert_eq!(d.word(7), 4..7); // at the end of it
        assert_eq!(d.word(3), 0..3);
        assert_eq!(d.word(11), 11..12);
        assert_eq!(d.whole_line(3), 0..14);
        assert_eq!(d.whole_line(15), 14..18);
        assert_eq!(d.word_step(0, true), 4);
        assert_eq!(d.word_step(12, true), 14);
        assert_eq!(d.word_step(14, false), 12);
        assert_eq!(d.word_step(7, false), 4);
    }

    #[test]
    fn indenting() {
        let mut d = doc("a\r\n  b\r\n\r\nc");
        d.select(0..d.text.len());
        d.indent(false);
        assert_eq!(all(&d), "\ta\r\n\t  b\r\n\r\n\tc");
        d.indent(true);
        assert_eq!(all(&d), "a\r\n  b\r\n\r\nc");
        d.indent(true);
        assert_eq!(all(&d), "a\r\nb\r\n\r\nc");
        // The line a selection only reaches the start of is left alone.
        d.select(0..3);
        d.indent(false);
        assert_eq!(all(&d), "\ta\r\nb\r\n\r\nc");
    }

    #[test]
    fn untitled() {
        let mut d = Doc::new(2);
        assert!(!d.dirty() && d.untouched());
        assert_eq!(d.name(), "Untitled");
        d.edit(0..0, "\r\n  Shopping\r\nmilk", How::Other);
        assert_eq!(d.name(), "Shopping");
        assert!(d.dirty());
    }

    /// Whatever was done, all of it undone is what there was.
    #[test]
    fn everything_is_undone_and_done_again() {
        use crate::fuzz::{Rng, rounds};
        let pieces = ["a", "word ", "\r\n", "\n", "\t", "    ", "é", "😀"];
        for seed in 0..rounds(300) {
            let mut g = Rng::new(seed);
            let start = g.text(&pieces, 20);
            let mut d = doc(&start);
            for _ in 0..g.below(30) {
                let mut place = || d.text.floor(g.below(d.text.len() + 2));
                let (a, b) = (place(), place());
                let (a, b) = (a.min(b), a.max(b));
                match g.below(9) {
                    0 => d.select(a..b),
                    1 => d.indent(g.one_in(2)),
                    2 => d.replace_all(Text::from(g.text(&pieces, 10))),
                    3 => {
                        d.undo();
                    }
                    4 => {
                        d.redo();
                    }
                    5 => {
                        let at = d.text.floor(d.caret.saturating_sub(1));
                        d.edit(at..d.caret, "", How::Backspace);
                    }
                    6 => {
                        let at = d.caret;
                        d.edit(at..d.text.floor(at + 1).max(at), "", How::Delete);
                    }
                    7 => {
                        let at = d.caret;
                        d.edit(at..at, g.pick(&pieces), How::Type);
                    }
                    _ => d.edit(a..b, &g.text(&pieces, 3), How::Other),
                }
                let a = d.text.floor(g.below(d.text.len() + 2));
                let _ = (d.word(a), d.whole_line(a), d.name());
                let _ = (d.word_step(a, true), d.word_step(a, false));
                assert_eq!(d.text.floor(d.caret), d.caret);
            }
            while d.redo() {}
            let end = all(&d);
            let mut n = 0;
            while d.undo() {
                n += 1;
            }
            assert_eq!(all(&d), start, "{seed}");
            assert!(!d.dirty() || n == 0);
            while d.redo() {}
            assert_eq!(all(&d), end, "{seed}");
        }
    }
}
