//! The sticky note of Windows 7: colored paper to write on, saved as it is written. The plus
//! on it makes another one; the cross throws it away, after asking on the note itself when
//! something is written on it.

use crow_render::{Canvas, Color, Rect, TextBlock};
use crow_ui::menu::Entry;
use crow_win32::clipboard;
use crow_win32::input::Pointer;
use crow_win32::msg::*;

use crate::edit::{Edit, Reach};
use crate::gadget::{Cx, FIRST_ID, Gadget, Grab, Kit, Look, Type, black, choice, submenu, white};
use crate::store::Opts;

struct Paper {
    key: &'static str,
    name: &'static str,
    top: Color,
    bottom: Color,
    head: Color,
    dark: bool,
}

const fn paper(
    key: &'static str,
    name: &'static str,
    top: (u8, u8, u8),
    bottom: (u8, u8, u8),
    head: (u8, u8, u8),
    dark: bool,
) -> Paper {
    const fn c((r, g, b): (u8, u8, u8)) -> Color {
        Color::rgba(r, g, b, 1.0)
    }
    Paper {
        key,
        name,
        top: c(top),
        bottom: c(bottom),
        head: c(head),
        dark,
    }
}

const PAPERS: [Paper; 7] = [
    paper(
        "yellow",
        "Yellow",
        (255, 250, 206),
        (255, 237, 152),
        (248, 220, 112),
        false,
    ),
    paper(
        "green",
        "Green",
        (228, 250, 216),
        (192, 236, 172),
        (166, 220, 142),
        false,
    ),
    paper(
        "blue",
        "Blue",
        (222, 242, 255),
        (178, 221, 250),
        (148, 203, 242),
        false,
    ),
    paper(
        "pink",
        "Pink",
        (255, 230, 241),
        (250, 196, 221),
        (242, 170, 204),
        false,
    ),
    paper(
        "purple",
        "Purple",
        (240, 230, 255),
        (215, 200, 250),
        (194, 174, 240),
        false,
    ),
    paper(
        "white",
        "White",
        (255, 255, 255),
        (241, 241, 243),
        (222, 223, 227),
        false,
    ),
    paper(
        "charcoal",
        "Charcoal",
        (72, 74, 80),
        (52, 54, 60),
        (40, 42, 47),
        true,
    ),
];

const M_HAND: usize = FIRST_ID + 20;
const M_SMALLER: usize = FIRST_ID + 21;
const M_LARGER: usize = FIRST_ID + 22;
const M_COPY: usize = FIRST_ID + 23;
const M_PASTE: usize = FIRST_ID + 24;

const T_SAVE: usize = 1;
/// Saved when nothing was written for so long.
const SAVE_MS: u32 = 700;

const HEAD: f32 = 24.0;
const PAD: f32 = 12.0;
const GRIP: f32 = 16.0;
/// The question at the bottom.
const ASK: f32 = 36.0;
const MIN: (f32, f32) = (130.0, 100.0);
const MAX: (f32, f32) = (900.0, 900.0);

const ANOTHER: u32 = 1;
const CLOSE: u32 = 2;
const DELETE: u32 = 3;
const KEEP: u32 = 4;

pub struct Note {
    edit: Edit,
    block: Option<TextBlock>,
    size: (f32, f32),
    paper: usize,
    /// In a hand's writing.
    hand: bool,
    text_size: f32,
    scroll: f32,
    /// Asking whether to throw it away.
    asking: bool,
    /// Where the button went down last.
    pressed: usize,
    /// Where the caret wants to be across, going up and down.
    column: Option<f32>,
    unsaved: bool,
}

impl Note {
    pub fn new(kit: &Kit, opts: &Opts) -> Self {
        let size =
            |key, default: f32, i: (f32, f32)| opts.number(key).unwrap_or(default).clamp(i.0, i.1);
        let mut n = Self {
            edit: Edit::new(opts.get("text").unwrap_or_default()),
            block: None,
            size: (
                size("width", 220.0, (MIN.0, MAX.0)),
                size("height", 200.0, (MIN.1, MAX.1)),
            ),
            paper: 0,
            hand: true,
            text_size: 13.0,
            scroll: 0.0,
            asking: false,
            pressed: 0,
            column: None,
            unsaved: false,
        };
        n.read(opts);
        n.lay(kit, false);
        n
    }

