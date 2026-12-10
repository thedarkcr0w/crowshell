//! Text being written: what a note holds, how its characters and lines look, the caret and
//! the selection. Positions count UTF-16 units, as the layout's do.

use std::collections::VecDeque;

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

pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
pub const UNDERLINE: u8 = 4;
pub const STRIKE: u8 = 8;
/// Shown in capitals; what was typed stays.
pub const CAPS: u8 = 16;

/// In the order they are written in a file.
const FLAGS: [(u8, char); 5] = [
    (BOLD, 'b'),
    (ITALIC, 'i'),
    (UNDERLINE, 'u'),
    (STRIKE, 's'),
    (CAPS, 'c'),
];

/// How many steps larger or smaller than the note's own size.
const STEPS: (i8, i8) = (-5, 14);

/// How a character looks.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Look {
    pub flags: u8,
    pub step: i8,
}

impl Look {
    pub fn has(self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    /// Its size, where the note's is `size`.
    pub fn size(self, size: f32) -> f32 {
        (size * 1.13f32.powi(i32::from(self.step)) * 2.0).round() / 2.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Side {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum List {
    #[default]
    None,
    Bullet,
    Number,
    Letter,
    Capital,
    Roman,
    RomanCapital,
    /// With a box to click, and whether it is ticked.
    Check(bool),
}

impl List {
    /// Windows 7's order.
    pub fn next(self) -> Self {
        match self {
            List::None | List::Check(_) => List::Bullet,
            List::Bullet => List::Number,
            List::Number => List::Letter,
            List::Letter => List::Capital,
            List::Capital => List::Roman,
            List::Roman => List::RomanCapital,
            List::RomanCapital => List::None,
        }
    }

    /// What the next line of the list begins with.
    fn fresh(self) -> Self {
        match self {
            List::Check(_) => List::Check(false),
            l => l,
        }
    }

    fn key(self) -> Option<char> {
        Some(match self {
            List::None => return None,
            List::Bullet => '*',
            List::Number => '1',
            List::Letter => 'a',
            List::Capital => 'A',
            List::Roman => 'i',
            List::RomanCapital => 'I',
            List::Check(false) => 'o',
            List::Check(true) => 'v',
        })
    }
}

/// How a paragraph looks.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Line {
    pub side: Side,
    pub list: List,
    /// Half lines of space added to each: 0, 1 or 2.
    pub space: u8,
}

/// A piece of text with its looks.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Piece {
    pub text: Vec<u16>,
    looks: Vec<Look>,
    /// One more than there are line ends in the text.
    lines: Vec<Line>,
}

#[derive(Clone)]
struct Before {
    all: Piece,
    caret: usize,
    anchor: usize,
}

pub struct Edit {
    all: Piece,
    caret: usize,
    /// The other end of the selection.
    anchor: usize,
    /// How the next character typed will look, if not as the one before it.
    typing: Option<Look>,
    undo: VecDeque<Before>,
    redo: Vec<Before>,
    /// What the last change was, so that writing a word is undone as one.
    doing: Option<Doing>,
}

const UNDOS: usize = 200;
/// Units kept for undoing, over all steps.
const UNDO_UNITS: usize = 1 << 19;

const LF: u16 = b'\n' as u16;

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

/// Text as it is kept: line ends of one kind, nothing that cannot be seen.
fn clean(text: &str) -> Vec<u16> {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect::<String>()
        .encode_utf16()
        .collect()
}

impl Piece {
    pub fn plain(text: &str) -> Self {
        let text = clean(text);
        let ends = text.iter().filter(|u| **u == LF).count();
        Self {
            looks: vec![Look::default(); text.len()],
            lines: vec![Line::default(); ends + 1],
            text,
        }
    }

    pub fn as_text(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }
}

impl Edit {
    pub fn new(text: &str) -> Self {
        Self {
            all: Piece::plain(text),
            caret: 0,
            anchor: 0,
            typing: None,
            undo: VecDeque::new(),
            redo: Vec::new(),
            doing: None,
        }
    }

    /// Text with the looks that [`Edit::looks_text`] and [`Edit::lines_text`] wrote down;
    /// what does not make sense is left plain.
    pub fn read(text: &str, looks: &str, lines: &str) -> Self {
        let mut e = Self::new(text);
        let mut at = 0usize;
        for token in looks.split_whitespace() {
            let digits = token.len() - token.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let Ok(n) = token[..digits].parse::<usize>() else {
                break;
            };
            let mut look = Look::default();
            let rest = &token[digits..];
            let (flags, step) = match rest.find(['<', '>']) {
                Some(i) => rest.split_at(i),
                None => (rest, ""),
            };
            for c in flags.chars() {
                look.flags |= FLAGS.iter().find(|f| f.1 == c).map_or(0, |f| f.0);
            }
            if let Some(n) = step.get(1..).and_then(|s| s.parse::<i8>().ok()) {
                let n = if step.starts_with('<') { -n } else { n };
                look.step = n.clamp(STEPS.0, STEPS.1);
            }
            let end = at.saturating_add(n).min(e.all.text.len());
            e.all.looks[at..end].fill(look);
            at = end;
        }
        for (line, token) in e.all.lines.iter_mut().zip(lines.split_whitespace()) {
            for c in token.chars() {
                match c {
                    'c' => line.side = Side::Center,
                    'r' => line.side = Side::Right,
                    'h' => line.space = 1,
                    'd' => line.space = 2,
                    '*' => line.list = List::Bullet,
                    '1' => line.list = List::Number,
                    'a' => line.list = List::Letter,
                    'A' => line.list = List::Capital,
                    'i' => line.list = List::Roman,
                    'I' => line.list = List::RomanCapital,
                    'o' => line.list = List::Check(false),
                    'v' => line.list = List::Check(true),
                    _ => {}
                }
            }
        }
        e
    }

    /// How the characters look, in words: how many, and what; "" when all are plain.
    pub fn looks_text(&self) -> String {
        let mut out = Vec::new();
        let mut it = self.all.looks.iter().peekable();
        while let Some(look) = it.next() {
            let mut n = 1;
            while it.next_if_eq(&look).is_some() {
                n += 1;
            }
            let mut s = format!("{n}");
            s.extend(FLAGS.iter().filter(|f| look.has(f.0)).map(|f| f.1));
            match look.step {
                0 => {}
                n if n < 0 => s.push_str(&format!("<{}", -n)),
                n => s.push_str(&format!(">{n}")),
            }
            out.push((s, *look));
        }
        while out.last().is_some_and(|o| o.1 == Look::default()) {
            out.pop();
        }
        let out: Vec<String> = out.into_iter().map(|o| o.0).collect();
        out.join(" ")
    }

    /// How the paragraphs look; "" when all are plain.
    pub fn lines_text(&self) -> String {
        let plain = Line::default();
        let last = self.all.lines.iter().rposition(|l| *l != plain);
        let some = &self.all.lines[..last.map_or(0, |i| i + 1)];
        let words: Vec<String> = some
            .iter()
            .map(|l| {
                let mut s = String::new();
                s.extend(l.list.key());
                match l.side {
                    Side::Left => {}
                    Side::Center => s.push('c'),
                    Side::Right => s.push('r'),
                }
                match l.space {
                    0 => {}
                    1 => s.push('h'),
                    _ => s.push('d'),
                }
                if s.is_empty() { "-".into() } else { s }
            })
            .collect();
        words.join(" ")
    }

    pub fn units(&self) -> &[u16] {
        &self.all.text
    }

    pub fn looks(&self) -> &[Look] {
        &self.all.looks
    }

    pub fn lines(&self) -> &[Line] {
        &self.all.lines
    }

    pub fn text(&self) -> String {
        self.all.as_text()
    }

    pub fn is_empty(&self) -> bool {
        self.all.text.is_empty()
    }

    /// Nothing to lose: no text but spaces.
    pub fn is_blank(&self) -> bool {
        self.all.text.iter().all(|u| is_space(*u))
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// From and to.
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    /// The paragraph a position is in.
    pub fn line_of(&self, at: usize) -> usize {
        let at = at.min(self.all.text.len());
        self.all.text[..at].iter().filter(|u| **u == LF).count()
    }

    /// Where the paragraph around a position begins and ends.
    fn around(&self, at: usize) -> (usize, usize) {
        let t = &self.all.text;
        let at = at.min(t.len());
        let from = t[..at].iter().rposition(|u| *u == LF).map_or(0, |i| i + 1);
        let to = t[at..]
            .iter()
            .position(|u| *u == LF)
            .map_or(t.len(), |i| at + i);
        (from, to)
    }

    /// What is selected.
    pub fn selected(&self) -> Option<Piece> {
        let (a, b) = self.selection();
        (a < b).then(|| Piece {
            text: self.all.text[a..b].to_vec(),
            looks: self.all.looks[a..b].to_vec(),
            lines: self.all.lines[self.line_of(a)..=self.line_of(b)].to_vec(),
        })
    }

    /// Moves the caret; `extend` keeps the other end of the selection.
    pub fn go(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.all.text.len());
        // Never between the halves of a pair.
        if self.caret > 0 && self.all.text.get(self.caret).is_some_and(|u| is_low(*u)) {
            self.caret -= 1;
        }
        if !extend {
            self.anchor = self.caret;
        }
        self.doing = None;
        self.typing = None;
    }

    pub fn select_all(&mut self) {
        self.go(0, false);
        self.go(self.all.text.len(), true);
    }

    /// The word at a position.
    pub fn select_word(&mut self, at: usize) {
        let t = &self.all.text;
        let at = at.min(t.len());
        let from = t[..at].iter().rposition(|u| !is_word(*u));
        let to = t[at..].iter().position(|u| !is_word(*u));
        let (from, to) = (from.map_or(0, |i| i + 1), to.map_or(t.len(), |i| at + i));
        self.go(from, false);
        self.go(to, true);
    }

    /// The paragraph at a position.
    pub fn select_line(&mut self, at: usize) {
        let (from, to) = self.around(at);
        self.go(from, false);
        self.go(to, true);
    }

    fn before(&self, at: usize, reach: Reach) -> usize {
        let t = &self.all.text;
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
        let t = &self.all.text;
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

    fn now(&self) -> Before {
        Before {
            all: self.all.clone(),
            caret: self.caret,
            anchor: self.anchor,
        }
    }

    /// Remembers what is there before a change, unless the change goes on with the last.
    fn changing(&mut self, doing: Option<Doing>) {
        if doing.is_none() || doing != self.doing {
            let now = self.now();
            self.undo.push_back(now);
            let mut units: usize = self.undo.iter().map(|b| b.all.text.len()).sum();
            while self.undo.len() > UNDOS || (units > UNDO_UNITS && self.undo.len() > 1) {
                let Some(b) = self.undo.pop_front() else {
                    break;
                };
                units -= b.all.text.len();
            }
        }
        self.redo.clear();
        self.doing = doing;
    }

    fn set_to(&mut self, b: Before) {
        self.all = b.all;
        self.caret = b.caret;
        self.anchor = b.anchor;
        self.doing = None;
        self.typing = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(b) = self.undo.pop_back() else {
            return false;
        };
        let now = self.now();
        self.redo.push(now);
        self.set_to(b);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(b) = self.redo.pop() else {
            return false;
        };
        let now = self.now();
        self.undo.push_back(now);
        self.set_to(b);
        true
    }

    /// Puts text in the place of other text. Its paragraphs continue the one it goes into,
    /// unless `lines` says how they look.
    fn replace(
        &mut self,
        (a, b): (usize, usize),
        text: &[u16],
        looks: &[Look],
        lines: Option<&[Line]>,
    ) {
        let (from, _) = self.around(a);
        let (_, to) = self.around(b);
        let (first, last) = (self.line_of(a), self.line_of(b));
        let mut line = self.all.lines[first];
        if a == from && last > first && text.is_empty() {
            // Whole paragraphs went: the one that is left keeps its look.
            line = self.all.lines[last];
        }
        let ends = text.iter().filter(|u| **u == LF).count();
        let fresh = Line {
            list: line.list.fresh(),
            ..line
        };
        let mut new = vec![fresh; ends + 1];
        if a == b && a == from && from < to && text == [LF] {
            new[1] = line; // a paragraph was put before it
        } else {
            new[0] = line;
        }
        if let Some(lines) = lines.filter(|l| l.len() == ends + 1) {
            new[1..].copy_from_slice(&lines[1..]);
            if a == from && b == to {
                new[0] = lines[0];
            }
        }
        self.all.lines.splice(first..=last, new);
        self.all.text.splice(a..b, text.iter().copied());
        self.all.looks.splice(a..b, looks.iter().copied());
        self.caret = a + text.len();
        self.anchor = self.caret;
        self.typing = None;
    }

    /// How a character typed now will look.
    pub fn look(&self) -> Look {
        if let Some(l) = self.typing {
            return l;
        }
        let (a, b) = self.selection();
        let (t, looks) = (&self.all.text, &self.all.looks);
        if a < b {
            looks[a]
        } else if a > 0 && t[a - 1] != LF {
            looks[a - 1]
        } else if a < t.len() && t[a] != LF {
            looks[a]
        } else if a > 0 {
            looks[a - 1]
        } else {
            Look::default()
        }
    }

    /// Writes a character typed.
    pub fn write(&mut self, unit: u16) {
        let (a, b) = self.selection();
        if unit == LF && a == b && self.end_list(a, true) {
            return;
        }
        let goes_on = a == b && !is_space(unit);
        // The second half of an emoji goes with the first: half of one is nothing to undo to.
        let half = a.checked_sub(1).map(|i| self.all.text[i]);
        let half = half.is_some_and(|u| (0xD800..0xDC00).contains(&u));
        if !(half && a == b && is_low(unit)) {
            self.changing(goes_on.then_some(Doing::Writing));
        }
        let look = self.look();
        self.replace((a, b), &[unit], &[look], None);
        if unit == b' '.into() {
            self.check_list();
        }
    }

    /// "[ ] " at the start of a line begins a check list.
    fn check_list(&mut self) {
        let (from, _) = self.around(self.caret);
        let line = self.line_of(self.caret);
        if self.all.lines[line].list != List::None {
            return;
        }
        let typed = String::from_utf16_lossy(&self.all.text[from..self.caret]);
        let on = match typed.as_str() {
            "[] " | "[ ] " => false,
            "[x] " | "[X] " => true,
            _ => return,
        };
        self.changing(None);
        self.replace((from, self.caret), &[], &[], None);
        self.all.lines[line].list = List::Check(on);
    }

    /// Takes the list off the paragraph the caret is at the start of (an empty one, if
    /// `empty`). Whether there was one.
    fn end_list(&mut self, at: usize, empty: bool) -> bool {
        let (from, to) = self.around(at);
        let line = self.line_of(at);
        if at != from || (empty && from != to) || self.all.lines[line].list == List::None {
            return false;
        }
        self.changing(None);
        self.all.lines[line].list = List::None;
        true
    }

    /// Puts text in (pasting).
    pub fn insert(&mut self, text: &str) {
        self.changing(None);
        let text = clean(text);
        let looks = vec![self.look(); text.len()];
        self.replace(self.selection(), &text, &looks, None);
    }

    /// Puts text in that has looks.
    pub fn insert_piece(&mut self, p: &Piece) {
        self.changing(None);
        self.replace(self.selection(), &p.text, &p.looks, Some(&p.lines));
    }

    /// Deletes the selection, or before or after the caret. Whether anything changed.
    pub fn delete(&mut self, back: bool, reach: Reach) -> bool {
        let (mut a, mut b) = self.selection();
        let some = a < b;
        if !some {
            if back && self.end_list(a, false) {
                return true;
            }
            if back {
                a = self.before(self.caret, reach);
            } else {
                b = self.after(self.caret, reach);
            }
        }
        if a >= b {
            return false;
        }
        let alone = !some && reach == Reach::Character;
        self.changing(alone.then_some(Doing::Deleting));
        let look = self.look();
        self.replace((a, b), &[], &[], None);
        if self.all.text.is_empty() {
            self.typing = Some(look);
        }
        true
    }

    /// Whether what is selected (or would be typed) has a look.
    pub fn has(&self, flag: u8) -> bool {
        let (a, b) = self.selection();
        if a == b {
            return self.look().has(flag);
        }
        let mut some = false;
        for i in a..b {
            if self.all.text[i] != LF {
                some = true;
                if !self.all.looks[i].has(flag) {
                    return false;
                }
            }
        }
        some
    }

    fn change_looks(&mut self, f: impl Fn(&mut Look)) {
        let (a, b) = self.selection();
        if a == b {
            let mut l = self.look();
            f(&mut l);
            self.typing = Some(l);
            return;
        }
        self.changing(None);
        self.all.looks[a..b].iter_mut().for_each(f);
    }

    /// Bold and the like, on or off. Whether text changed (and not only what comes next).
    pub fn toggle(&mut self, flag: u8) -> bool {
        let on = !self.has(flag);
        self.change_looks(|l| {
            if on {
                l.flags |= flag;
            } else {
                l.flags &= !flag;
            }
        });
        self.has_selection()
    }

    /// Larger or smaller.
    pub fn grow(&mut self, by: i8) -> bool {
        self.change_looks(|l| l.step = (l.step + by).clamp(STEPS.0, STEPS.1));
        self.has_selection()
    }

    /// The paragraphs the selection is in.
    fn chosen(&self) -> std::ops::RangeInclusive<usize> {
        let (a, b) = self.selection();
        let (first, mut last) = (self.line_of(a), self.line_of(b));
        // Up to the start of a paragraph is not into it.
        if last > first && self.around(b).0 == b {
            last -= 1;
        }
        first..=last
    }

    /// The look of the paragraph the caret (or the start of the selection) is in.
    pub fn line(&self) -> Line {
        self.all.lines[*self.chosen().start()]
    }

    fn change_lines(&mut self, f: impl Fn(&mut Line)) {
        self.changing(None);
        let r = self.chosen();
        self.all.lines[r].iter_mut().for_each(f);
    }

    pub fn set_side(&mut self, side: Side) {
        self.change_lines(|l| l.side = side);
    }

    pub fn set_space(&mut self, space: u8) {
        self.change_lines(|l| l.space = space);
    }

    pub fn set_list(&mut self, list: List) {
        self.change_lines(|l| l.list = list);
    }

    /// Ticks the box of a paragraph, or no longer.
    pub fn tick(&mut self, line: usize) {
        if let Some(List::Check(on)) = self.all.lines.get(line).map(|l| l.list) {
            self.changing(None);
            self.all.lines[line].list = List::Check(!on);
        }
    }

    /// What stands before a paragraph of a list, if that is text.
    pub fn marker(&self, line: usize) -> Option<String> {
        let list = self.all.lines.get(line)?.list;
        let n = 1 + self.all.lines[..line]
            .iter()
            .rev()
            .take_while(|l| l.list == list)
            .count() as u32;
        match list {
            List::None | List::Check(_) => None,
            List::Bullet => Some("\u{2022}".into()),
            List::Number => Some(format!("{n}.")),
            List::Letter => Some(format!("{}.", letters(n).to_lowercase())),
            List::Capital => Some(format!("{}.", letters(n))),
            List::Roman => Some(format!("{}.", roman(n).to_lowercase())),
            List::RomanCapital => Some(format!("{}.", roman(n))),
        }
    }
}

/// A, B ... Z, AA, AB.
fn letters(mut n: u32) -> String {
    let mut s = String::new();
    while n > 0 {
        n -= 1;
        s.insert(0, char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    s
}

fn roman(mut n: u32) -> String {
    const PARTS: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut s = String::new();
    for (v, text) in PARTS {
        while n >= v {
            s.push_str(text);
            n -= v;
        }
    }
    s
}

/// Text as it is shown: capitals where they are asked for, unit for unit.
pub fn shown(text: &[u16], looks: &[Look]) -> Vec<u16> {
    text.iter()
        .zip(looks)
        .map(|(u, l)| {
            let upper = || {
                let mut it = char::from_u32(u32::from(*u))?.to_uppercase();
                let c = it.next().filter(|_| it.len() == 0)?;
                u16::try_from(c as u32).ok()
            };
            if l.has(CAPS) {
                upper().unwrap_or(*u)
            } else {
                *u
            }
        })
        .collect()
}

/// Where the web addresses in a text are.
pub fn links(text: &[u16]) -> Vec<(usize, usize)> {
    let mut v = Vec::new();
    let mut at = 0;
    for word in text.split(|u| is_space(*u)) {
        let from = at;
        at += word.len() + 1;
        let s = String::from_utf16_lossy(word);
        let open = s.trim_start_matches(['(', '[', '{', '<', '"', '\'']);
        let skipped = s.len() - open.len();
        let lower = open.to_ascii_lowercase();
        let after = ["https://", "http://", "www."]
            .iter()
            .find(|p| lower.starts_with(*p))
            .map(|p| p.len());
        let Some(after) = after else { continue };
        let end =
            open.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '"', '\'']);
        if end.len() > after {
            let len = end.encode_utf16().count();
            // What was skipped is ASCII: as many units as bytes.
            v.push((from + skipped, from + skipped + len));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(e: &mut Edit, s: &str) {
        for u in s.encode_utf16() {
            e.write(u);
        }
        check(e);
    }

    fn check(e: &Edit) {
        assert_eq!(e.all.looks.len(), e.all.text.len());
        assert_eq!(e.all.lines.len(), e.line_of(usize::MAX) + 1);
    }

    fn again(e: &Edit) -> Edit {
        Edit::read(&e.text(), &e.looks_text(), &e.lines_text())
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
        assert!(e.redo() && e.redo());
        assert_eq!(e.text(), "milk and ");
        assert!(!e.redo());
        while e.undo() {}
        assert!(e.is_empty());
        check(&e);
    }

    #[test]
    fn replaces_what_is_selected() {
        let mut e = Edit::new("one two\r\nthree");
        e.select_word(5);
        assert_eq!(e.selected().unwrap().as_text(), "two");
        e.insert("2");
        assert_eq!(e.text(), "one 2\nthree");
        e.select_line(8);
        assert_eq!(e.selected().unwrap().as_text(), "three");
        e.select_all();
        e.delete(false, Reach::Character);
        assert!(e.is_empty());
        check(&e);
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
        check(&e);
    }

    #[test]
    fn looks_are_toggled_kept_and_undone() {
        let mut e = Edit::new("plain words here");
        e.select_word(8);
        assert!(e.toggle(BOLD) && e.toggle(ITALIC) && e.grow(2));
        assert!(e.has(BOLD) && e.has(ITALIC) && !e.has(STRIKE));
        assert_eq!(e.looks_text(), "6 5bi>2");
        let back = again(&e);
        assert_eq!(back.all, e.all);
        // Part of it bold: all of it, then none.
        e.select_all();
        assert!(!e.has(BOLD));
        e.toggle(BOLD);
        assert!(e.has(BOLD));
        e.toggle(BOLD);
        assert_eq!(e.looks_text(), "6 5i>2");
        e.undo();
        e.undo();
        assert_eq!(e.looks_text(), "6 5bi>2");
        // Smaller has an end.
        e.select_all();
        for _ in 0..40 {
            e.grow(-1);
        }
        assert!(e.looks().iter().all(|l| l.step == STEPS.0));
        assert_eq!(again(&e).all, e.all);
    }

    #[test]
    fn what_is_typed_looks_like_what_is_before_it() {
        let mut e = Edit::new("");
        assert!(!e.toggle(BOLD)); // nothing selected: what comes next
        write(&mut e, "ab");
        e.toggle(BOLD);
        write(&mut e, "cd");
        assert_eq!(e.looks_text(), "2b");
        e.go(1, false);
        write(&mut e, "x");
        assert_eq!(e.looks_text(), "3b");
        // Moving forgets what was asked for.
        e.toggle(UNDERLINE);
        e.go(5, false);
        write(&mut e, "y");
        assert_eq!(e.looks_text(), "3b");
        // Empty again: still bold.
        let mut e = Edit::read("a", "1b", "");
        e.go(1, false);
        e.delete(true, Reach::Character);
        write(&mut e, "b");
        assert_eq!(e.looks_text(), "1b");
    }

    #[test]
    fn capitals_only_show() {
        let e = Edit::read("a\u{df}\u{e4}b", "3c", "");
        let s = shown(e.units(), e.looks());
        assert_eq!(String::from_utf16_lossy(&s), "A\u{df}\u{c4}b");
        assert_eq!(e.text(), "a\u{df}\u{e4}b");
    }

    #[test]
    fn lists_go_on_and_end() {
        let mut e = Edit::new("");
        e.set_list(List::Number);
        write(&mut e, "one\ntwo\n");
        assert_eq!(e.lines_text(), "1 1 1");
        assert_eq!(e.marker(1).as_deref(), Some("2."));
        // Enter on an empty item ends the list.
        write(&mut e, "\n");
        assert_eq!(
            (e.lines_text().as_str(), e.text().as_str()),
            ("1 1", "one\ntwo\n")
        );
        write(&mut e, "after");
        assert_eq!(e.marker(2), None);
        // Backspace at the start of an item takes its number first.
        e.go(4, false);
        e.delete(true, Reach::Character);
        assert_eq!(
            (e.lines_text().as_str(), e.text().as_str()),
            ("1", "one\ntwo\nafter")
        );
        e.delete(true, Reach::Character);
        assert_eq!(
            (e.lines_text().as_str(), e.text().as_str()),
            ("1", "onetwo\nafter")
        );
        check(&e);
        e.undo();
        e.undo();
        assert_eq!(e.lines_text(), "1 1");
        // All of them, round and round.
        e.select_all();
        for wants in [
            "* * *", "1 1 1", "a a a", "A A A", "i i i", "I I I", "", "* * *",
        ] {
            let next = match wants {
                "* * *" => List::Bullet,
                _ => e.line().list.next(),
            };
            e.set_list(next);
            assert_eq!(e.lines_text(), wants);
        }
    }

    #[test]
    fn check_lists() {
        let mut e = Edit::new("");
        write(&mut e, "[ ] milk");
        assert_eq!((e.text().as_str(), e.lines_text().as_str()), ("milk", "o"));
        e.tick(0);
        assert_eq!(e.lines_text(), "v");
        // The next one is to do, and so is one put before it.
        write(&mut e, "\neggs");
        assert_eq!(e.lines_text(), "v o");
        e.go(0, false);
        write(&mut e, "\n");
        assert_eq!(
            (e.text().as_str(), e.lines_text().as_str()),
            ("\nmilk\neggs", "o v o")
        );
        // Undone as it was typed.
        let mut e = Edit::new("");
        write(&mut e, "[] ");
        assert_eq!(e.lines_text(), "o");
        e.undo();
        assert_eq!((e.text().as_str(), e.lines_text().as_str()), ("[] ", ""));
    }

    #[test]
    fn paragraphs_keep_their_looks() {
        let mut e = Edit::new("a\nb\nc\nd");
        e.go(2, false);
        e.go(4, true); // b and its line end
        e.set_side(Side::Center);
        e.set_space(1);
        assert_eq!(e.lines_text(), "- ch");
        e.go(0, false);
        e.go(2, true);
        e.delete(true, Reach::Character);
        assert_eq!(
            (e.text().as_str(), e.lines_text().as_str()),
            ("b\nc\nd", "ch")
        );
        e.select_all();
        e.set_side(Side::Right);
        e.set_space(2);
        assert_eq!(e.lines_text(), "rd rd rd");
        assert_eq!(again(&e).all, e.all);
        check(&e);
    }

    #[test]
    fn pieces_keep_theirs_too() {
        let mut e = Edit::read("one\ntwo\nthree", "0 4 3b", "- * 1");
        e.go(0, false);
        e.go(7, true);
        let p = e.selected().unwrap();
        assert_eq!(p.as_text(), "one\ntwo");
        let mut to = Edit::new("> ");
        to.go(2, false);
        to.insert_piece(&p);
        assert_eq!(
            (to.text().as_str(), to.lines_text().as_str()),
            ("> one\ntwo", "- *")
        );
        assert_eq!(to.looks_text(), "6 3b");
        check(&to);
        to.select_all();
        to.insert_piece(&p);
        assert_eq!(
            (to.text().as_str(), to.lines_text().as_str()),
            ("one\ntwo", "- *")
        );
        check(&to);
    }

    #[test]
    fn broken_looks_do_no_harm() {
        let e = Edit::read("ab\nc", "99999999999999999999b 3", "c zz 1 1 1 1");
        assert_eq!(
            (e.looks_text().as_str(), e.lines_text().as_str()),
            ("", "c")
        );
        let e = Edit::read("ab", "1q>99 99u", "1");
        assert_eq!(e.looks_text(), "1>14 1u");
        let e = Edit::read("", "5b", "* * *");
        assert_eq!(
            (e.looks_text().as_str(), e.lines_text().as_str()),
            ("", "*")
        );
    }

    #[test]
    fn numbers_in_letters() {
        let v: Vec<String> = [1, 26, 27, 702, 703].into_iter().map(letters).collect();
        assert_eq!(v, ["A", "Z", "AA", "ZZ", "AAA"]);
        let v: Vec<String> = [4, 9, 14, 1999].into_iter().map(roman).collect();
        assert_eq!(v, ["IV", "IX", "XIV", "MCMXCIX"]);
    }

    #[test]
    fn finds_links() {
        let t: Vec<u16> = "see (https://a.b/c?d=1), www.x.org. and http:// or wwww"
            .encode_utf16()
            .collect();
        let found: Vec<String> = links(&t)
            .into_iter()
            .map(|(a, b)| String::from_utf16_lossy(&t[a..b]))
            .collect();
        assert_eq!(found, ["https://a.b/c?d=1", "www.x.org"]);
    }

    #[test]
    fn undo_has_an_end() {
        let mut e = Edit::new("");
        let big = "x".repeat(UNDO_UNITS / 3);
        for _ in 0..8 {
            e.select_all();
            e.insert(&big);
            e.insert("y");
        }
        let units: usize = e.undo.iter().map(|b| b.all.text.len()).sum();
        assert!(units <= UNDO_UNITS, "{units}");
        assert!(e.undo());
    }

    /// Whatever was done: it is sound, is kept as it is, and all of it undone is what there was.
    #[test]
    fn everything_is_undone() {
        use crate::fuzz::{Rng, rounds};
        let pieces = ["a", "word ", "\n", "\t", "é", "😀", "www.x.org", "[] "];
        for seed in 0..rounds(200) {
            let mut g = Rng::new(seed);
            let mut e = Edit::read(&g.text(&pieces, 12), "2b 1>3 4iu", "* c o rd");
            let start = e.all.clone();
            for _ in 0..g.below(40) {
                let at = g.below(e.units().len() + 2);
                let reach = *g.pick(&[Reach::Character, Reach::Word]);
                let back = g.one_in(2);
                match g.below(20) {
                    0 | 1 => e.go(at, back),
                    2 => e.left(reach, back),
                    3 => e.right(reach, back),
                    4 => e.select_word(at),
                    5 => e.select_line(at),
                    6 => e.select_all(),
                    7 | 8 => drop(e.undo()),
                    9 => drop(e.redo()),
                    10 => g.text(&pieces, 3).encode_utf16().for_each(|u| {
                        if u >= 0x20 || u == LF {
                            e.write(u);
                        }
                    }),
                    11 => e.insert(&g.text(&pieces, 4)),
                    12 => {
                        if let Some(p) = e.selected() {
                            e.go(at, false);
                            e.insert_piece(&p);
                        }
                    }
                    13 | 14 => drop(e.delete(back, reach)),
                    15 => drop(e.toggle(g.pick(&FLAGS).0)),
                    16 => drop(e.grow(if back { 1 } else { -1 })),
                    17 => e.set_list(e.line().list.next()),
                    18 => e.tick(g.below(5)),
                    _ => e.set_space(g.below(3) as u8),
                }
                let n = e.units().len();
                assert_eq!(e.looks().len(), n);
                let ends = e.units().iter().filter(|u| **u == LF).count();
                assert_eq!(e.lines().len(), ends + 1);
                assert!(e.caret <= n && e.anchor <= n);
                assert!(!e.units().get(e.caret).is_some_and(|u| is_low(*u)) || e.caret == 0);
                shown(e.units(), e.looks());
                for (a, b) in links(e.units()) {
                    assert!(a < b && b <= n);
                }
                for l in 0..e.lines().len() {
                    e.marker(l);
                }
                let again = Edit::read(&e.text(), &e.looks_text(), &e.lines_text());
                assert!(again.all == e.all, "{seed} {:?}", e.text());
            }
            while e.undo() {}
            assert!(e.all == start, "{seed}");
        }
    }
}
