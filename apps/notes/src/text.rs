//! A note's text laid out, a paragraph at a time: those that did not change are not laid out
//! again. Positions are UTF-16 units, places DIPs from the text's top left.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crow_render::{
    Align, Canvas, Color, Looks, Rect, Renderer, TextBlock, TextStyle, WEIGHT_NORMAL,
    WEIGHT_SEMIBOLD,
};
use crow_theme::{FONT, FONT_ICONS};

use crate::edit::{self, Edit, Line, List, Look, STRIKE, Side, UNDERLINE};
use crate::paper::{Paper, Pixels};

/// What notes can be written in, where it is installed. Windows 7's was the first.
const FONTS: [&str; 7] = [
    "Segoe Print",
    "Ink Free",
    "Segoe Script",
    "Comic Sans MS",
    "Segoe UI",
    "Georgia",
    "Consolas",
];

/// What drawing needs: one for all notes.
pub struct Kit {
    pub r: Renderer,
    styles: RefCell<HashMap<(String, u32, u8), Rc<TextStyle>>>,
    fonts: Vec<&'static str>,
}

const PLAIN: u8 = 0;
const WRAPPED: u8 = 1;
const CENTER: u8 = 2;
const STRONG: u8 = 4;

impl Kit {
    pub fn new() -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        let fonts = FONTS.into_iter().filter(|f| r.has_font(f)).collect();
        Ok(Self {
            r,
            styles: Default::default(),
            fonts,
        })
    }

    pub fn fonts(&self) -> &[&'static str] {
        &self.fonts
    }

    /// What a note is written in that names no font.
    pub fn font(&self) -> &'static str {
        self.fonts.first().copied().unwrap_or(FONT)
    }

    fn style(&self, font: &str, size: f32, kind: u8) -> Option<Rc<TextStyle>> {
        let key = (font.to_string(), (size * 10.0).round() as u32, kind);
        if let Some(s) = self.styles.borrow().get(&key) {
            return Some(s.clone());
        }
        let weight = if kind & STRONG != 0 {
            WEIGHT_SEMIBOLD
        } else {
            WEIGHT_NORMAL
        };
        let align = if kind & CENTER != 0 {
            Align::Center
        } else {
            Align::Leading
        };
        let s = self
            .r
            .text_style(font, size, weight, align)
            .and_then(|s| {
                if kind & WRAPPED != 0 {
                    s.untrimmed()?.wrapped()
                } else {
                    Ok(s)
                }
            })
            .inspect_err(|e| eprintln!("text style: {e}"))
            .ok()?;
        let s = Rc::new(s);
        self.styles.borrow_mut().insert(key, s.clone());
        Some(s)
    }

    fn put(&self, c: &mut Canvas<'_>, s: &str, style: Option<Rc<TextStyle>>, r: Rect, ink: Color) {
        if let Some(st) = style {
            c.text(&s.encode_utf16().collect::<Vec<u16>>(), &st, r, ink);
        }
    }

    /// Words of ours (not the user's).
    pub fn label(&self, c: &mut Canvas<'_>, s: &str, size: f32, r: Rect, ink: Color) {
        self.put(c, s, self.style(FONT, size, PLAIN), r, ink);
    }

    /// What is on a button.
    pub fn button(&self, c: &mut Canvas<'_>, s: &str, size: f32, r: Rect, ink: Color) {
        self.put(c, s, self.style(FONT, size, CENTER | STRONG), r, ink);
    }

    pub fn glyph(&self, c: &mut Canvas<'_>, g: char, size: f32, r: Rect, ink: Color) {
        let mut b = [0; 4];
        self.put(
            c,
            g.encode_utf8(&mut b),
            self.style(FONT_ICONS, size, CENTER),
            r,
            ink,
        );
    }

    pub fn width(&self, s: &str, size: f32) -> f32 {
        let t: Vec<u16> = s.encode_utf16().collect();
        self.style(FONT, size, PLAIN)
            .map_or(0.0, |st| self.r.measure(&t, &st))
    }
}

