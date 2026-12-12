//! A document: paragraphs of text that looks different in places, what is selected, and what
//! can be taken back. Paragraphs are shared, so a copy of them all (a step to go back to) is
//! only a list of pointers.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use crate::picture::{OBJECT, OBJECT_STR, Picture};

pub type Rgb = [u8; 3];

/// How letters look.
#[derive(Clone, PartialEq, Debug)]
pub struct Style {
    pub font: Arc<str>,
    /// Half points.
    pub size: u16,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// None: black.
    pub color: Option<Rgb>,
    /// What is behind it.
    pub back: Option<Rgb>,
    /// A picture, which each character of the span (all of them [`OBJECT`]) is.
    pub pict: Option<Arc<Picture>>,
}

impl Style {
    /// The same, for letters: what is typed beside a picture is no picture.
    pub fn letters(mut self) -> Self {
        self.pict = None;
        self
    }
}

impl Default for Style {
    fn default() -> Self {
        Self {
            font: "Calibri".into(),
            size: 22,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            color: None,
            back: None,
            pict: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum List {
    #[default]
    None,
    Bullet,
    Number,
}

/// How a paragraph looks. Lengths are twentieths of a point.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Look {
    pub align: Align,
    pub list: List,
    pub indent: i32,
    /// The first line goes in by so much more. (It is kept, but not shown.)
    pub first: i32,
    pub before: i32,
    pub after: i32,
    /// How far apart lines are, in percent.
    pub spacing: u16,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            align: Align::Left,
            list: List::None,
            indent: 0,
            first: 0,
            before: 0,
            after: 0,
            spacing: 100,
        }
    }
}

/// How far a list goes in at first, and one step further.
pub const STEP: i32 = 720;

#[derive(Clone, PartialEq, Debug)]
pub struct Span {
    pub len: usize,
    pub style: Style,
}

/// There is always at least one span; only that of an empty paragraph has no length.
#[derive(Clone, PartialEq, Debug)]
pub struct Para {
    pub text: String,
    pub spans: Vec<Span>,
    pub look: Look,
}

impl Para {
    pub fn new(style: Style, look: Look) -> Self {
        Self {
            text: String::new(),
            spans: vec![Span {
                len: 0,
                style: style.letters(),
            }],
            look,
        }
    }

    pub fn push(&mut self, s: &str, style: &Style) {
        if s.is_empty() {
            return;
        }
        self.text.push_str(s);
        self.spans.push(Span {
            len: s.len(),
            style: style.clone(),
        });
        self.tidy();
    }

    /// Joins spans that look the same, and leaves out those of nothing.
    fn tidy(&mut self) {
        let last = self.spans.last().map(|s| s.style.clone());
        if self.text.is_empty() {
            self.spans.truncate(1);
            self.spans[0].len = 0;
            self.spans[0].style.pict = None;
            return;
        }
        self.spans.retain(|s| s.len > 0);
        self.spans.dedup_by(|b, a| {
            let same = a.style == b.style;
            if same {
                a.len += b.len;
            }
            same
        });
        if self.spans.is_empty() {
            self.spans.push(Span {
                len: self.text.len(),
                style: last.unwrap_or_default(),
            });
        }
    }

    /// What is typed at a place looks like what is before it.
    pub fn style_at(&self, at: usize) -> &Style {
        let mut end = 0;
        for s in &self.spans {
            end += s.len;
            if at <= end && (at > 0 || s.len > 0 || self.text.is_empty()) {
                return &s.style;
            }
        }
        &self.spans[self.spans.len() - 1].style
    }

    /// The index of the span that starts at a place, after cutting one in two if need be.
    fn cut(&mut self, at: usize) -> usize {
        let mut start = 0;
        for i in 0..self.spans.len() {
            if at <= start {
                return i;
            }
            let len = self.spans[i].len;
            if at < start + len {
                let style = self.spans[i].style.clone();
                self.spans[i].len = at - start;
                self.spans.insert(
                    i + 1,
                    Span {
                        len: start + len - at,
                        style,
                    },
                );
                return i + 1;
            }
            start += len;
        }
        self.spans.len()
    }

    fn insert(&mut self, at: usize, s: &str, style: &Style) {
        if s.is_empty() {
            return;
        }
        let i = self.cut(at);
        self.text.insert_str(at, s);
        self.spans.insert(
            i,
            Span {
                len: s.len(),
                style: style.clone(),
            },
        );
        self.tidy();
    }