    fn read(&mut self, opts: &Opts) {
        let color = opts.get("color").unwrap_or_default();
        self.paper = PAPERS.iter().position(|p| p.key == color).unwrap_or(0);
        self.hand = opts.is_on("hand", true);
        self.text_size = opts.number("text_size").unwrap_or(13.0).clamp(9.0, 32.0);
    }

    fn text_rect(&self) -> Rect {
        let (w, h) = self.size;
        let bottom = if self.asking { ASK } else { 10.0 };
        Rect::new(
            PAD,
            HEAD + 5.0,
            w - 2.0 * PAD,
            (h - HEAD - 5.0 - bottom).max(10.0),
        )
    }

    /// Lays the text out again; `follow` keeps the caret in view.
    fn lay(&mut self, kit: &Kit, follow: bool) {
        let t = if self.hand {
            Type::of("Segoe Print", self.text_size)
        } else {
            Type::text(self.text_size)
        };
        let area = self.text_rect();
        self.block = kit.style(t.wrapped()).and_then(|s| {
            kit.r
                .text_block(self.edit.units(), &s, area.w)
                .inspect_err(|e| eprintln!("note: {e}"))
                .ok()
        });
        let Some(b) = &self.block else { return };
        if follow {
            let at = b.caret(self.edit.caret());
            self.scroll = self.scroll.max(at.bottom() - area.h).min(at.y.max(0.0));
        }
        let end = b.caret(self.edit.units().len()).bottom();
        self.scroll = self.scroll.clamp(0.0, (end - area.h).max(0.0));
    }

    /// The text changed.
    fn changed(&mut self, cx: &mut Cx<'_>) {
        self.unsaved = true;
        cx.win.set_timer(T_SAVE, SAVE_MS);
        self.moved(cx);
        self.column = None;
    }

    /// The caret moved.
    fn moved(&mut self, cx: &mut Cx<'_>) {
        self.lay(cx.kit, true);
        cx.redraw = true;
    }

    fn keep(&mut self, cx: &mut Cx<'_>) {
        cx.win.kill_timer(T_SAVE);
        if self.unsaved {
            self.unsaved = false;
            cx.opts.set("text", self.edit.text());
            cx.save = true;
        }
    }

    fn at(&self, x: f32, y: f32) -> usize {
        let a = self.text_rect();
        self.block
            .as_ref()
            .map_or(0, |b| b.at(x - a.x, y - a.y + self.scroll))
    }

    /// Up or down by some lines.
    fn go_lines(&mut self, lines: f32, extend: bool) {
        let Some(b) = &self.block else { return };
        let at = b.caret(self.edit.caret());
        let x = *self.column.get_or_insert(at.x);
        let y = at.y + at.h * (0.5 + lines);
        let end = b.caret(self.edit.units().len()).bottom();
        let to = if y < 0.0 {
            0
        } else if y > end {
            self.edit.units().len()
        } else {
            b.at(x, y)
        };
        self.edit.go(to, extend);
    }

    /// To the start or end of the line.
    fn go_edge(&mut self, end: bool, all: bool, extend: bool) {
        let Some(b) = &self.block else { return };
        let to = match (all, end) {
            (true, false) => 0,
            (true, true) => self.edit.units().len(),
            (false, _) => {
                let at = b.caret(self.edit.caret());
                b.at(if end { 1e5 } else { 0.0 }, at.y + at.h / 2.0)
            }
        };
        self.edit.go(to, extend);
    }

    fn copy(&self, cx: &Cx<'_>) -> bool {
        let Some(s) = self.edit.selected() else {
            return false;
        };
        clipboard::set_text(cx.win, &s.replace('\n', "\r\n"))
            .inspect_err(|e| eprintln!("not copied: {e}"))
            .is_ok()
    }

