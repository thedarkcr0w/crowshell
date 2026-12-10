//! What models write (a little Markdown: bold, lists, headings, code) as lines of words to
//! draw.

use std::cell::RefCell;
use std::collections::HashMap;

use crow_render::{Align, Color, Rect, Renderer, TextStyle, WEIGHT_NORMAL, WEIGHT_SEMIBOLD};
use crow_theme::{FONT, MUTED, TEXT};
use crow_ui::app::{Ui, utf16};

/// Between lines, and between paragraphs.
const LINE: f32 = 21.0;
const GAP: f32 = 8.0;
const CODE_PAD: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Face {
    Plain,
    Bold,
    Code,
}

#[derive(Clone, PartialEq, Debug)]
struct Span {
    face: Face,
    text: String,
}

#[derive(Clone, PartialEq, Debug)]
enum Block {
    Text(Vec<Span>),
    /// How deep it is, its mark ("1." or a dot), and what it says.
    Item(u32, String, Vec<Span>),
    Code(Vec<String>),
}

/// `**bold**`, `` `code` ``, `[text](address)`; single stars are left out (pure; unit
/// tested).
fn spans(line: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut bold = false;
    let mut add = |face, text: &str| {
        if text.is_empty() {
            return;
        }
        match out.last_mut() {
            Some(s) if s.face == face => s.text.push_str(text),
            _ => out.push(Span {
                face,
                text: text.into(),
            }),
        }
    };
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let face = if bold { Face::Bold } else { Face::Plain };
        if rest.starts_with("**") {
            bold = !bold;
            rest = &rest[2..];
        } else if c == '`'
            && let Some(end) = rest[1..].find('`')
        {
            add(Face::Code, &rest[1..1 + end]);
            rest = &rest[end + 2..];
        } else if c == '['
            && let Some(mid) = rest.find("](")
            && let Some(end) = rest[mid..].find(')')
        {
            add(face, &rest[1..mid]);
            rest = &rest[mid + end + 1..];
        } else if c == '*'
            && !(rest[1..].starts_with(' ') && line[..line.len() - rest.len()].ends_with([' ']))
        {
            rest = &rest[1..]; // of *this* kind
        } else {
            let n = rest[c.len_utf8()..]
                .find(['*', '_', '`', '['])
                .map_or(rest.len(), |i| i + c.len_utf8());
            add(face, &rest[..n]);
            rest = &rest[n..];
        }
    }
    out
}

/// The mark of a list's line, and what follows it.
fn item(line: &str) -> Option<(u32, String, &str)> {
    let deep = line.len() - line.trim_start().len();
    let t = line.trim_start();
    for mark in ["- ", "* ", "+ ", "\u{2022} "] {
        if let Some(rest) = t.strip_prefix(mark) {
            return Some(((deep / 2) as u32, "\u{2022}".into(), rest));
        }
    }
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    let rest = t
        .get(digits..)?
        .strip_prefix(['.', ')'])?
        .strip_prefix(' ')?;
    ((1..4).contains(&digits)).then(|| ((deep / 2) as u32, format!("{}.", &t[..digits]), rest))
}

fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut para: Vec<Span> = Vec::new();
    let mut code: Option<Vec<String>> = None;
    let flush = |para: &mut Vec<Span>, out: &mut Vec<Block>| {
        if !para.is_empty() {
            out.push(Block::Text(std::mem::take(para)));
        }
    };
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            match code.take() {
                Some(c) => out.push(Block::Code(c)),
                None => {
                    flush(&mut para, &mut out);
                    code = Some(Vec::new());
                }
            }
            continue;
        }
        if let Some(c) = &mut code {
            c.push(line.replace('\t', "    "));
            continue;
        }
        let t = line.trim();
        if t.is_empty() || t.chars().all(|c| c == '-') {
            flush(&mut para, &mut out);
        } else if let Some((deep, mark, rest)) = item(line) {
            flush(&mut para, &mut out);
            out.push(Block::Item(deep.min(3), mark, spans(rest)));
        } else if t.starts_with('#') {
            flush(&mut para, &mut out);
            let t = t.trim_start_matches('#').trim().replace("**", "");
            out.push(Block::Text(vec![Span {
                face: Face::Bold,
                text: t,
            }]));
        } else {
            if !para.is_empty() {
                para.push(Span {
                    face: Face::Plain,
                    text: " ".into(),
                });
            }
            para.extend(spans(t));
        }
    }
    if let Some(c) = code {
        out.push(Block::Code(c));
    }
    flush(&mut para, &mut out);
    out
}

/// How text looks, and how wide words are.
pub struct Looks {
    plain: TextStyle,
    bold: TextStyle,
    code: TextStyle,
    widths: RefCell<HashMap<(Face, String), f32>>,
}