struct Para {
    /// Its units, without the line's end.
    from: usize,
    to: usize,
    y: f32,
    h: f32,
    /// How far it is indented.
    x: f32,
    line: Line,
    block: Rc<TextBlock>,
    marker: Option<Rc<TextBlock>>,
    links: Vec<(usize, usize)>,
    key: u64,
}

/// A paragraph as it was laid out before.
type Old = HashMap<u64, (Rc<TextBlock>, f32)>;

#[derive(Default)]
pub struct Laid {
    paras: Vec<Para>,
    height: f32,
    /// The size of a tick box.
    tick: f32,
}

/// Units that look the same, in the user's looks and ours.
fn parts(
    looks: &[Look],
    size: f32,
    links: &[(usize, usize)],
    struck: bool,
) -> Vec<(usize, usize, Looks)> {
    let mut v = Vec::new();
    let mut at = 0;
    while at < looks.len() {
        let linked = |i: usize| links.iter().any(|(a, b)| (*a..*b).contains(&i));
        let (look, link) = (looks[at], linked(at));
        let mut end = at + 1;
        while end < looks.len() && looks[end] == look && linked(end) == link {
            end += 1;
        }
        let l = Looks {
            bold: look.has(edit::BOLD),
            italic: look.has(edit::ITALIC),
            underline: look.has(UNDERLINE) || link,
            strike: look.has(STRIKE) || struck,
            size: (look.step != 0).then(|| look.size(size)),
        };
        if l != Looks::default() {
            v.push((at, end, l));
        }
        at = end;
    }
    v
}

/// Between a list's marker and its text.
fn marker_gap(size: f32) -> f32 {
    (size * 0.40).round()
}