    fn paste(&mut self, cx: &mut Cx<'_>) {
        if let Some(s) = clipboard::get_text(cx.win) {
            self.edit.insert(&s);
            self.changed(cx);
        }
    }

    fn set_text_size(&mut self, cx: &mut Cx<'_>, by: f32) {
        cx.opts.set("text_size", format!("{}", self.text_size + by));
        cx.save = true;
        self.read(cx.opts);
        self.lay(cx.kit, true);
        cx.redraw = true;
    }

    fn ask(&mut self, cx: &mut Cx<'_>) {
        if self.edit.is_empty() {
            cx.close();
        } else {
            self.asking = !self.asking;
            self.lay(cx.kit, false);
            cx.redraw = true;
        }
    }

    fn buttons(&self) -> [(u32, Rect); 2] {
        [
            (ANOTHER, Rect::new(4.0, 2.0, 20.0, 20.0)),
            (CLOSE, Rect::new(self.size.0 - 24.0, 2.0, 20.0, 20.0)),
        ]
    }

    fn answers(&self) -> [(u32, &'static str, Rect); 2] {
        let (w, y) = (self.size.0, self.size.1 - ASK + 5.0);
        let each = ((w - 2.0 * PAD - 8.0) / 2.0).min(96.0);
        [
            (DELETE, "Delete", Rect::new(PAD, y, each, 24.0)),
            (KEEP, "Keep", Rect::new(PAD + each + 8.0, y, each, 24.0)),
        ]
    }
}

impl Gadget for Note {
    fn size(&self) -> (f32, f32) {
        self.size
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let (w, h) = self.size;
        let p = &PAPERS[self.paper];
        let ink = if p.dark {
            Color::rgba(240, 241, 244, 1.0)
        } else {
            Color::rgba(52, 50, 44, 1.0)
        };
        let sheet = Rect::new(0.0, 0.0, w, h);
        c.shadow(sheet, 4.0, 4.0, 14.0, black(0.40));
        c.fill_round_rect_vgradient(sheet, 3.0, p.top, p.bottom);
        c.clip(Rect::new(0.0, 0.0, w, HEAD), |c| {
            c.fill_round_rect(Rect::new(0.0, 0.0, w, HEAD + 6.0), 3.0, p.head);
        });
        c.fill_round_rect_vgradient(
            Rect::new(1.0, 1.0, w - 2.0, HEAD * 0.5),
            2.0,
            white(if p.dark { 0.10 } else { 0.35 }),
            white(0.0),
        );
        c.stroke_round_rect(sheet.inset(0.5, 0.5), 2.5, black(0.10), 1.0);
        if look.over || look.focus {
            for ((id, r), glyph) in self.buttons().into_iter().zip(["\u{E710}", "\u{E8BB}"]) {
                let hot = look.hot == Some(id);
                if hot {
                    c.fill_round_rect(r, 4.0, ink.with_alpha(0.14));
                }
                let color = ink.with_alpha(if hot { 1.0 } else { 0.62 });
                let size = if id == CLOSE { 9.0 } else { 11.0 };
                kit.text(c, glyph, Type::glyph(size), r, color);
            }
        }
        let area = self.text_rect();
        if let Some(b) = &self.block {
            c.clip(area.inset(-2.0, 0.0), |c| {
                let (from, to) = self.edit.selection();
                if look.focus {
                    let shade = Color::rgba(10, 110, 220, if p.dark { 0.55 } else { 0.28 });
                    for r in b.range(from, to) {
                        c.fill_rect(r.offset(area.x, area.y - self.scroll), shade);
                    }
                }
                c.text_block(b, area.x, area.y - self.scroll, ink);
                if look.focus && from == to {
                    let at = b.caret(self.edit.caret());
                    let r = Rect::new(at.x - 0.5, at.y + 1.0, 1.4, at.h - 2.0);
                    c.fill_rect(r.offset(area.x, area.y - self.scroll), ink);
                }
            });
        }
        if self.edit.is_empty() && !look.focus {
            let at = Rect::new(area.x, area.y, area.w, 24.0);
            kit.text(
                c,
                "Click to write",
                Type::text(12.5),
                at,
                ink.with_alpha(0.45),
            );
        }
        if self.asking {
            for (id, label, r) in self.answers() {
                let hot = look.hot == Some(id);
                let (back, color) = match id {
                    DELETE => (
                        Color::rgba(200, 44, 34, if hot { 1.0 } else { 0.88 }),
                        white(1.0),
                    ),
                    _ => (ink.with_alpha(if hot { 0.22 } else { 0.12 }), ink),
                };
                c.fill_round_rect(r, 6.0, back);
                kit.text(c, label, Type::text(11.5).semibold().center(), r, color);
            }
        } else if look.over {
            for i in 1..=3 {
                let k = i as f32 * 4.0;
                let (r, b) = (w - 2.5, h - 2.5);
                c.line((r - k, b), (r, b - k), ink.with_alpha(0.35), 1.0);
            }
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        let answer = self.answers().map(|(id, _, r)| (id, r));
        let buttons = self.buttons();
        buttons
            .iter()
            .chain(if self.asking { &answer[..] } else { &[] })
            .find(|(_, r)| r.contains(x, y))
            .map(|(id, _)| *id)
    }

    fn pointer(&self, x: f32, y: f32) -> Pointer {
        if !self.asking && x > self.size.0 - GRIP && y > self.size.1 - GRIP {
            Pointer::Corner
        } else if self.hit(x, y).is_none() && self.text_rect().contains(x, y) {
            Pointer::Text
        } else {
            Pointer::Arrow
        }
    }

    fn grab(&mut self, cx: &mut Cx<'_>, hit: Option<u32>, x: f32, y: f32) -> Grab {
        if hit.is_some() {
            return Grab::Click;
        }
        if self.pointer(x, y) == Pointer::Corner {
            return Grab::Resize;
        }
        if y < HEAD {
            return Grab::Move;
        }
        self.column = None;
        self.pressed = self.at(x, y);
        self.edit.go(self.pressed, key_down(VK_SHIFT));
        cx.redraw = true;
        Grab::Take
    }

    fn drag(&mut self, cx: &mut Cx<'_>, x: f32, y: f32) {
        let to = self.at(x, y);
        if to != self.edit.caret() {
            self.edit.go(to, true);
            self.moved(cx);
        }
    }

    fn click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        match hit {
            Some(ANOTHER) => cx.another(),
            Some(CLOSE) => self.ask(cx),
            Some(DELETE) => cx.close(),
            Some(KEEP) => {
                self.asking = false;
                self.lay(cx.kit, false);
                cx.redraw = true;
            }
            _ => {}
        }
    }

