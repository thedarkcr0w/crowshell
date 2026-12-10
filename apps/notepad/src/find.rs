//! Finding text, as it is or by a pattern (regular expression).
//!
//! Patterns are the usual ones: `.` `[a-z]` `\d \w \s` (capital: not) `^ $ \b` `( )` `|`
//! `* + ? {2,5}` (with `?`: as little as possible), and in what replaces them `$1`, `$0`,
//! `\n`, `\t`. They are matched a line at a time, and never take longer than the length of
//! the line times that of the pattern.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::text::Text;

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Query {
    pub text: String,
    /// Capitals matter.
    pub case: bool,
    /// Whole words only.
    pub word: bool,
    pub regex: bool,
}

/// A query made ready. `Err` says what is wrong with a pattern.
pub struct Finder {
    kind: What,
    word: bool,
}

enum What {
    /// Letters compared as they are (`true`) or not caring for capitals.
    Plain(String, bool),
    Pattern(Regex),
}

/// All matches of a line, with what each group caught.
pub type Groups = Vec<Option<Range<usize>>>;

fn lower(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Finder {
    pub fn new(q: &Query) -> Result<Self, &'static str> {
        let kind = if q.regex {
            What::Pattern(Regex::new(&q.text, q.case)?)
        } else if q.case {
            What::Plain(q.text.clone(), true)
        } else {
            What::Plain(q.text.chars().map(lower).collect(), false)
        };
        Ok(Self { kind, word: q.word })
    }

    fn whole(&self, s: &str, r: &Range<usize>) -> bool {
        if !self.word {
            return true;
        }
        let before = s[..r.start].chars().next_back();
        let after = s[r.end..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    }

    /// The first match in `s` that starts at `from` or later.
    pub fn first(&self, s: &str, mut from: usize) -> Option<Range<usize>> {
        loop {
            let r = match &self.kind {
                What::Plain(n, _) if n.is_empty() => return None,
                What::Plain(n, true) => {
                    let i = s[from..].find(n.as_str())? + from;
                    i..i + n.len()
                }
                What::Plain(n, false) => {
                    let i = find_caseless(s, from, n)?;
                    let len: usize = s[i..]
                        .chars()
                        .take(n.chars().count())
                        .map(char::len_utf8)
                        .sum();
                    i..i + len
                }
                What::Pattern(x) => x.find(s, from)?[0].clone()?,
            };
            if self.whole(s, &r) && !r.is_empty() {
                return Some(r);
            }
            from = r.start + s[r.start..].chars().next()?.len_utf8();
        }
    }

    /// All matches in `s`.
    pub fn all(&self, s: &str) -> Vec<Range<usize>> {
        let mut v = Vec::new();
        let mut from = 0;
        while let Some(r) = self.first(s, from) {
            from = r.end;
            v.push(r);
        }
        v
    }

    /// Calls `f` with every match in a text, in order, until it says false or `stop` is no
    /// longer `mine` (another search took over).
    pub fn each(
        &self,
        t: &Text,
        stop: &AtomicU64,
        mine: u64,
        mut f: impl FnMut(Range<usize>) -> bool,
    ) {
        // A few hundred KB at a time, cut at line ends where there are any; matches of plain
        // text that lie across a cut elsewhere are found by looking a little further.
        const BLOCK: usize = 256 * 1024;
        let over = match &self.kind {
            What::Plain(n, _) => 4 * n.len(),
            What::Pattern(_) => 0,
        };
        let mut at = 0;
        let mut next = 0; // matches do not overlap
        while at < t.len() && stop.load(Ordering::Relaxed) == mine {
            let mut end = t.floor(at + BLOCK);
            if end < t.len() {
                let line = t.line_start(t.line_of(end));
                if line > at {
                    end = line;
                }
            }
            let s = t.slice(at..t.floor(end + over));
            let cut = end - at;
            let ok = match &self.kind {
                What::Plain(..) => {
                    let mut from = next.max(at) - at;
                    loop {
                        match self.first(&s, from) {
                            Some(r) if r.start < cut => {
                                from = r.end;
                                next = at + r.end;
                                if !f(at + r.start..at + r.end) {
                                    break false;
                                }
                            }
                            _ => break true,
                        }
                    }
                }
                What::Pattern(_) => {
                    let mut start = 0;
                    'lines: loop {
                        let stop = s[start..].find('\n').map_or(s.len(), |i| start + i);
                        let line = s[start..stop].trim_end_matches('\r');
                        for r in self.all(line) {
                            if !f(at + start + r.start..at + start + r.end) {
                                break 'lines false;
                            }
                        }
                        if stop >= s.len() {
                            break true;
                        }
                        start = stop + 1;
                    }
                }
            };
            if !ok {
                return;
            }
            at = end;
        }
    }

    /// What stands in for a match: `with`, or what it says to put there for a pattern.
    /// `line` is the line the match is on and `at` where.
    pub fn replacement(&self, line: &str, at: Range<usize>, with: &str) -> String {
        let What::Pattern(x) = &self.kind else {
            return with.to_string();
        };
        let groups = x.find(line, at.start).unwrap_or_default();
        let group = |n: usize| match groups.get(n) {
            Some(Some(r)) => &line[r.clone()],
            _ => "",
        };
        let mut out = String::new();
        let mut it = with.chars().peekable();
        while let Some(c) = it.next() {
            match (c, it.peek()) {
                ('$', Some(d)) if d.is_ascii_digit() => {
                    out.push_str(group(*d as usize - '0' as usize));
                    it.next();
                }
                ('$', Some('$')) | ('\\', Some('\\')) => {
                    out.push(c);
                    it.next();
                }
                ('\\', Some('n')) => {
                    out.push('\n');
                    it.next();
                }
                ('\\', Some('t')) => {
                    out.push('\t');
                    it.next();
                }
                _ => out.push(c),
            }
        }
        out
    }
}