    fn remove(&mut self, a: usize, b: usize) {
        if a >= b {
            return;
        }
        // An emptied paragraph goes on looking as it did.
        let style = self.style_at(b).clone();
        let i = self.cut(a);
        let j = self.cut(b);
        self.spans.drain(i..j);
        self.text.replace_range(a..b, "");
        if self.spans.is_empty() {
            self.spans.push(Span { len: 0, style });
        }
        self.tidy();
    }

    fn restyle(&mut self, a: usize, b: usize, f: &dyn Fn(&mut Style)) {
        if self.text.is_empty() {
            f(&mut self.spans[0].style);
            return;
        }
        if a >= b {
            return;
        }
        let i = self.cut(a);
        let j = self.cut(b);
        for s in &mut self.spans[i..j] {
            f(&mut s.style);
        }
        self.tidy();
    }

    /// The rest from a place on, which is taken out of it.
    fn split(&mut self, at: usize) -> Para {
        let style = self.style_at(at).clone();
        let mut rest = self.part(at, self.text.len());
        if rest.text.is_empty() {
            rest = Para::new(style, self.look);
        }
        self.remove(at, self.text.len());
        rest
    }

    /// A copy of a part of it.
    pub fn part(&self, a: usize, b: usize) -> Para {
        let mut p = self.clone();
        p.remove(b, p.text.len());
        p.remove(0, a);
        p
    }

    fn append(&mut self, o: &Para) {
        if self.text.is_empty() && !o.text.is_empty() {
            self.spans = o.spans.clone();
        } else if !o.text.is_empty() {
            self.spans.extend(o.spans.iter().cloned());
        }
        self.text.push_str(&o.text);
        self.tidy();
    }

    /// The end of the character after a place.
    pub fn next(&self, at: usize) -> usize {
        let rest = self.text[at..].chars().next();
        at + rest.map_or(0, char::len_utf8)
    }

    pub fn prev(&self, at: usize) -> usize {
        let before = self.text[..at].chars().next_back();
        at - before.map_or(0, char::len_utf8)
    }
}

/// A place: which paragraph, and how many bytes into it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos {
    pub p: usize,
    pub o: usize,
}

impl Pos {
    pub fn new(p: usize, o: usize) -> Self {
        Self { p, o }
    }
}

/// What a change is, for what is taken back as one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    Type,
    Erase,
    Other,
}

struct Step {
    paras: Vec<Rc<Para>>,
    caret: Pos,
    anchor: Pos,
    version: u64,
    /// About how much memory it takes that the step before it doesn't.
    bytes: usize,
}

const STEPS: usize = 300;
/// All of them together take no more than about this (the last one is kept, whatever it
/// takes): in a long document one change to all of it is many megabytes.
const STEP_BYTES: usize = 48 * 1024 * 1024;

/// What `new` takes beside `old`, with which it shares the paragraphs that are the same.
fn bytes_beside(new: &[Rc<Para>], old: &[Rc<Para>]) -> usize {
    let same = |(a, b): &(&Rc<Para>, &Rc<Para>)| Rc::ptr_eq(a, b);
    let first = new.iter().zip(old).take_while(same).count();
    let (rest, others) = (&new[first..], &old[first..]);
    let ends = rest.iter().rev().zip(others.iter().rev());
    let last = ends.take_while(same).count();
    let of =
        |p: &Rc<Para>| size_of::<Para>() + 32 + p.text.len() + p.spans.len() * size_of::<Span>();
    let own: usize = rest[..rest.len() - last].iter().map(of).sum();
    own + size_of_val(new)
}

pub struct Doc {
    pub paras: Vec<Rc<Para>>,
    pub caret: Pos,
    pub anchor: Pos,
    /// How what is typed next looks, when that was chosen.
    pub next: Option<Style>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// What the last change was, and where it left the caret.
    last: Option<(How, Pos)>,
    version: u64,
    newest: u64,
    saved: u64,
    /// Its words and characters, and of which version that is: every frame asks.
    counted: Cell<(u64, (usize, usize))>,
}

impl Default for Doc {
    fn default() -> Self {
        Self::of(vec![Para::new(Style::default(), Look::default())])
    }
}

impl Doc {
    pub fn of(paras: Vec<Para>) -> Self {
        let mut paras: Vec<Rc<Para>> = paras.into_iter().map(Rc::new).collect();
        if paras.is_empty() {
            paras.push(Rc::new(Para::new(Style::default(), Look::default())));
        }
        Self {
            paras,
            caret: Pos::default(),
            anchor: Pos::default(),
            next: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last: None,
            version: 0,
            newest: 0,
            saved: 0,
            counted: Cell::new((u64::MAX, (0, 0))),
        }
    }