impl Laid {
    /// Lays out a note's text in `width`. What is the same as in `before` is taken from it.
    pub fn new(kit: &Kit, e: &Edit, font: &str, size: f32, width: f32, before: &Laid) -> Self {
        let old: Old = before
            .paras
            .iter()
            .map(|p| (p.key, (p.block.clone(), p.h)))
            .collect();
        let mut laid = Laid {
            tick: (size * 0.86).round(),
            ..Default::default()
        };
        let Some(style) = kit.style(font, size, WRAPPED) else {
            return laid;
        };
        let (text, looks) = (e.units(), e.looks());
        let markers: Vec<Option<String>> = (0..e.lines().len()).map(|i| e.marker(i)).collect();
        // All of them are as far in, so that the texts begin below each other.
        let unit = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let widest = markers
            .iter()
            .flatten()
            .map(|m| kit.r.measure(&unit(m), &style))
            .fold(laid.tick, f32::max);
        let indent = (widest + marker_gap(size)).max(size * 1.35).ceil();

        let (mut from, mut y) = (0, 0.0);
        for (i, line) in e.lines().iter().enumerate() {
            let end = text[from..].iter().position(|u| *u == b'\n'.into());
            let to = end.map_or(text.len(), |n| from + n);
            let x = if line.list == List::None { 0.0 } else { indent };
            let room = (width - x).max(size);
            let done = line.list == List::Check(true);
            let shown = edit::shown(&text[from..to], &looks[from..to]);
            let links = edit::links(&shown);
            let key = {
                let mut h = DefaultHasher::new();
                (&shown, &looks[from..to], line.side, line.space, done).hash(&mut h);
                (font, size.to_bits(), room.to_bits()).hash(&mut h);
                // An empty one is as high as what is written in it next.
                if from == to {
                    looks.get(from.wrapping_sub(1)).hash(&mut h);
                }
                h.finish()
            };
            let align = match line.side {
                Side::Left => Align::Leading,
                Side::Center => Align::Center,
                Side::Right => Align::Trailing,
            };
            let spacing = 1.0 + 0.5 * f32::from(line.space);
            let made = old.get(&key).cloned().or_else(|| {
                let style = match looks.get(from.wrapping_sub(1)) {
                    Some(l) if from == to && l.step != 0 => {
                        kit.style(font, l.size(size), WRAPPED)?
                    }
                    _ => style.clone(),
                };
                let parts = parts(&looks[from..to], size, &links, done);
                let b = kit
                    .r
                    .rich_block(&shown, &style, room, align, spacing, &parts)
                    .inspect_err(|e| eprintln!("note text: {e}"))
                    .ok()?;
                let h = b.height();
                Some((Rc::new(b), h))
            });
            let Some((block, h)) = made else { break };
            let marker = markers[i].as_ref().and_then(|m| {
                let size = looks
                    .get(from)
                    .filter(|_| from < to)
                    .map_or(size, |l| l.size(size));
                let style = kit.style(font, size, WRAPPED)?;
                let room = indent - marker_gap(size);
                let bullet = line.list == List::Bullet;
                let align = if bullet {
                    Align::Center
                } else {
                    Align::Trailing
                };
                let b = kit
                    .r
                    .rich_block(&unit(m), &style, room, align, spacing, &[]);
                b.ok().map(Rc::new)
            });
            laid.paras.push(Para {
                from,
                to,
                y,
                h,
                x,
                line: *line,
                block,
                marker,
                links,
                key,
            });
            y += h;
            from = to + 1;
            if end.is_none() {
                break;
            }
        }
        laid.height = y;
        laid
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    fn para_of(&self, at: usize) -> Option<&Para> {
        self.paras
            .iter()
            .find(|p| at <= p.to)
            .or_else(|| self.paras.last())
    }

    /// Where the caret is before unit `at`.
    pub fn caret(&self, at: usize) -> Rect {
        let Some(p) = self.para_of(at) else {
            return Rect::new(0.0, 0.0, 0.0, 16.0);
        };
        let r = p.block.caret(at.saturating_sub(p.from));
        r.offset(p.x, p.y)
    }

    /// The unit the caret goes before for a click at a place.
    pub fn at(&self, x: f32, y: f32) -> usize {
        let p = self
            .paras
            .iter()
            .find(|p| y < p.y + p.h)
            .or_else(|| self.paras.last());
        p.map_or(0, |p| {
            (p.from
                + p.block
                    .at(x - p.x, (y - p.y).clamp(0.5, (p.h - 0.5).max(0.5))))
            .min(p.to)
        })
    }

    /// Where the user's text begins and ends on the line of unit `at`.
    pub fn ends(&self, at: usize) -> (usize, usize) {
        let r = self.caret(at);
        let y = r.y + r.h / 2.0;
        (self.at(-1.0e4, y), self.at(1.0e5, y))
    }

    /// What units `a..b` cover.
    pub fn range(&self, a: usize, b: usize) -> Vec<Rect> {
        let mut v = Vec::new();
        for p in self.paras.iter().filter(|p| p.from < b && a <= p.to) {
            let (from, to) = (a.max(p.from), b.min(p.to));
            let rs = p.block.range(from - p.from, to.max(from) - p.from);
            v.extend(rs.into_iter().map(|r| r.offset(p.x, p.y)));
            // The line's end.
            if b > p.to {
                let r = p.block.caret(p.to - p.from);
                v.push(Rect::new(p.x + r.x, p.y + r.y, 5.0, r.h));
            }
        }
        v
    }

    fn box_of(&self, p: &Para) -> Rect {
        let first = p.block.caret(0);
        let y = p.y + first.y + (first.h - self.tick) / 2.0;
        Rect::new(0.0, y, self.tick, self.tick)
    }

    /// The paragraph whose box is at a place.
    pub fn tick_at(&self, x: f32, y: f32) -> Option<usize> {
        self.paras.iter().position(|p| {
            matches!(p.line.list, List::Check(_)) && self.box_of(p).inset(-3.0, -3.0).contains(x, y)
        })
    }

    /// The link at a place, in units.
    pub fn link_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let p = self.paras.iter().find(|p| (p.y..p.y + p.h).contains(&y))?;
        p.links
            .iter()
            .find(|(a, b)| {
                let rs = p.block.range(*a, *b);
                rs.iter().any(|r| r.contains(x - p.x, y - p.y))
            })
            .map(|(a, b)| (p.from + a, p.from + b))
    }

