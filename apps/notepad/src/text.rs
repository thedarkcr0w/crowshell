//! The text of a file, however large: a list of pieces of a few dozen KB, each either a
//! stretch of what was read or something typed. An edit touches one piece; finding a place or
//! a line adds up the pieces before it, of which 300 MB has five thousand. A copy shares the
//! pieces, so a worker can search or save the text as it was while it is edited.
//!
//! Places are bytes (of UTF-8), always between two characters.

use std::ops::Range;
use std::sync::Arc;

/// Pieces are about this long, and at most twice this.
const PIECE: usize = 48 * 1024;

#[derive(Clone, Debug)]
struct Piece {
    src: Arc<String>,
    a: usize,
    b: usize,
    /// Line breaks in it.
    breaks: usize,
}

impl Piece {
    fn new(src: Arc<String>, a: usize, b: usize) -> Self {
        let breaks = breaks_in(&src.as_bytes()[a..b]);
        Self { src, a, b, breaks }
    }

    fn str(&self) -> &str {
        &self.src[self.a..self.b]
    }

    fn len(&self) -> usize {
        self.b - self.a
    }
}

fn breaks_in(s: &[u8]) -> usize {
    s.iter().filter(|&&b| b == b'\n').count()
}

/// The character boundary at or before `at`.
fn floor(s: &str, mut at: usize) -> usize {
    if at >= s.len() {
        return s.len();
    }
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

#[derive(Clone, Default, Debug)]
pub struct Text {
    pieces: Vec<Piece>,
    len: usize,
    breaks: usize,
}

impl From<String> for Text {
    fn from(s: String) -> Self {
        Self::from_part(Arc::new(s), 0)
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Self {
        Self::from(s.to_string())
    }
}

impl Text {
    /// The text of `src` from byte `from` on.
    pub fn from_part(src: Arc<String>, from: usize) -> Self {
        let mut t = Self::default();
        let mut a = from;
        while a < src.len() {
            let b = if src.len() - a <= 2 * PIECE {
                src.len()
            } else {
                floor(&src, a + PIECE)
            };
            t.push(Piece::new(src.clone(), a, b));
            a = b;
        }
        t
    }

    fn push(&mut self, p: Piece) {
        if p.len() > 0 {
            self.len += p.len();
            self.breaks += p.breaks;
            self.pieces.push(p);
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// How many lines there are; an empty text has one.
    pub fn lines(&self) -> usize {
        self.breaks + 1
    }

    /// The text in the pieces it is kept in.
    pub fn pieces(&self) -> impl Iterator<Item = &str> {
        self.pieces.iter().map(Piece::str)
    }

    /// The piece byte `at` is in, and where in it. The end of the text is the end of the last
    /// piece.
    fn find(&self, at: usize) -> Option<(usize, usize)> {
        let mut rest = at;
        for (i, p) in self.pieces.iter().enumerate() {
            if rest < p.len() {
                return Some((i, rest));
            }
            rest -= p.len();
        }
        let last = self.pieces.len().checked_sub(1)?;
        (rest == 0).then(|| (last, self.pieces[last].len()))
    }

    pub fn byte(&self, at: usize) -> Option<u8> {
        let (i, o) = self.find(at)?;
        self.pieces[i].str().as_bytes().get(o).copied()
    }

    /// The start of the character byte `at` is part of.
    pub fn floor(&self, at: usize) -> usize {
        let mut at = at.min(self.len);
        while at > 0 && self.byte(at).is_some_and(|b| b & 0xC0 == 0x80) {
            at -= 1;
        }
        at
    }

    pub fn slice(&self, r: Range<usize>) -> String {
        let end = r.end.min(self.len);
        let mut s = String::with_capacity(end.saturating_sub(r.start));
        let mut at = 0;
        for p in &self.pieces {
            let (a, b) = (at, at + p.len());
            at = b;
            if b <= r.start {
                continue;
            }
            if a >= end {
                break;
            }
            let p = p.str();
            let from = floor(p, r.start.max(a) - a);
            s.push_str(&p[from..floor(p, end.min(b) - a)]);
        }
        s
    }

    /// The text of a stretch, shared with this one.
    pub fn part(&self, r: Range<usize>) -> Text {
        let mut t = self.clone();
        t.replace(r.end.min(t.len)..t.len, "");
        t.replace(0..r.start, "");
        t
    }

    /// The line byte `at` is on.
    pub fn line_of(&self, at: usize) -> usize {
        let Some((i, o)) = self.find(at.min(self.len)) else {
            return 0;
        };
        let before: usize = self.pieces[..i].iter().map(|p| p.breaks).sum();
        before + breaks_in(&self.pieces[i].str().as_bytes()[..o])
    }

    /// Where a line starts.
    pub fn line_start(&self, line: usize) -> usize {
        if line == 0 {
            return 0;
        }
        let (mut left, mut at) = (line, 0);
        for p in &self.pieces {
            if left <= p.breaks {
                let nth = p.str().bytes().enumerate().filter(|&(_, b)| b == b'\n');
                let i = nth.map(|(i, _)| i).nth(left - 1);
                return at + i.map_or(p.len(), |i| i + 1);
            }
            left -= p.breaks;
            at += p.len();
        }
        self.len
    }

    /// Where a line ends, its line break not counted.
    pub fn line_end(&self, line: usize) -> usize {
        if line + 1 >= self.lines() {
            return self.len;
        }
        let end = self.line_start(line + 1) - 1;
        let start_ok = end > self.line_start(line);
        if start_ok && self.byte(end - 1) == Some(b'\r') {
            end - 1
        } else {
            end
        }
    }

    /// Puts `with` in place of a stretch.
    pub fn replace(&mut self, r: Range<usize>, with: &str) {
        let (start, end) = (r.start.min(self.len), r.end.min(self.len));
        if start == end && with.is_empty() {
            return;
        }
        // Within one piece, which stays short enough.
        if let Some((i, o)) = self.find(start) {
            let p = &mut self.pieces[i];
            let stop = o + (end - start);
            if stop <= p.len() && p.len() + with.len() <= 2 * PIECE {
                let gone = breaks_in(&p.str().as_bytes()[o..stop]);
                let new = breaks_in(with.as_bytes());
                let whole = p.a == 0 && p.b == p.src.len();
                match Arc::get_mut(&mut p.src).filter(|_| whole) {
                    Some(s) => s.replace_range(o..stop, with),
                    None => {
                        let mut s = String::with_capacity(p.len() + with.len() + 64);
                        s.push_str(&p.str()[..o]);
                        s.push_str(with);
                        s.push_str(&p.str()[stop..]);
                        p.src = Arc::new(s);
                    }
                }
                (p.a, p.b) = (0, p.src.len());
                p.breaks = p.breaks - gone + new;
                let empty = p.len() == 0;
                if empty {
                    self.pieces.remove(i);
                }
                self.len = self.len - (end - start) + with.len();
                self.breaks = self.breaks - gone + new;
                return;
            }
        }
        let middle = Text::from(with).pieces;
        self.splice(start, end, middle);
    }

    /// Puts another text in place of a stretch.
    pub fn replace_with(&mut self, r: Range<usize>, with: Text) {
        self.splice(r.start.min(self.len), r.end.min(self.len), with.pieces);
    }

    fn splice(&mut self, start: usize, end: usize, middle: Vec<Piece>) {
        let old = std::mem::take(self);
        let mut at = 0;
        let mut middle = Some(middle);
        for p in old.pieces {
            let (a, b) = (at, at + p.len());
            at = b;
            if b <= start {
                self.push(p);
                continue;
            }
            if a < start {
                self.push(Piece::new(p.src.clone(), p.a, p.a + (start - a)));
            }
            for m in middle.take().into_iter().flatten() {
                self.push(m);
            }
            if a >= end {
                self.push(p);
            } else if b > end {
                self.push(Piece::new(p.src.clone(), p.a + (end - a), p.b));
            }
        }
        for m in middle.into_iter().flatten() {
            self.push(m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(t: &Text) -> String {
        t.pieces().collect()
    }

    fn same(t: &Text, s: &str) {
        assert_eq!(t.len(), s.len());
        assert_eq!(all(t), s);
        assert_eq!(t.lines(), s.matches('\n').count() + 1);
    }

    #[test]
    fn lines() {
        let t = Text::from("one\r\ntwo\n\nfour");
        assert_eq!(t.lines(), 4);
        assert_eq!(t.line_start(1), 5);
        assert_eq!(t.line_end(0), 3);
        assert_eq!(t.line_end(1), 8);
        assert_eq!(t.line_end(2), 9);
        assert_eq!(t.line_end(3), 14);
        assert_eq!(t.line_of(0), 0);
        assert_eq!(t.line_of(4), 0);
        assert_eq!(t.line_of(5), 1);
        assert_eq!(t.line_of(14), 3);
        assert_eq!(t.line_start(99), 14);
        let empty = Text::default();
        assert_eq!((empty.lines(), empty.line_end(0)), (1, 0));
        // A lone "\r" at the start of a line's break is not the line's text.
        let t = Text::from("\r\n\n");
        assert_eq!(t.line_end(0), 0);
    }

    /// Thousands of edits here and there, against a plain string.
    #[test]
    fn edits_like_a_string() {
        let mut s: String = (0..20_000)
            .map(|i| format!("line {i} é😀\n"))
            .collect::<String>();
        let mut t = Text::from(s.as_str());
        let mut x = 0x1234_5678u32;
        let mut next = |n: usize| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize % n.max(1)
        };
        let long = "0123456789\n".repeat(20_000);
        for i in 0..3000 {
            let a = t.floor(next(s.len() + 1));
            let span = match i % 50 {
                0 => next(200_000),
                _ => next(12),
            };
            let b = t.floor((a + span).min(s.len()));
            let with = match i % 70 {
                0 => &long[..next(long.len())],
                1..20 => "",
                20..40 => "x\ny",
                _ => "é",
            };
            let before = (i % 300 == 0).then(|| (t.clone(), s.clone()));
            t.replace(a..b, with);
            s.replace_range(a..b, with);
            assert_eq!(t.len(), s.len());
            if let Some((t, s)) = before {
                same(&t, &s); // a copy does not change with it
            }
        }
        same(&t, &s);
        for _ in 0..300 {
            let at = t.floor(next(s.len()));
            let line = s[..at].matches('\n').count();
            assert_eq!(t.line_of(at), line);
            let start = s[..at].rfind('\n').map_or(0, |i| i + 1);
            assert_eq!(t.line_start(line), start);
            let end = t.floor((at + 5000).min(s.len()));
            assert_eq!(t.slice(at..end), &s[at..end]);
            same(&t.part(at..end), &s[at..end]);
        }
        t.replace(0..t.len(), "");
        same(&t, "");
        t.replace(0..0, "again");
        same(&t, "again");
    }
}