    fn double_click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        if hit.is_some() {
            return self.click(cx, hit);
        }
        self.edit.select_word(self.pressed);
        cx.redraw = true;
    }

    fn wheel(&mut self, cx: &mut Cx<'_>, notches: f32) {
        self.scroll -= notches * self.text_size * 4.5;
        self.lay(cx.kit, false);
        cx.redraw = true;
    }

    fn key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        let (ctrl, shift) = (key_down(VK_CONTROL), key_down(VK_SHIFT));
        let reach = if ctrl { Reach::Word } else { Reach::Character };
        let vertical = [VK_UP.0, VK_DOWN.0, VK_PRIOR.0, VK_NEXT.0].contains(&vk);
        if !vertical {
            self.column = None;
        }
        let page = self.text_rect().h / (self.text_size * 1.5);
        match vk {
            v if v == VK_LEFT.0 => self.edit.left(reach, shift),
            v if v == VK_RIGHT.0 => self.edit.right(reach, shift),
            v if v == VK_UP.0 => self.go_lines(-1.0, shift),
            v if v == VK_DOWN.0 => self.go_lines(1.0, shift),
            v if v == VK_PRIOR.0 => self.go_lines(-page, shift),
            v if v == VK_NEXT.0 => self.go_lines(page, shift),
            v if v == VK_HOME.0 => self.go_edge(false, ctrl, shift),
            v if v == VK_END.0 => self.go_edge(true, ctrl, shift),
            v if v == VK_BACK.0 => {
                self.edit.delete(true, reach);
                self.changed(cx);
            }
            v if v == VK_DELETE.0 => {
                self.edit.delete(false, reach);
                self.changed(cx);
            }
            v if v == VK_ESCAPE.0 && self.asking => self.asking = false,
            _ if !ctrl => return false,
            0x41 => self.edit.select_all(), // A
            0x43 => {
                self.copy(cx);
            }
            0x58 => {
                if self.copy(cx) {
                    self.edit.delete(true, Reach::Character);
                    self.changed(cx);
                }
            }
            0x56 => self.paste(cx),
            0x5A => {
                if self.edit.undo() {
                    self.changed(cx);
                }
            }
            0x4E => cx.another(), // N
            0x44 => self.ask(cx), // D, as in Windows 7
            _ => return false,
        }
        self.moved(cx);
        true
    }

    fn char(&mut self, cx: &mut Cx<'_>, unit: u16) {
        let unit = match unit {
            13 => 10,
            9 => 9,
            0..32 | 127 => return, // Ctrl and a letter: in `key`
            u => u,
        };
        self.edit.write(unit);
        self.changed(cx);
    }

    fn focus(&mut self, cx: &mut Cx<'_>, on: bool) {
        if !on {
            self.keep(cx);
        }
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        self.keep(cx);
    }

    fn resize(&mut self, cx: &mut Cx<'_>, w: f32, h: f32) {
        self.size = (w.clamp(MIN.0, MAX.0).round(), h.clamp(MIN.1, MAX.1).round());
        cx.opts.set("width", self.size.0.to_string());
        cx.opts.set("height", self.size.1.to_string());
        self.lay(cx.kit, false);
    }

    fn settings(&self, _opts: &Opts) -> Vec<Entry> {
        let colors = PAPERS
            .iter()
            .enumerate()
            .map(|(i, p)| choice(FIRST_ID + i, p.name, i == self.paper))
            .collect();
        let item = |id, glyph, label: &str, enabled| Entry::Rich {
            id,
            glyph,
            picture: None,
            label: label.into(),
            checked: false,
            enabled,
        };
        let some = self.edit.selected().is_some();
        vec![
            item(M_COPY, '\u{E8C8}', "Copy", some),
            item(M_PASTE, '\u{E77F}', "Paste", true),
            Entry::Separator,
            submenu('\u{E790}', "Color", colors),
            choice(M_HAND, "Handwriting", self.hand),
            item(M_LARGER, '\u{E8E8}', "Larger text", true),
            item(M_SMALLER, '\u{E8E7}', "Smaller text", true),
        ]
    }

    fn pick(&mut self, cx: &mut Cx<'_>, id: usize) {
        match id {
            M_COPY => {
                self.copy(cx);
                return;
            }
            M_PASTE => return self.paste(cx),
            M_LARGER => return self.set_text_size(cx, 1.5),
            M_SMALLER => return self.set_text_size(cx, -1.5),
            M_HAND => cx.opts.set_on("hand", !self.hand),
            id => {
                let Some(p) = PAPERS.get(id - FIRST_ID) else {
                    return;
                };
                cx.opts.set("color", p.key);
            }
        }
        cx.save = true;
        self.read(cx.opts);
        self.lay(cx.kit, false);
        cx.redraw = true;
    }

    fn own_buttons(&self) -> bool {
        true
    }

    fn show_sample(&mut self, kit: &Kit) {
        if self.edit.is_empty() {
            self.edit = Edit::new("Milk, bread, eggs\nCall Grandma\nWater the plants");
        }
        self.lay(kit, false);
    }
}