    pub fn dirty(&self) -> bool {
        self.version != self.saved
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn saved(&mut self, version: u64) {
        self.saved = version;
        self.last = None;
    }

    pub fn selection(&self) -> (Pos, Pos) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn end(&self) -> Pos {
        let p = self.paras.len() - 1;
        Pos::new(p, self.paras[p].text.len())
    }

    pub fn go(&mut self, to: Pos, select: bool) {
        self.caret = to;
        if !select {
            self.anchor = to;
        }
        self.next = None;
        self.last = None;
    }

    pub fn select_all(&mut self) {
        (self.anchor, self.caret) = (Pos::default(), self.end());
        self.next = None;
        self.last = None;
    }

    /// Nothing looks different from the rest, or in any way special.
    pub fn plain(&self) -> bool {
        let first = &self.paras[0].spans[0].style;
        let same = Style {
            font: first.font.clone(),
            size: first.size,
            ..Style::default()
        };
        self.paras.iter().all(|p| {
            let mut spans = p.spans.iter().filter(|s| s.len > 0);
            p.look == Look::default() && spans.all(|s| s.style == same)
        })
    }

    // --- Going back ---

    fn step(&self) -> Step {
        Step {
            paras: self.paras.clone(),
            caret: self.caret,
            anchor: self.anchor,
            version: self.version,
            bytes: 0,
        }
    }

    /// How it is now can be gone back to.
    fn keep(&mut self) {
        let mut s = self.step();
        let before = self.undo.last().map_or(&s.paras, |b| &b.paras);
        s.bytes = bytes_beside(&s.paras, before);
        self.undo.push(s);
        let mut all: usize = self.undo.iter().map(|s| s.bytes).sum();
        let mut drop = 0;
        while self.undo.len() - drop > STEPS || all > STEP_BYTES && self.undo.len() - drop > 1 {
            all -= self.undo[drop].bytes;
            drop += 1;
        }
        self.undo.drain(..drop);
    }

    /// Before a change.
    fn begin(&mut self, how: How) {
        let goes_on = how != How::Other
            && !self.selected()
            && self.last == Some((how, self.caret))
            && !self.undo.is_empty();
        if !goes_on {
            self.keep();
        }
        self.redo.clear();
        self.newest += 1;
        self.version = self.newest;
    }

    /// After a change.
    fn done(&mut self, how: How) {
        self.anchor = self.caret;
        self.last = Some((how, self.caret));
        self.next = None;
    }

    fn become_(&mut self, s: Step) {
        self.paras = s.paras;
        self.caret = s.caret;
        self.anchor = s.anchor;
        self.version = s.version;
        self.last = None;
        self.next = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            self.redo.push(self.step());
            self.become_(s);
        }
    }