/// `n` is lower case already.
fn find_caseless(s: &str, from: usize, n: &str) -> Option<usize> {
    if n.is_ascii() {
        let (b, n) = (s.as_bytes(), n.as_bytes());
        let (lo, up) = (n[0], n[0].to_ascii_uppercase());
        let last = b.len().checked_sub(n.len())?;
        let mut i = from;
        while i <= last {
            i += b[i..=last].iter().position(|&c| c == lo || c == up)?;
            if b[i..i + n.len()].eq_ignore_ascii_case(n) {
                return Some(i);
            }
            i += 1;
        }
        return None;
    }
    let first = n.chars().next()?;
    s[from..]
        .char_indices()
        .filter(|&(_, c)| lower(c) == first)
        .map(|(i, _)| from + i)
        .find(|&i| {
            let mut it = s[i..].chars().map(lower);
            n.chars().all(|c| it.next() == Some(c))
        })
}

/// What a search through a whole text found.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Found {
    /// The match to go to, and which one it is, from 0.
    pub at: Option<(Range<usize>, usize)>,
    pub total: usize,
    /// It was past the end (or the start) that it was found.
    pub wrapped: bool,
}

/// Counts the matches, and picks the first at or after `from`, or with `back` the last that
/// ends at or before it.
pub fn search(f: &Finder, t: &Text, from: usize, back: bool, stop: &AtomicU64, mine: u64) -> Found {
    let mut out = Found::default();
    let (mut first, mut last) = (None, None);
    f.each(t, stop, mine, |r| {
        let i = out.total;
        out.total += 1;
        if first.is_none() {
            first = Some((r.clone(), i));
        }
        if back {
            if r.end <= from {
                out.at = Some((r.clone(), i));
            }
        } else if out.at.is_none() && r.start >= from {
            out.at = Some((r.clone(), i));
        }
        last = Some((r, i));
        true
    });
    if out.at.is_none() {
        out.at = if back { last } else { first };
        out.wrapped = out.at.is_some();
    }
    out
}

/// The text with all matches replaced, and how many there were.
pub fn replace_all(f: &Finder, t: &Text, with: &str) -> (Text, usize) {
    let mut all = Vec::new();
    f.each(t, &AtomicU64::new(0), 0, |r| {
        all.push(r);
        true
    });
    let mut out = String::with_capacity(t.len());
    let mut at = 0;
    for r in &all {
        out.push_str(&t.slice(at..r.start));
        if matches!(f.kind, What::Pattern(_)) {
            let line = t.line_of(r.start);
            let start = t.line_start(line);
            let s = t.slice(start..t.line_end(line));
            out.push_str(&f.replacement(&s, r.start - start..r.end - start, with));
        } else {
            out.push_str(with);
        }
        at = r.end;
    }
    out.push_str(&t.slice(at..t.len()));
    (Text::from(out), all.len())
}