impl Looks {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        const MONO: &str = "Cascadia Mono";
        let s = |font, size, weight| {
            r.text_style(font, size, weight, Align::Leading)?
                .untrimmed()
        };
        Ok(Self {
            plain: s(FONT, 13.5, WEIGHT_NORMAL)?,
            bold: s(FONT, 13.5, WEIGHT_SEMIBOLD)?,
            code: s(MONO, 12.0, WEIGHT_NORMAL)?,
            widths: RefCell::default(),
        })
    }

    fn style(&self, f: Face) -> &TextStyle {
        match f {
            Face::Plain => &self.plain,
            Face::Bold => &self.bold,
            Face::Code => &self.code,
        }
    }

    fn width(&self, r: &Renderer, face: Face, text: &str) -> f32 {
        let mut widths = self.widths.borrow_mut();
        if let Some(w) = widths.get(&(face, text.to_string())) {
            return *w;
        }
        if widths.len() > 8000 {
            widths.clear();
        }
        let w = r.measure(&utf16(text), self.style(face));
        widths.insert((face, text.to_string()), w);
        w
    }
}

struct Run {
    x: f32,
    y: f32,
    w: f32,
    face: Face,
    text: String,
    quiet: bool,
}

/// A text laid out in a width.
pub struct Rich {
    runs: Vec<Run>,
    /// The plates behind code.
    plates: Vec<Rect>,
    pub height: f32,
    /// What it was laid out for.
    of: (String, u32),
}

/// Words with the space after them.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive(' ')
}