    pub fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            self.keep();
            self.become_(s);
        }
    }

    // --- Changes ---

    fn para(&mut self, p: usize) -> &mut Para {
        Rc::make_mut(&mut self.paras[p])
    }

    /// How what is typed now would look.
    pub fn style(&self) -> Style {
        if let Some(s) = &self.next {
            return s.clone();
        }
        let (a, _) = self.selection();
        let p = &self.paras[a.p];
        // Of a selection, what it begins with.
        let at = if self.selected() && a.o < p.text.len() {
            p.next(a.o)
        } else {
            a.o
        };
        p.style_at(at).clone().letters()
    }

    pub fn look(&self) -> Look {
        self.paras[self.selection().0.p].look
    }

    fn cut_out(&mut self, a: Pos, b: Pos) {
        if a.p == b.p {
            self.para(a.p).remove(a.o, b.o);
        } else {
            let rest = self.paras[b.p].part(b.o, self.paras[b.p].text.len());
            let first = self.para(a.p);
            let end = first.text.len();
            first.remove(a.o, end);
            first.append(&rest);
            self.paras.drain(a.p + 1..=b.p);
        }
        self.caret = a;
    }

    /// Types text in place of what is selected; a line break begins a paragraph.
    pub fn insert(&mut self, s: &str, how: How) {
        let style = self.style();
        self.begin(how);
        let (a, b) = self.selection();
        if a != b {
            self.cut_out(a, b);
        }
        let mut lines = s.split('\n').peekable();
        while let Some(l) = lines.next() {
            let at = self.caret;
            self.para(at.p).insert(at.o, l, &style);
            self.caret.o += l.len();
            if lines.peek().is_some() {
                let at = self.caret;
                let mut rest = self.para(at.p).split(at.o);
                if rest.text.is_empty() {
                    rest.spans[0].style = style.clone();
                }
                self.paras.insert(at.p + 1, Rc::new(rest));
                self.caret = Pos::new(at.p + 1, 0);
            }
        }
        self.done(how);
    }

    /// Enter: a new paragraph, or the end of a list.
    pub fn enter(&mut self) {
        let p = &self.paras[self.caret.p];
        if !self.selected() && p.text.is_empty() && p.look.list != List::None {
            return self.restyle_paras(|l| {
                *l = Look {
                    align: l.align,
                    after: l.after,
                    before: l.before,
                    spacing: l.spacing,
                    ..Look::default()
                };
            });
        }
        let style = self.style();
        self.insert("\n", How::Other);
        let next = self.paras[self.caret.p].text.is_empty();
        if next {
            self.next = Some(style);
        }
    }

    /// Puts formatted text in place of what is selected.
    pub fn insert_paras(&mut self, new: &[Para]) {
        let Some((first, more)) = new.split_first() else {
            return;
        };
        self.begin(How::Other);
        let (a, b) = self.selection();
        if a != b {
            self.cut_out(a, b);
        }
        let at = self.caret;
        let rest = self.para(at.p).split(at.o);
        let into = self.para(at.p);
        if into.text.is_empty() && !more.is_empty() {
            into.look = first.look;
        }
        into.append(first);
        self.caret.o = into.text.len();
        for (i, p) in more.iter().enumerate() {
            self.paras.insert(at.p + 1 + i, Rc::new(p.clone()));
            self.caret = Pos::new(at.p + 1 + i, p.text.len());
        }
        let last = self.caret.p;
        self.para(last).append(&rest);
        self.done(How::Other);
    }

    /// Deletes what is selected, or up to a place.
    pub fn erase(&mut self, to: Pos, how: How) {
        let (a, b) = if self.selected() {
            self.selection()
        } else {
            (self.caret.min(to), self.caret.max(to))
        };
        if a == b {
            return;
        }
        let style = self.paras[a.p].style_at(a.o).clone().letters();
        self.begin(how);
        self.cut_out(a, b);
        self.done(how);
        if self.paras[a.p].text.is_empty() {
            self.next = Some(style);
        }
    }

    /// Changes how what is selected looks, or what is typed next.
    pub fn restyle(&mut self, f: impl Fn(&mut Style)) {
        if !self.selected() {
            let mut s = self.style();
            f(&mut s);
            let p = self.caret.p;
            if self.paras[p].text.is_empty() {
                self.begin(How::Other);
                self.para(p).restyle(0, 0, &f);
            }
            self.next = Some(s);
            return;
        }
        self.begin(How::Other);
        let (a, b) = self.selection();
        for p in a.p..=b.p {
            let from = if p == a.p { a.o } else { 0 };
            let para = self.para(p);
            let to = if p == b.p { b.o } else { para.text.len() };
            para.restyle(from, to, &f);
        }
        self.next = None;
        self.last = None;
    }

    /// Changes the paragraphs of the selection.
    pub fn restyle_paras(&mut self, f: impl Fn(&mut Look)) {
        self.begin(How::Other);
        let (a, b) = self.selection();
        for p in a.p..=b.p {
            f(&mut self.para(p).look);
        }
        self.last = None;
    }

    /// Makes the paragraphs of the selection a list, or no list any more.
    pub fn list(&mut self, kind: List) {
        let to = if self.look().list == kind {
            List::None
        } else {
            kind
        };
        self.restyle_paras(|l| {
            match (l.list, to) {
                (List::None, List::None) => {}
                (_, List::None) => {
                    l.indent = (l.indent - STEP).max(0);
                    l.first = 0;
                }
                (List::None, _) => {
                    l.indent += STEP;
                    l.first = -STEP / 2;
                }
                _ => {}
            }
            l.list = to;
        });
    }

    /// Puts a picture in place of what is selected; it is selected after.
    pub fn insert_picture(&mut self, pict: Picture) {
        let style = Style {
            pict: Some(Arc::new(pict)),
            ..self.style()
        };
        self.begin(How::Other);
        let (a, b) = self.selection();
        if a != b {
            self.cut_out(a, b);
        }
        let at = self.caret;
        self.para(at.p).insert(at.o, OBJECT_STR, &style);
        self.done(How::Other);
        self.anchor = at;
        self.caret = Pos::new(at.p, at.o + OBJECT.len_utf8());
    }

    /// The picture at a place (that the character after it is), if there is one.
    pub fn picture_at(&self, at: Pos) -> Option<&Arc<Picture>> {
        let p = self.paras.get(at.p)?;
        if !p.text.get(at.o..)?.starts_with(OBJECT) {
            return None;
        }
        p.style_at(at.o + OBJECT.len_utf8()).pict.as_ref()
    }

    /// The picture that is selected, and no more: where it is.
    pub fn picture_selected(&self) -> Option<(Pos, &Arc<Picture>)> {
        let (a, b) = self.selection();
        let one = a.p == b.p && b.o == a.o + OBJECT.len_utf8();
        one.then(|| Some((a, self.picture_at(a)?))).flatten()
    }

    /// Shows the picture at a place in another size: one change, to take back as one.
    pub fn resize_picture(&mut self, at: Pos, to: Picture) {
        if self.picture_at(at).is_none_or(|p| **p == to) {
            return;
        }
        self.begin(How::Other);
        let to = Arc::new(to);
        let end = at.o + OBJECT.len_utf8();
        self.para(at.p)
            .restyle(at.o, end, &|s| s.pict = Some(to.clone()));
        self.anchor = at;
        self.caret = Pos::new(at.p, end);
        self.last = None;
        self.next = None;
    }

    /// Each picture there is, with where it is.
    pub fn pictures(&self) -> impl Iterator<Item = (Pos, &Arc<Picture>)> {
        self.paras.iter().enumerate().flat_map(|(i, p)| {
            let mut at = 0;
            p.spans.iter().flat_map(move |s| {
                let from = at;
                at += s.len;
                let pict = s.style.pict.as_ref();
                let n = if pict.is_some() {
                    s.len / OBJECT.len_utf8()
                } else {
                    0
                };
                (0..n).filter_map(move |k| Some((Pos::new(i, from + k * OBJECT.len_utf8()), pict?)))
            })
        })
    }

    // --- Reading ---

    /// What is selected, as text.
    pub fn text(&self, (a, b): (Pos, Pos)) -> String {
        let mut s = String::new();
        for p in a.p..=b.p {
            let t = &self.paras[p].text;
            let from = if p == a.p { a.o } else { 0 };
            let to = if p == b.p { b.o } else { t.len() };
            s.push_str(&t[from..to]);
            if p < b.p {
                s.push_str("\r\n");
            }
        }
        s
    }

    pub fn parts(&self, (a, b): (Pos, Pos)) -> Vec<Para> {
        (a.p..=b.p)
            .map(|p| {
                let t = &self.paras[p];
                let from = if p == a.p { a.o } else { 0 };
                let to = if p == b.p { b.o } else { t.text.len() };
                t.part(from, to)
            })
            .collect()
    }

    /// The place before (or after) a place.
    pub fn left(&self, at: Pos) -> Pos {
        if at.o > 0 {
            return Pos::new(at.p, self.paras[at.p].prev(at.o));
        }
        match at.p {
            0 => at,
            p => Pos::new(p - 1, self.paras[p - 1].text.len()),
        }
    }

    pub fn right(&self, at: Pos) -> Pos {
        let p = &self.paras[at.p];
        if at.o < p.text.len() {
            Pos::new(at.p, p.next(at.o))
        } else if at.p + 1 < self.paras.len() {
            Pos::new(at.p + 1, 0)
        } else {
            at
        }
    }

    /// The start of the word before, or of the one after.
    pub fn word(&self, at: Pos, forward: bool) -> Pos {
        use crow_ui::app::field::{word_after, word_before};
        let t = &self.paras[at.p].text;
        match forward {
            true if at.o < t.len() => Pos::new(at.p, word_after(t, at.o)),
            false if at.o > 0 => Pos::new(at.p, word_before(t, at.o)),
            true => self.right(at),
            false => self.left(at),
        }
    }

    /// The word around a place.
    pub fn word_at(&self, at: Pos) -> (Pos, Pos) {
        let t = &self.paras[at.p].text;
        let kind = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
        let after = t[at.o..].chars().next();
        let before = t[..at.o].chars().next_back();
        let Some(k) = after.or(before).map(kind) else {
            return (at, at);
        };
        let mut a = at.o;
        while let Some(c) = t[..a].chars().next_back().filter(|c| kind(*c) == k) {
            a -= c.len_utf8();
        }
        let mut b = at.o;
        while let Some(c) = t[b..].chars().next().filter(|c| kind(*c) == k) {
            b += c.len_utf8();
        }
        (Pos::new(at.p, a), Pos::new(at.p, b))
    }

    /// The places some text is at; letters may be large or small.
    fn places(&self, what: &str) -> Vec<(Pos, Pos)> {
        let what: Vec<char> = what.chars().flat_map(char::to_lowercase).collect();
        let mut all = Vec::new();
        if what.is_empty() {
            return all;
        }
        for (p, para) in self.paras.iter().enumerate() {
            let t = &para.text;
            let mut at = 0;
            while at < t.len() {
                match found(&t[at..], &what) {
                    Some(n) => {
                        all.push((Pos::new(p, at), Pos::new(p, at + n)));
                        at += n;
                    }
                    None => at = para.next(at),
                }
            }
        }
        all
    }

    /// Whether what is selected is what is looked for.
    pub fn is_at(&self, what: &str) -> bool {
        let (a, b) = self.selection();
        a.p == b.p && a != b && {
            let what: Vec<char> = what.chars().flat_map(char::to_lowercase).collect();
            found(&self.paras[a.p].text[a.o..b.o], &what) == Some(b.o - a.o)
        }
    }

    /// Puts one text in place of another wherever it is, as one change; how often that was.
    pub fn replace_all(&mut self, what: &str, with: &str) -> usize {
        let all = self.places(what);
        if all.is_empty() {
            return 0;
        }
        self.begin(How::Other);
        // From the end, so that the places before stay where they are.
        for (a, b) in all.iter().rev() {
            let para = self.para(a.p);
            let style = para.style_at(para.next(a.o)).clone().letters();
            para.remove(a.o, b.o);
            para.insert(a.o, with, &style);
            self.caret = Pos::new(a.p, a.o + with.len());
        }
        self.done(How::Other);
        all.len()
    }

    /// The start of the paragraph, or of the one before or after it.
    pub fn paragraph(&self, at: Pos, forward: bool) -> Pos {
        match forward {
            true if at.p + 1 < self.paras.len() => Pos::new(at.p + 1, 0),
            true => self.end(),
            false if at.o == 0 => Pos::new(at.p.saturating_sub(1), 0),
            false => Pos::new(at.p, 0),
        }
    }

    /// The next place some text is at, going round at the end.
    pub fn find(&self, what: &str, from: Pos, back: bool) -> Option<(Pos, Pos)> {
        let all = self.places(what);
        if back {
            let before = all.iter().rev().find(|(_, b)| *b < from);
            before.or(all.last()).copied()
        } else {
            let after = all.iter().find(|(a, _)| *a >= from);
            after.or(all.first()).copied()
        }
    }

    /// Words and characters.
    pub fn count(&self) -> (usize, usize) {
        let (version, known) = self.counted.get();
        if version == self.version {
            return known;
        }
        let all = self.paras.iter().fold((0, 0), |(w, c), p| {
            let words = p.text.split_whitespace().filter(|w| *w != OBJECT_STR);
            let chars = p.text.chars().filter(|c| *c != OBJECT);
            (w + words.count(), c + chars.count())
        });
        self.counted.set((self.version, all));
        all
    }
}