// --- Patterns -------------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Node {
    Char(char),
    Any,
    /// Ranges, and whether it is what they are not.
    Class(Vec<(char, char)>, bool),
    Start,
    End,
    /// A word's edge, or (`false`) not.
    Edge(bool),
    Group(Box<Node>, usize),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    /// At least, at most, as much as possible.
    Repeat(Box<Node>, usize, Option<usize>, bool),
}

#[derive(Clone, Debug)]
enum Op {
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Start,
    End,
    Edge(bool),
    Save(usize),
    /// Tries the first, then the second.
    Split(usize, usize),
    Jump(usize),
    Match,
}

pub struct Regex {
    ops: Vec<Op>,
    groups: usize,
    case: bool,
}

struct Parser<'a> {
    it: std::iter::Peekable<std::str::Chars<'a>>,
    groups: usize,
    /// Groups and repeats within others: each takes stack.
    depth: usize,
}

const DIGIT: &[(char, char)] = &[('0', '9')];
const SPACE: &[(char, char)] = &[(' ', ' '), ('\t', '\r'), ('\u{A0}', '\u{A0}')];
const WORD: &[(char, char)] = &[
    ('0', '9'),
    ('A', 'Z'),
    ('_', '_'),
    ('a', 'z'),
    ('\u{AA}', '\u{10FFFF}'),
];

impl Parser<'_> {
    fn deeper(&mut self) -> Result<(), &'static str> {
        self.depth += 1;
        if self.depth > 100 {
            return Err("The pattern is too long");
        }
        Ok(())
    }

    fn alt(&mut self) -> Result<Node, &'static str> {
        let mut v = vec![self.seq()?];
        while self.it.next_if_eq(&'|').is_some() {
            v.push(self.seq()?);
        }
        Ok(if v.len() == 1 {
            v.remove(0)
        } else {
            Node::Alt(v)
        })
    }

    fn seq(&mut self) -> Result<Node, &'static str> {
        let mut v = Vec::new();
        while let Some(&c) = self.it.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let n = self.atom()?;
            v.push(self.repeat(n)?);
        }
        Ok(Node::Seq(v))
    }

    fn number(&mut self) -> Option<usize> {
        let mut n = None;
        while let Some(c) = self.it.next_if(char::is_ascii_digit) {
            n = Some(n.unwrap_or(0) * 10 + (c as usize - '0' as usize));
            if n > Some(1000) {
                return None;
            }
        }
        n
    }

    fn repeat(&mut self, n: Node) -> Result<Node, &'static str> {
        let (min, max) = match self.it.peek() {
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('?') => (0, Some(1)),
            Some('{') => {
                self.it.next();
                let min = self.number().ok_or("A number belongs in { }")?;
                let max = if self.it.next_if_eq(&',').is_some() {
                    self.number()
                } else {
                    Some(min)
                };
                if self.it.peek() != Some(&'}') || max.is_some_and(|m| m < min) {
                    return Err("{ } is not complete");
                }
                (min, max)
            }
            _ => return Ok(n),
        };
        self.it.next();
        let greedy = self.it.next_if_eq(&'?').is_none();
        let n = Node::Repeat(Box::new(n), min, max, greedy);
        self.deeper()?;
        let n = self.repeat(n)?;
        self.depth -= 1;
        Ok(n)
    }

    fn atom(&mut self) -> Result<Node, &'static str> {
        Ok(match self.it.next().ok_or("The pattern is not complete")? {
            '.' => Node::Any,
            '^' => Node::Start,
            '$' => Node::End,
            '*' | '+' | '?' => return Err("Nothing to repeat before * + ?"),
            '(' => {
                let mut group = None;
                if self.it.next_if_eq(&'?').is_some() {
                    if self.it.next() != Some(':') {
                        return Err("(? ) is not supported");
                    }
                } else {
                    self.groups += 1;
                    group = Some(self.groups);
                }
                self.deeper()?;
                let n = self.alt()?;
                self.depth -= 1;
                if self.it.next() != Some(')') {
                    return Err("A ) is missing");
                }
                match group {
                    Some(g) => Node::Group(Box::new(n), g),
                    None => n,
                }
            }
            '[' => self.class()?,
            '\\' => match self.it.next().ok_or("The pattern ends in \\")? {
                'b' => Node::Edge(true),
                'B' => Node::Edge(false),
                c => match named(c) {
                    Some((r, not)) => Node::Class(r.to_vec(), not),
                    None => Node::Char(plain(c)),
                },
            },
            c => Node::Char(c),
        })
    }

    fn class(&mut self) -> Result<Node, &'static str> {
        let not = self.it.next_if_eq(&'^').is_some();
        let mut v: Vec<(char, char)> = Vec::new();
        let mut first = true;
        loop {
            let c = match self.it.next().ok_or("A ] is missing")? {
                ']' if !first => return Ok(Node::Class(v, not)),
                '\\' => {
                    let c = self.it.next().ok_or("A ] is missing")?;
                    match named(c) {
                        Some((r, false)) => {
                            v.extend_from_slice(r);
                            first = false;
                            continue;
                        }
                        Some((_, true)) => return Err("\\D \\W \\S do not go in [ ]"),
                        None => plain(c),
                    }
                }
                c => c,
            };
            first = false;
            let mut ahead = self.it.clone();
            if ahead.next() == Some('-') && ahead.next().is_some_and(|c| c != ']') {
                self.it.next();
                let mut to = self.it.next().unwrap_or(c);
                if to == '\\' {
                    to = plain(self.it.next().ok_or("A ] is missing")?);
                }
                if to < c {
                    return Err("A range in [ ] is the wrong way round");
                }
                v.push((c, to));
            } else {
                v.push((c, c));
            }
        }
    }
}