impl Rich {
    /// Lays a text out, unless it is laid out already.
    pub fn fresh<'a>(
        kept: &'a mut Option<Rich>,
        text: &str,
        width: f32,
        l: &Looks,
        r: &Renderer,
    ) -> &'a Rich {
        let of = (text.len(), width.to_bits());
        if kept
            .as_ref()
            .is_some_and(|k| (k.of.0.len(), k.of.1) != of || k.of.0 != text)
        {
            *kept = None;
        }
        kept.get_or_insert_with(|| Self::new(text, width, l, r))
    }

    pub fn new(text: &str, width: f32, l: &Looks, r: &Renderer) -> Self {
        let mut out = Self {
            runs: Vec::new(),
            plates: Vec::new(),
            height: 0.0,
            of: (text.to_string(), width.to_bits()),
        };
        let all = blocks(text);
        for (i, b) in all.iter().enumerate() {
            if i > 0 {
                let list = matches!(b, Block::Item(..)) && matches!(all[i - 1], Block::Item(..));
                out.height += if list { 2.0 } else { GAP };
            }
            match b {
                Block::Text(s) => out.flow(s, 0.0, width, l, r),
                Block::Item(deep, mark, s) => {
                    let x = *deep as f32 * 16.0;
                    out.runs.push(Run {
                        x: x + 2.0,
                        y: out.height,
                        w: 22.0,
                        face: Face::Plain,
                        text: mark.clone(),
                        quiet: true,
                    });
                    out.flow(s, x + 22.0, width, l, r);
                }
                Block::Code(lines) => {
                    let top = out.height;
                    out.height += CODE_PAD - 2.0;
                    for line in lines {
                        let s = [Span {
                            face: Face::Code,
                            text: line.clone(),
                        }];
                        match line.is_empty() {
                            true => out.height += LINE,
                            false => {
                                out.flow(&s, CODE_PAD, width - CODE_PAD, l, r);
                            }
                        }
                    }
                    out.height += CODE_PAD - 2.0;
                    out.plates
                        .push(Rect::new(0.0, top, width, out.height - top));
                }
            }
        }
        out
    }

    /// Words from `x` on, in lines that end at `right`.
    fn flow(&mut self, spans: &[Span], left: f32, right: f32, l: &Looks, r: &Renderer) {
        let mut x = left;
        let mut begun = false;
        for s in spans {
            // The plate around code is wider than it.
            let chip = match s.face {
                Face::Code if left != CODE_PAD => 4.0,
                _ => 0.0,
            };
            x += chip;
            for word in words(&s.text) {
                let bare = word.trim_end_matches(' ');
                let w = l.width(r, s.face, bare);
                if x + w > right && x > left {
                    self.height += LINE;
                    x = left;
                }
                // A space at the beginning of a line (but not of code).
                if bare.is_empty() && x == left && begun && s.face != Face::Code {
                    continue;
                }
                begun = true;
                if w > right - left {
                    // Longer than a line: in pieces.
                    let mut piece = String::new();
                    for c in bare.chars() {
                        piece.push(c);
                        let pw = r.measure(&utf16(&piece), l.style(s.face));
                        if x + pw > right && piece.chars().count() > 1 {
                            piece.pop();
                            self.run(x, right - x, s.face, std::mem::take(&mut piece));
                            self.height += LINE;
                            x = left;
                            piece.push(c);
                        }
                    }
                    let pw = r.measure(&utf16(&piece), l.style(s.face));
                    self.run(x, pw, s.face, piece);
                    x += pw;
                    continue;
                }
                let wide = match word.len() > bare.len() {
                    // The space is measured with something on both sides.
                    true => w + l.width(r, s.face, "a a") - l.width(r, s.face, "aa"),
                    false => w,
                };
                if !bare.is_empty() {
                    self.run(x, w, s.face, bare.to_string());
                }
                x += wide;
            }
            x += chip;
        }
        self.height += LINE;
    }

    fn run(&mut self, x: f32, w: f32, face: Face, text: String) {
        let y = self.height;
        // Words side by side that look the same are drawn one by one all the same: where a
        // word is, is what was measured.
        self.runs.push(Run {
            x,
            y,
            w,
            face,
            text,
            quiet: false,
        });
    }

    /// Draws it at a place; what is out of `view` is left out.
    pub fn draw(&self, ui: &mut Ui<'_, '_>, l: &Looks, x: f32, y: f32, view: Rect) {
        for p in &self.plates {
            let at = Rect::new(x + p.x, y + p.y, p.w, p.h);
            if at.bottom() > view.y && at.y < view.bottom() {
                ui.c.fill_round_rect(at, 8.0, Color::rgba(0, 0, 0, 0.28));
            }
        }
        for r in &self.runs {
            let at = Rect::new(x + r.x, y + r.y, r.w + 6.0, LINE);
            if at.bottom() < view.y || at.y > view.bottom() {
                continue;
            }
            let in_plate = || self.plates.iter().any(|p| r.y >= p.y && r.y < p.bottom());
            if r.face == Face::Code && !in_plate() {
                let chip = Rect::new(at.x - 3.0, at.y + 2.0, r.w + 6.0, LINE - 3.0);
                ui.c.fill_round_rect(chip, 4.0, Color::rgba(255, 255, 255, 0.10));
            }
            let color = if r.quiet { MUTED } else { TEXT };
            ui.text(&r.text, l.style(r.face), at, color);
        }
    }

    /// How wide its widest line is.
    pub fn widest(&self) -> f32 {
        self.runs.iter().map(|r| r.x + r.w).fold(0.0, f32::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(s: &[Span]) -> String {
        s.iter()
            .map(|s| match s.face {
                Face::Plain => s.text.clone(),
                Face::Bold => format!("<b>{}</b>", s.text),
                Face::Code => format!("<c>{}</c>", s.text),
            })
            .collect()
    }

    #[test]
    fn reads_marks() {
        let p = |s: &str| plain(&spans(s));
        assert_eq!(p("a **b c** d"), "a <b>b c</b> d");
        assert_eq!(p("use `ipconfig /all` now"), "use <c>ipconfig /all</c> now");
        assert_eq!(p("see [the page](https://x.y/z)."), "see the page.");
        assert_eq!(p("so *very* nice, 2 * 3"), "so very nice, 2 * 3");
        assert_eq!(p("a_b_c.exe ` [x"), "a_b_c.exe ` [x");
        // What is not finished yet, while it streams in.
        assert_eq!(p("a **b"), "a <b>b</b>");
        assert_eq!(p("é **ü"), "é <b>ü</b>");
        assert_eq!(p(""), "");
    }

    #[test]
    fn reads_blocks() {
        let b = blocks(
            "# Title\nOne\ntwo\n\n- first\n  - second **x**\n1. third\n```sh\na\tb\n\n```\nend",
        );
        assert_eq!(b.len(), 7, "{b:?}");
        assert!(matches!(&b[0], Block::Text(s) if plain(s) == "<b>Title</b>"));
        assert!(matches!(&b[1], Block::Text(s) if plain(s).trim() == "One two"));
        assert!(matches!(&b[2], Block::Item(0, m, _) if m == "\u{2022}"));
        assert!(matches!(&b[3], Block::Item(1, _, s) if plain(s) == "second <b>x</b>"));
        assert!(matches!(&b[4], Block::Item(0, m, _) if m == "1."));
        assert_eq!(b[5], Block::Code(vec!["a    b".into(), String::new()]));
        // Code that does not end yet.
        assert!(matches!(&blocks("```\nx")[0], Block::Code(c) if c[0] == "x"));
        assert_eq!(item("2024 was"), None);
    }

    #[test]
    fn wraps() {
        let r = Renderer::new().unwrap();
        let l = Looks::new(&r).unwrap();
        let text = "word ".repeat(60) + &"x".repeat(300);
        let a = Rich::new(&text, 300.0, &l, &r);
        assert!(a.widest() <= 301.0, "{}", a.widest());
        assert!(a.height > LINE * 5.0);
        let mut kept = Some(a);
        let h = Rich::fresh(&mut kept, &text, 300.0, &l, &r).height;
        assert!(Rich::fresh(&mut kept, &text, 600.0, &l, &r).height < h);
        assert_eq!(Rich::new("", 100.0, &l, &r).height, 0.0);
    }
}