/// How long what is looked for is at the start of a text, if it is there.
fn found(t: &str, what: &[char]) -> Option<usize> {
    let mut want = what.iter();
    let mut next = want.next();
    for (i, c) in t.char_indices() {
        for l in c.to_lowercase() {
            if Some(&l) != next {
                return None;
            }
            next = want.next();
        }
        if next.is_none() {
            return Some(i + c.len_utf8());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(d: &Doc) -> String {
        d.text((Pos::default(), d.end())).replace("\r\n", "|")
    }

    fn spans(p: &Para) -> Vec<(usize, bool)> {
        p.spans.iter().map(|s| (s.len, s.style.bold)).collect()
    }

    #[test]
    fn types_and_goes_back() {
        let mut d = Doc::default();
        for c in ["o", "n", "e"] {
            d.insert(c, How::Type);
        }
        d.enter();
        d.insert("two", How::Type);
        assert_eq!(all(&d), "one|two");
        assert!(d.dirty());
        assert_eq!(d.count(), (2, 6));
        d.undo();
        assert_eq!(d.count(), (1, 3));
        assert_eq!(all(&d), "one|");
        d.undo();
        d.undo();
        assert_eq!(all(&d), "");
        assert!(!d.dirty());
        d.redo();
        assert_eq!(all(&d), "one");
        d.redo();
        d.redo();
        assert_eq!(all(&d), "one|two");
        // Backwards over the paragraph's end.
        d.go(Pos::new(1, 0), false);
        d.erase(d.left(d.caret), How::Erase);
        assert_eq!(all(&d), "onetwo");
        d.select_all();
        d.insert("a\nb\nc", How::Other);
        assert_eq!(all(&d), "a|b|c");
    }

    #[test]
    fn looks() {
        let mut d = Doc::default();
        d.insert("hello world", How::Type);
        d.go(Pos::new(0, 6), false);
        d.go(Pos::new(0, 11), true);
        d.restyle(|s| s.bold = true);
        assert_eq!(spans(&d.paras[0]), [(6, false), (5, true)]);
        assert!(d.style().bold);
        // Typing goes on looking like what is before it.
        d.go(Pos::new(0, 11), false);
        d.insert("!", How::Type);
        assert_eq!(spans(&d.paras[0]), [(6, false), (6, true)]);
        // Chosen with nothing selected: what is typed next.
        d.restyle(|s| s.bold = false);
        d.insert("?", How::Type);
        assert_eq!(spans(&d.paras[0]), [(6, false), (6, true), (1, false)]);
        // Over several paragraphs.
        d.go(Pos::new(0, 8), false);
        d.enter();
        assert_eq!(spans(&d.paras[1]), [(4, true), (1, false)]);
        d.select_all();
        d.restyle(|s| s.bold = true);
        assert!(d.paras.iter().all(|p| spans(p).iter().all(|s| s.1)));
        assert!(!d.paras[0].spans.is_empty());
    }

    #[test]
    fn lists() {
        let mut d = Doc::default();
        d.insert("a", How::Type);
        d.list(List::Bullet);
        assert_eq!((d.look().list, d.look().indent), (List::Bullet, STEP));
        d.enter();
        assert_eq!(d.look().list, List::Bullet);
        d.enter();
        assert_eq!(d.look(), Look::default());
        d.go(Pos::default(), false);
        d.list(List::Number);
        assert_eq!((d.look().list, d.look().indent), (List::Number, STEP));
        d.list(List::Number);
        assert_eq!(d.look().indent, 0);
    }

    #[test]
    fn formatted_text_goes_in() {
        let mut d = Doc::default();
        d.insert("start end", How::Type);
        d.go(Pos::new(0, 6), false);
        let mut a = Para::new(Style::default(), Look::default());
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        a.push("one", &bold);
        let b = a.clone();
        d.insert_paras(&[a, b]);
        assert_eq!(all(&d), "start one|oneend");
        assert_eq!(d.caret, Pos::new(1, 3));
        assert_eq!(spans(&d.paras[1]), [(3, true), (3, false)]);
        let p = d.parts((Pos::new(0, 6), Pos::new(1, 3)));
        assert_eq!((p.len(), p[0].text.as_str()), (2, "one"));
    }

    #[test]
    fn finds() {
        let mut d = Doc::default();
        d.insert("Straße one\nONE two", How::Other);
        let at = |d: &Doc, p, o, back| d.find("one", Pos::new(p, o), back).map(|r| r.0);
        assert_eq!(at(&d, 0, 0, false), Some(Pos::new(0, 8)));
        assert_eq!(at(&d, 0, 9, false), Some(Pos::new(1, 0)));
        assert_eq!(at(&d, 1, 2, false), Some(Pos::new(0, 8)));
        assert_eq!(at(&d, 1, 0, true), Some(Pos::new(0, 8)));
        assert_eq!(d.find("none", Pos::default(), false), None);
        assert_eq!(d.word_at(Pos::new(0, 9)), (Pos::new(0, 8), Pos::new(0, 11)));
        assert_eq!(d.count(), (4, 17));
    }

    #[test]
    fn going_back_takes_no_more_memory_than_it_may() {
        let mut d = Doc::default();
        d.insert(&"a line of text\n".repeat(20_000), How::Other);
        for _ in 0..40 {
            d.go(Pos::new(0, 0), false);
            d.go(Pos::new(d.paras.len() - 1, 0), true);
            d.restyle(|s| s.bold = !s.bold);
        }
        let all = |d: &Doc| d.undo.iter().map(|s| s.bytes).sum::<usize>();
        assert!(all(&d) <= STEP_BYTES && (2..30).contains(&d.undo.len()));
        // What stays the same is counted once.
        d.go(Pos::new(0, 0), false);
        d.insert("x", How::Other);
        d.insert("y", How::Other);
        assert!(d.undo.last().unwrap().bytes < 200_000);
        let n = d.undo.len();
        for _ in 0..n {
            d.undo();
        }
        for _ in 0..n {
            d.redo();
        }
        assert!(d.undo.len() == n && !d.can_redo());
        assert!(d.paras[0].text.starts_with("xy"));
    }

    /// A picture is a character: put in, made smaller, copied, deleted and taken back as one.
    #[test]
    fn pictures_are_characters() {
        use crate::picture::tests::png;
        let mut d = Doc::default();
        d.insert("ab", How::Type);
        d.go(Pos::new(0, 1), false);
        let p = Picture::of(png(100, 50), 9000).unwrap();
        d.insert_picture(p.clone());
        assert_eq!(d.paras[0].text, "a\u{FFFC}b");
        let (at, got) = d.picture_selected().unwrap();
        assert_eq!((at, &**got), (Pos::new(0, 1), &p));
        assert_eq!(d.count(), (1, 2));
        // What is typed after it is letters, not another picture.
        d.go(Pos::new(0, 4), false);
        assert!(d.style().pict.is_none());
        d.insert("x", How::Type);
        assert_eq!(d.paras[0].text, "a\u{FFFC}xb");
        assert_eq!(d.pictures().count(), 1);
        assert!(d.picture_at(Pos::new(0, 4)).is_none());
        // Smaller, and back.
        d.resize_picture(at, p.width(750));
        assert_eq!(d.picture_at(at).unwrap().size(), (750, 375));
        assert_eq!(d.picture_selected().unwrap().0, at);
        d.undo();
        assert_eq!(d.picture_at(at).unwrap().size(), (1500, 750));
        d.redo();
        assert_eq!(d.picture_at(at).unwrap().scale, (50, 50));
        // Copied and put in again.
        let parts = d.parts((at, Pos::new(0, 4)));
        d.go(d.end(), false);
        d.insert_paras(&parts);
        assert_eq!(d.pictures().count(), 2);
        assert_eq!(d.text((Pos::default(), d.end())), "a\u{FFFC}xb\u{FFFC}");
        // Deleted as a letter is.
        d.erase(d.left(d.caret), How::Erase);
        d.go(Pos::new(0, 4), false);
        d.erase(d.left(d.caret), How::Erase);
        assert_eq!(d.paras[0].text, "axb");
        assert_eq!(d.pictures().count(), 0);
        d.undo();
        assert_eq!(d.pictures().count(), 1);
        while d.can_undo() {
            d.undo();
        }
        assert_eq!(d.paras[0].text, "");
        // Nothing to make smaller where there is none.
        d.resize_picture(Pos::new(0, 0), p.width(10));
        assert!(!d.can_undo());
    }

    /// Whatever was done: the document is sound, and all of it undone is what there was.
    #[test]
    fn everything_is_undone() {
        use crate::fuzz::{Rng, rounds};
        let pieces = ["a", "word ", "\n", "\t", "é", "😀", "İ", "ß"];
        for seed in 0..rounds(300) {
            let mut g = Rng::new(seed);
            let mut d = Doc::default();
            d.insert(&g.text(&pieces, 10).replace('\r', ""), How::Other);
            d = Doc::of(d.paras.iter().map(|p| (**p).clone()).collect());
            let start = d.paras.clone();
            for _ in 0..g.below(40) {
                let mut place = || {
                    let p = g.below(d.paras.len());
                    let t = &d.paras[p].text;
                    let mut o = g.below(t.len() + 1);
                    while !t.is_char_boundary(o) {
                        o -= 1;
                    }
                    Pos::new(p, o)
                };
                let (a, b) = (place(), place());
                let sel = (a.min(b), a.max(b));
                match g.below(15) {
                    0 => d.go(a, false),
                    14 => drop(d.replace_all(g.pick(&pieces), g.pick(&["", "a", "ß😀"]))),
                    1 | 2 => {
                        d.go(a, false);
                        d.go(b, true);
                    }
                    3 => d.undo(),
                    4 => d.redo(),
                    5 => d.enter(),
                    6 => d.erase(d.left(d.caret), How::Erase),
                    7 => d.erase(a, How::Other),
                    8 => d.restyle(|s| s.bold = !s.bold),
                    9 => d.list([List::Bullet, List::Number][a.p % 2]),
                    10 => {
                        let parts = d.parts(sel);
                        d.insert_paras(&parts);
                    }
                    11 => d.insert(&g.text(&pieces, 4).replace('\r', ""), How::Other),
                    12 => d.insert(g.pick(&pieces), How::Type),
                    _ => d.restyle_paras(|l| l.indent += 1),
                }
                assert!(!d.paras.is_empty());
                for p in &d.paras {
                    assert!(!p.spans.is_empty());
                    let all: usize = p.spans.iter().map(|s| s.len).sum();
                    assert_eq!(all, p.text.len());
                    assert!(!p.text.contains('\n'));
                }
                for at in [d.caret, d.anchor] {
                    assert!(d.paras[at.p].text.is_char_boundary(at.o));
                    let _ = (d.left(at), d.right(at), d.word_at(at), d.style());
                    let _ = (d.word(at, true), d.word(at, false));
                    let what = g.text(&["a", "i", "\u{307}", "S", "É"], 2);
                    if let Some((a, b)) = d.find(&what, at, g.one_in(2)) {
                        d.text((a, b));
                    }
                }
            }
            while d.can_undo() {
                d.undo();
            }
            assert!(d.paras == start && !d.dirty(), "{seed}");
        }
    }
}