fn named(c: char) -> Option<(&'static [(char, char)], bool)> {
    Some(match c {
        'd' => (DIGIT, false),
        'D' => (DIGIT, true),
        's' => (SPACE, false),
        'S' => (SPACE, true),
        'w' => (WORD, false),
        'W' => (WORD, true),
        _ => return None,
    })
}

fn plain(c: char) -> char {
    match c {
        't' => '\t',
        'r' => '\r',
        'n' => '\n',
        c => c,
    }
}

impl Regex {
    pub fn new(pattern: &str, case: bool) -> Result<Self, &'static str> {
        let mut p = Parser {
            it: pattern.chars().peekable(),
            groups: 0,
            depth: 0,
        };
        let n = p.alt()?;
        if p.it.next().is_some() {
            return Err("A ) has no ( before it");
        }
        let mut x = Self {
            ops: Vec::new(),
            groups: p.groups + 1,
            case,
        };
        x.ops.push(Op::Save(0));
        x.compile(&n, &mut 0)?;
        x.ops.push(Op::Save(1));
        x.ops.push(Op::Match);
        Ok(x)
    }

    fn compile(&mut self, n: &Node, steps: &mut usize) -> Result<(), &'static str> {
        // Nothing, a thousand times a thousand times, is also much.
        *steps += 1;
        if self.ops.len() > 20_000 || *steps > 100_000 {
            return Err("The pattern is too long");
        }
        let fold = |c: char| if self.case { c } else { lower(c) };
        match n {
            Node::Char(c) => self.ops.push(Op::Char(fold(*c))),
            Node::Any => self.ops.push(Op::Any),
            Node::Class(v, not) => self.ops.push(Op::Class(v.clone(), *not)),
            Node::Start => self.ops.push(Op::Start),
            Node::End => self.ops.push(Op::End),
            Node::Edge(b) => self.ops.push(Op::Edge(*b)),
            Node::Group(n, g) => {
                self.ops.push(Op::Save(2 * g));
                self.compile(n, steps)?;
                self.ops.push(Op::Save(2 * g + 1));
            }
            Node::Seq(v) => {
                for n in v {
                    self.compile(n, steps)?;
                }
            }
            Node::Alt(v) => {
                let mut jumps = Vec::new();
                for (i, n) in v.iter().enumerate() {
                    if i + 1 == v.len() {
                        self.compile(n, steps)?;
                        break;
                    }
                    let split = self.ops.len();
                    self.ops.push(Op::Jump(0));
                    self.compile(n, steps)?;
                    jumps.push(self.ops.len());
                    self.ops.push(Op::Jump(0));
                    self.ops[split] = Op::Split(split + 1, self.ops.len());
                }
                for j in jumps {
                    self.ops[j] = Op::Jump(self.ops.len());
                }
            }
            Node::Repeat(n, min, max, greedy) => {
                for _ in 0..*min {
                    self.compile(n, steps)?;
                }
                let order = |a, b| {
                    if *greedy {
                        Op::Split(a, b)
                    } else {
                        Op::Split(b, a)
                    }
                };
                match max {
                    None => {
                        let split = self.ops.len();
                        self.ops.push(Op::Jump(0));
                        self.compile(n, steps)?;
                        self.ops.push(Op::Jump(split));
                        self.ops[split] = order(split + 1, self.ops.len());
                    }
                    Some(max) => {
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            splits.push(self.ops.len());
                            self.ops.push(Op::Jump(0));
                            self.compile(n, steps)?;
                        }
                        for s in splits {
                            self.ops[s] = order(s + 1, self.ops.len());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The first match from byte `from` on: the whole of it, then its groups.
    pub fn find(&self, s: &str, from: usize) -> Option<Groups> {
        type Slots = Vec<usize>;
        const NONE: usize = usize::MAX;
        struct Run<'a> {
            x: &'a Regex,
            seen: Vec<u32>,
            round: u32,
            list: Vec<(usize, Slots)>,
            /// What [`Run::add`] has yet to do, the next last.
            to_do: Vec<Do>,
        }
        enum Do {
            Follow(usize),
            /// A slot is again what it was.
            Back(usize, usize),
        }
        impl Run<'_> {
            /// Follows a thread up to where it needs a character.
            fn add(
                &mut self,
                pc: usize,
                at: usize,
                prev: Option<char>,
                next: Option<char>,
                slots: &mut Slots,
            ) {
                let x = self.x;
                self.to_do.push(Do::Follow(pc));
                while let Some(what) = self.to_do.pop() {
                    let pc = match what {
                        Do::Follow(pc) => pc,
                        Do::Back(i, old) => {
                            slots[i] = old;
                            continue;
                        }
                    };
                    if self.seen[pc] == self.round {
                        continue;
                    }
                    self.seen[pc] = self.round;
                    let go = match &x.ops[pc] {
                        Op::Jump(to) => {
                            self.to_do.push(Do::Follow(*to));
                            false
                        }
                        Op::Split(a, b) => {
                            self.to_do.extend([Do::Follow(*b), Do::Follow(*a)]);
                            false
                        }
                        Op::Save(i) => {
                            let old = std::mem::replace(&mut slots[*i], at);
                            self.to_do.push(Do::Back(*i, old));
                            true
                        }
                        Op::Start => prev.is_none(),
                        Op::End => next.is_none(),
                        Op::Edge(b) => {
                            (prev.is_some_and(is_word) != next.is_some_and(is_word)) == *b
                        }
                        _ => {
                            self.list.push((pc, slots.clone()));
                            false
                        }
                    };
                    if go {
                        self.to_do.push(Do::Follow(pc + 1));
                    }
                }
            }
        }
        let mut run = Run {
            x: self,
            seen: vec![0; self.ops.len()],
            round: 0,
            list: Vec::new(),
            to_do: Vec::new(),
        };
        let mut best: Option<Slots> = None;
        let mut prev = s[..from].chars().next_back();
        let mut it = s[from..].char_indices();
        let mut now: Vec<(usize, Slots)> = Vec::new();
        let mut blank = vec![NONE; 2 * self.groups];
        let mut ch = it.next();
        let mut at = from;
        // The threads that begin here come after those that began earlier.
        run.round = 1;
        run.add(0, at, prev, ch.map(|c| c.1), &mut blank);
        std::mem::swap(&mut now, &mut run.list);
        loop {
            let Some((_, c)) = ch else {
                // The end: whoever is done is done.
                if let Some((_, s)) = now
                    .iter()
                    .find(|(pc, _)| matches!(self.ops[*pc], Op::Match))
                {
                    best = Some(s.clone());
                }
                break;
            };
            let folded = if self.case { c } else { lower(c) };
            ch = it.next();
            let after = at + c.len_utf8();
            run.round += 1;
            for (pc, mut slots) in now.drain(..) {
                let step = match &self.ops[pc] {
                    Op::Match => {
                        best = Some(slots);
                        break; // the threads behind it matter less
                    }
                    Op::Char(want) => *want == folded,
                    Op::Any => true,
                    Op::Class(v, not) => {
                        let within = |c: char| v.iter().any(|&(a, b)| (a..=b).contains(&c));
                        let up = c.to_uppercase().next().unwrap_or(c);
                        (within(c) || !self.case && (within(folded) || within(up))) != *not
                    }
                    _ => false,
                };
                if step {
                    run.add(pc + 1, after, Some(c), ch.map(|c| c.1), &mut slots);
                }
            }
            (prev, at) = (Some(c), after);
            if best.is_none() {
                run.add(0, at, prev, ch.map(|c| c.1), &mut blank);
            }
            std::mem::swap(&mut now, &mut run.list);
            run.list.clear();
            if now.is_empty() && best.is_some() {
                break;
            }
        }
        let best = best?;
        Some(
            best.chunks(2)
                .map(|p| (p[0] != NONE && p[1] != NONE).then(|| p[0]..p[1]))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str, how: &str) -> Finder {
        Finder::new(&Query {
            text: text.into(),
            case: how.contains('c'),
            word: how.contains('w'),
            regex: how.contains('r'),
        })
        .unwrap()
    }

    fn hits<'a>(f: &Finder, s: &'a str) -> Vec<&'a str> {
        f.all(s).into_iter().map(|r| &s[r]).collect()
    }

    #[test]
    fn plain() {
        assert_eq!(hits(&q("the", ""), "The other the"), ["The", "the", "the"]);
        assert_eq!(hits(&q("the", "c"), "The other the"), ["the", "the"]);
        assert_eq!(hits(&q("the", "w"), "The other the"), ["The", "the"]);
        assert_eq!(hits(&q("é", ""), "É é e"), ["É", "é"]);
        assert_eq!(hits(&q("aa", ""), "aaaa"), ["aa", "aa"]);
        assert!(hits(&q("", ""), "abc").is_empty());
        assert!(hits(&q("abc", ""), "ab").is_empty());
    }

    #[test]
    fn patterns() {
        let one = |p: &str, s: &str| hits(&q(p, "r"), s).join("|");
        assert_eq!(one(r"\d+", "a1 b22 c"), "1|22");
        assert_eq!(one("a.c", "abc a-c ac"), "abc|a-c");
        assert_eq!(one("^x|y$", "xx yy"), "x|y");
        assert_eq!(one("[a-c]+", "abcd CAB"), "abc|CAB");
        assert_eq!(one("[^ ]+", "ab cd"), "ab|cd");
        assert_eq!(one("<.+?>", "<a><b>"), "<a>|<b>");
        assert_eq!(one("<.+>", "<a><b>"), "<a><b>");
        assert_eq!(one("(foo|foobar)x?", "foobar"), "foo");
        assert_eq!(one("a{2,3}", "a aa aaaa"), "aa|aaa");
        assert_eq!(one(r"\bcat\b", "cat scatter cat"), "cat|cat");
        assert_eq!(
            one(r"\w+@\w+\.\w{2,}", "mail bob@site.org now"),
            "bob@site.org"
        );
        assert_eq!(one(r"a\.b", "a.b axb"), "a.b");
        assert_eq!(one("[]x]", "]x"), "]|x");
        assert_eq!(one("x*", "axxb"), "xx"); // what is empty is no match
        // A classic that takes others forever.
        let s = "a".repeat(200);
        assert_eq!(one("(a*)*b", &s), "");
        for bad in ["(", ")", "*a", "[a", "a{x}", r"\", "[z-a]"] {
            let e = Finder::new(&Query {
                text: bad.into(),
                regex: true,
                ..Query::default()
            });
            assert!(e.is_err(), "{bad}");
        }
    }

    #[test]
    fn replacing() {
        let t = Text::from("cat hat\r\ncat");
        let (r, n) = replace_all(&q("cat", ""), &t, "dog$1");
        assert_eq!((r.slice(0..r.len()).as_str(), n), ("dog$1 hat\r\ndog$1", 2));
        let t = Text::from("John Smith\r\nAda Lovelace");
        let (r, n) = replace_all(&q(r"^(\w+) (\w+)$", "r"), &t, r"$2, $1\t$$");
        assert_eq!(r.slice(0..r.len()), "Smith, John\t$\r\nLovelace, Ada\t$");
        assert_eq!(n, 2);
    }

    #[test]
    fn searching() {
        let t = Text::from("a b a b a");
        let f = q("a", "");
        let go = |from, back| search(&f, &t, from, back, &AtomicU64::new(0), 0);
        assert_eq!(go(1, false).at, Some((4..5, 1)));
        assert_eq!(go(4, true).at, Some((0..1, 0)));
        assert_eq!(go(9, false).at, Some((0..1, 0)));
        assert!(go(9, false).wrapped);
        assert_eq!(go(0, true).at, Some((8..9, 2)));
        assert_eq!(go(0, false).total, 3);
    }

    /// Matches across the places where the text is cut are found, once each.
    #[test]
    fn across_blocks() {
        let mut s = "x".repeat(900_000); // one line, so it is cut anywhere
        for i in [0, 262_140, 262_144, 524_286, 786_430, 899_990] {
            s.replace_range(i..i + 4, "nén");
        }
        let t = Text::from(s.as_str());
        let mut n = 0;
        q("N\u{c9}", "").each(&t, &AtomicU64::new(0), 0, |r| {
            assert_eq!(t.slice(r), "né");
            n += 1;
            true
        });
        assert_eq!(n, 6);
    }

    /// Any pattern, for any text: no more than the line's length times the pattern's.
    #[test]
    fn odd_patterns_do_no_harm() {
        use crate::fuzz::{Rng, rounds};
        let pieces = [
            "a", "b", "é", "İ", ".", "*", "+", "?", "{2,3}", "{0}", "{1000}", "{0,}", "(", ")",
            "(?:", "|", "[", "]", "^", "$", r"\b", r"\B", r"\d", r"\W", r"\", "-", "[^a-c]", "x?",
        ];
        for seed in 0..rounds(400) {
            let mut g = Rng::new(seed);
            let p = g.text(&pieces, 10);
            let how = ["", "c", "w", "r", "rc", "rw"][g.below(6)];
            let f = Finder::new(&Query {
                text: p.clone(),
                case: how.contains('c'),
                word: how.contains('w'),
                regex: how.contains('r'),
            });
            let Ok(f) = f else { continue };
            let s = g.text(&["a", "b", "ab", "É", "i", " ", "\n", "\r\n", "x-1"], 30);
            let t = Text::from(s.as_str());
            let mut n = 0;
            let mut end = 0;
            f.each(&t, &AtomicU64::new(0), 0, |r| {
                assert!(r.start >= end && r.end > r.start && s.get(r.clone()).is_some());
                (n, end) = (n + 1, r.end);
                true
            });
            assert_eq!(
                search(
                    &f,
                    &t,
                    g.below(s.len() + 1),
                    n % 2 == 0,
                    &AtomicU64::new(0),
                    0
                )
                .total,
                n
            );
            let (_, m) = replace_all(&f, &t, r"<$0$1\n$$");
            assert_eq!(n, m, "{p} {s}");
            if how.contains('r') {
                // What is replaced by itself stays.
                let (same, _) = replace_all(&f, &t, "$0");
                assert_eq!(same.slice(0..same.len()), s, "{p}");
            }
        }
    }

    /// As long as anyone can paste one, on as little stack as a window has.
    #[test]
    fn long_patterns_do_no_harm() {
        let small = std::thread::Builder::new().stack_size(512 * 1024);
        let go = small.spawn(|| {
            for (p, n) in [
                ("(", 50_000),
                ("(?:", 50_000),
                ("a?", 9_000),
                ("a??", 9_000),
                ("a*", 9_000),
                ("a|", 9_000),
                ("(", 90),
                ("()", 6_000),
                ("{0,1}", 9_000),
                ("*", 9_000),
                (r"\b", 9_000),
                ("(?:){1000}", 1),
                ("{1000}", 9),
            ] {
                for start in ["", "a", "(?:)", "[a"] {
                    let text = format!("{start}{}", p.repeat(n));
                    let q = |text: String| {
                        Finder::new(&Query {
                            text,
                            regex: true,
                            ..Query::default()
                        })
                    };
                    if let Ok(f) = q(text) {
                        f.all("a b aa");
                    }
                }
            }
        });
        go.unwrap().join().unwrap();
    }
}