    /// Draws what of it is between `top` and `bottom` with its top left at a place. `ticked`
    /// is the paragraph whose box the mouse is on.
    pub fn draw(
        &self,
        c: &mut Canvas<'_>,
        paper: &Paper,
        (x, y): (f32, f32),
        (top, bottom): (f32, f32),
        ticked: Option<usize>,
        px: Pixels,
    ) {
        let ink = paper.ink();
        for (i, p) in self.paras.iter().enumerate() {
            if y + p.y + p.h < top || y + p.y > bottom {
                continue;
            }
            let done = p.line.list == List::Check(true);
            let links: Vec<(usize, usize, Color)> = p
                .links
                .iter()
                .map(|(a, b)| (*a, *b, paper.link()))
                .collect();
            // Letters are sharpest on whole pixels.
            let at = (px.at(x + p.x), px.at(y + p.y));
            let color = if done { paper.faded() } else { ink };
            c.text_block_colored(&p.block, at, color, &links);
            if let Some(m) = &p.marker {
                c.text_block(m, px.at(x), px.at(y + p.y), ink);
            }
            if let List::Check(on) = p.line.list {
                let r = self.box_of(p).offset(x, y);
                paper.tick_box(c, r, on, ticked == Some(i), px);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lay(e: &Edit, width: f32) -> (Kit, Laid) {
        let k = Kit::new().unwrap();
        let l = Laid::new(&k, e, "Segoe UI", 14.0, width, &Laid::default());
        (k, l)
    }

    #[test]
    fn carets_and_places_agree() {
        let text = "one\n\na longer line that is wrapped somewhere\n\u{1F600} end";
        let mut e = Edit::read(text, "1 2b", "- * rh oc");
        let (k, l) = lay(&e, 120.0);
        assert_eq!(l.paras.len(), 4);
        for at in (0..=e.units().len()).filter(|i| *i != text.encode_utf16().count() - 5) {
            let r = l.caret(at);
            let back = l.at(r.x, r.y + r.h / 2.0);
            // A place at the end of a wrapped line is also the start of the next.
            assert!(back.abs_diff(at) <= 1, "{at} {back} {r:?}");
        }
        // Writing at the end lays out only the last paragraph again.
        e.go(usize::MAX, false);
        e.write(b'x'.into());
        let m = Laid::new(&k, &e, "Segoe UI", 14.0, 120.0, &l);
        for i in 0..3 {
            assert!(Rc::ptr_eq(&l.paras[i].block, &m.paras[i].block));
        }
        assert!(!Rc::ptr_eq(&l.paras[3].block, &m.paras[3].block));
        assert!(m.height() >= l.height());
    }

    #[test]
    fn boxes_and_links_are_found() {
        let e = Edit::read("to do\nsee www.crow.org now", "", "o");
        let (_k, l) = lay(&e, 400.0);
        let b = l.box_of(&l.paras[0]);
        assert_eq!(l.tick_at(b.x + 2.0, b.y + 2.0), Some(0));
        assert_eq!(l.tick_at(b.x + 60.0, b.y + 2.0), None);
        let r = l.range(10, 22)[0];
        assert_eq!(l.link_at(r.x + 2.0, r.y + 2.0), Some((10, 22)));
        assert_eq!(l.link_at(2.0, r.y + 2.0), None);
        // A selection shows the end of a line.
        assert_eq!(l.range(0, 6).len(), 2);
        let (from, to) = l.ends(3);
        assert_eq!((from, to), (0, 5));
    }
}
