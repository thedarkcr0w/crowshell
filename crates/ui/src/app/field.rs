//! A one-line text field for apps on [`super`]: typing, selecting with the mouse and the
//! keyboard, words, the clipboard. Its owner decides which field has the keyboard and passes
//! on what happens; Enter, Tab and Esc are the owner's.

use crow_render::{Color, Rect, Renderer, TextStyle};
use crow_theme::{ACCENT, FAINT, TEXT};
use crow_win32::Win;
use crow_win32::msg::{VK_END, VK_HOME, VK_LEFT, VK_RIGHT};

use crate::app::{Cx, Id, Ui, utf16};

const VK_DELETE: u16 = 0x2E;
const VK_INSERT: u16 = 0x2D;
/// How many changes can be taken back.
const PAST: usize = 100;
const PAD: f32 = 10.0;

/// Where the byte at `at` of `s` is in UTF-16 units.
pub fn to_unit(s: &str, at: usize) -> usize {
    s[..at.min(s.len())].chars().map(char::len_utf16).sum()
}

/// Where UTF-16 unit `at` is in bytes of `s` (the start of the character it is part of).
pub fn to_byte(s: &str, at: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n + c.len_utf16() > at {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The start of the word before byte `at`.
pub fn word_before(s: &str, at: usize) -> usize {
    let mut it = s[..at].char_indices().rev().peekable();
    let mut to = at;
    while let Some(&(i, c)) = it.peek() {
        if !c.is_whitespace() {
            break;
        }
        to = i;
        it.next();
    }
    let Some(&(_, first)) = it.peek() else {
        return to;
    };
    for (i, c) in it {
        if c.is_whitespace() || is_word(c) != is_word(first) {
            break;
        }
        to = i;
    }
    to
}

/// The start of the word after byte `at`.
pub fn word_after(s: &str, at: usize) -> usize {
    let mut it = s[at..].char_indices().peekable();
    let Some(&(_, first)) = it.peek() else {
        return s.len();
    };
    if !first.is_whitespace() {
        while let Some(&(_, c)) = it.peek() {
            if c.is_whitespace() || is_word(c) != is_word(first) {
                break;
            }
            it.next();
        }
    }
    while let Some(&(i, c)) = it.peek() {
        if !c.is_whitespace() {
            return at + i;
        }
        it.next();
    }
    s.len()
}

#[derive(Default, Clone, Debug)]
pub struct Field {
    pub text: String,
    /// Bytes.
    caret: usize,
    anchor: usize,
    scroll: f32,
    /// Where the text starts, after it was drawn.
    origin: f32,
    dragging: bool,
    /// What the text was, and where the caret, for Ctrl+Z.
    past: Vec<(String, usize)>,
    /// The last change was typing.
    typing: bool,
}

impl Field {
    pub fn with(text: &str) -> Self {
        let mut f = Self::default();
        f.set(text);
        f
    }

    /// Puts other text in, all of it selected.
    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.select_all();
        self.scroll = 0.0;
        self.past.clear();
        self.typing = false;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    pub fn clear(&mut self) {
        self.set("");
    }

    /// The caret after everything, with nothing selected.
    pub fn to_end(&mut self) {
        self.caret = self.text.len();
        self.anchor = self.caret;
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    /// Everything is selected.
    pub fn all_selected(&self) -> bool {
        !self.text.is_empty() && self.selection() == (0, self.text.len())
    }

    fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn insert(&mut self, with: &str) {
        let (a, b) = self.selection();
        if a == b && with.is_empty() {
            return;
        }
        // What is typed in one go is taken back in one go.
        let typing = a == b && with.chars().count() == 1;
        if !(typing && self.typing) {
            if self.past.len() == PAST {
                self.past.remove(0);
            }
            self.past.push((self.text.clone(), self.caret));
        }
        self.typing = typing;
        self.text.replace_range(a..b, with);
        self.caret = a + with.len();
        self.anchor = self.caret;
    }

    /// Takes the last change back.
    fn undo(&mut self) {
        if let Some((text, caret)) = self.past.pop() {
            self.text = text;
            self.caret = caret;
            self.anchor = caret;
        }
        self.typing = false;
    }

    fn before(&self) -> usize {
        self.text[..self.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn after(&self) -> usize {
        self.text[self.caret..]
            .chars()
            .next()
            .map_or(self.caret, |c| self.caret + c.len_utf8())
    }

    /// A character that was typed; whether the text changed.
    pub fn char(&mut self, c: char, win: Option<Win>) -> bool {
        match c {
            '\u{8}' => {
                if self.caret == self.anchor {
                    self.anchor = self.before();
                }
                self.insert("");
            }
            '\u{7F}' => {
                // Ctrl+Backspace.
                if self.caret == self.anchor {
                    self.anchor = word_before(&self.text, self.caret);
                }
                self.insert("");
            }
            '\u{1}' => {
                self.select_all();
                return false;
            }
            '\u{3}' | '\u{18}' => {
                let (a, b) = self.selection();
                if a == b {
                    return false;
                }
                let copied = win
                    .is_some_and(|w| crow_win32::clipboard::set_text(w, &self.text[a..b]).is_ok());
                if c == '\u{3}' || !copied {
                    return false;
                }
                self.insert("");
            }
            '\u{16}' => {
                let t = win
                    .and_then(crow_win32::clipboard::get_text)
                    .unwrap_or_default();
                let t: String = t
                    .trim_end_matches(['\r', '\n'])
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                self.insert(&t);
            }
            c if c.is_control() => return false,
            c => self.insert(c.encode_utf8(&mut [0; 4])),
        }
        true
    }

    /// A key; whether it was one of the field's.
    pub fn key(&mut self, vk: u16, cx: &Cx<'_>) -> bool {
        let (ctrl, shift) = (cx.mods.ctrl, cx.mods.shift);
        let selected = self.caret != self.anchor;
        // As they were before Ctrl+C, X and V, and still are.
        match vk {
            VK_INSERT if shift && !ctrl => return self.char('\u{16}', cx.win),
            VK_INSERT if ctrl && !shift => {
                self.char('\u{3}', cx.win);
                return true;
            }
            VK_DELETE if shift && !ctrl => {
                self.char('\u{18}', cx.win);
                return true;
            }
            0x5A if ctrl && !shift => {
                self.undo();
                return true;
            }
            _ => {}
        }
        self.typing = false;
        let to = match vk {
            k if k == VK_LEFT.0 => match (ctrl, shift || !selected) {
                (true, _) => word_before(&self.text, self.caret),
                (_, true) => self.before(),
                _ => self.selection().0,
            },
            k if k == VK_RIGHT.0 => match (ctrl, shift || !selected) {
                (true, _) => word_after(&self.text, self.caret),
                (_, true) => self.after(),
                _ => self.selection().1,
            },
            k if k == VK_HOME.0 => 0,
            k if k == VK_END.0 => self.text.len(),
            VK_DELETE => {
                if !selected {
                    self.anchor = if ctrl {
                        word_after(&self.text, self.caret)
                    } else {
                        self.after()
                    };
                }
                self.insert("");
                return true;
            }
            _ => return false,
        };
        self.caret = to;
        if !shift {
            self.anchor = to;
        }
        true
    }

    fn at(&self, x: f32, r: &Renderer, style: &TextStyle) -> usize {
        match r.layout(&utf16(&self.text), style, None) {
            Ok(l) => to_byte(&self.text, l.at(x - self.origin, 2.0)),
            Err(_) => self.text.len(),
        }
    }

    pub fn press(&mut self, x: f32, clicks: u32, cx: &Cx<'_>) {
        self.press_in(x, clicks, cx, &cx.st.body);
    }

    /// The same for a field drawn with [`Field::paint`] in a style of its own.
    pub fn press_in(&mut self, x: f32, clicks: u32, cx: &Cx<'_>, style: &TextStyle) {
        let at = self.at(x, cx.r, style);
        match clicks {
            1 => {
                self.caret = at;
                if !cx.mods.shift {
                    self.anchor = at;
                }
                self.dragging = true;
            }
            2 => {
                self.caret = word_after(&self.text, at);
                self.anchor = word_before(&self.text, self.caret);
            }
            _ => self.select_all(),
        }
    }

    /// The mouse moved; whether that selects.
    pub fn moved(&mut self, x: f32, cx: &Cx<'_>) -> bool {
        self.moved_in(x, cx, &cx.st.body)
    }

    /// The same for a field drawn in a style of its own.
    pub fn moved_in(&mut self, x: f32, cx: &Cx<'_>, style: &TextStyle) -> bool {
        if self.dragging {
            self.caret = self.at(x, cx.r, style);
        }
        self.dragging
    }

    pub fn release(&mut self) {
        self.dragging = false;
    }

    /// Draws the field into `r`. `hint` stands in for the text while there is none.
    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, r: Rect, id: Id, focused: bool, hint: &str) {
        let st = ui.st;
        self.draw_in(ui, r, id, focused, hint, &st.body);
    }

    /// The same, with the text in a style of its own (the hint stays as it is); presses and
    /// moves go to [`Field::press_in`] and [`Field::moved_in`] with that style.
    pub fn draw_in(
        &mut self,
        ui: &mut Ui<'_, '_>,
        r: Rect,
        id: Id,
        focused: bool,
        hint: &str,
        style: &TextStyle,
    ) {
        ui.c.fill_round_rect(r, 7.0, Color::rgba(0, 0, 0, 0.25));
        let edge = if focused {
            ACCENT
        } else {
            Color::rgba(255, 255, 255, if ui.hot(id) { 0.2 } else { 0.1 })
        };
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 6.5, edge, 1.0);
        ui.hit(r, id);
        let (area, st) = (r.inset(PAD, 0.0), ui.st);
        if self.text.is_empty() {
            // Beside the caret, not under it.
            let at = Rect::new(area.x + 3.0, area.y, area.w - 3.0, area.h);
            ui.text(hint, &st.body, at, FAINT);
        }
        self.paint(ui, area, style, focused, false);
    }

    /// Draws only the text, its selection and the caret, from the left or (`right`) the right
    /// end of `area` on.
    pub fn paint(
        &mut self,
        ui: &mut Ui<'_, '_>,
        area: Rect,
        style: &TextStyle,
        focused: bool,
        right: bool,
    ) {
        let Ok(l) = ui.r.layout(&utf16(&self.text), style, None) else {
            return;
        };
        let caret = l.caret(to_unit(&self.text, self.caret));
        let (w, h) = l.size();
        // (Not `clamp`: there may be no room at all.)
        self.scroll = self
            .scroll
            .min(w + 2.0 - area.w)
            .max(caret.x + 2.0 - area.w)
            .min(caret.x)
            .max(0.0);
        let free = if right {
            (area.w - w - 2.0).max(0.0)
        } else {
            0.0
        };
        self.origin = area.x + free - self.scroll;
        let origin = self.origin;
        // As tall as the letters.
        let (top, tall) = (area.y + (area.h - h) / 2.0, h);
        let (a, b) = self.selection();
        let (a, b) = (to_unit(&self.text, a), to_unit(&self.text, b));
        ui.clip(area.inset(-1.0, 0.0), |ui| {
            if focused {
                for s in l.range(a, b) {
                    let at = Rect::new(origin + s.x, top, s.w, tall);
                    ui.c.fill_round_rect(at, 2.0, ACCENT.with_alpha(0.45));
                }
            }
            let line = Rect::new(origin, area.y, w + 40.0, area.h);
            ui.text(&self.text, style, line, TEXT);
            if focused {
                let at = Rect::new(origin + caret.x - 0.5, top, 1.5, tall);
                ui.c.fill_rect(at, TEXT);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_and_bytes() {
        let s = "aé😀b";
        assert_eq!(to_unit(s, 3), 2);
        assert_eq!(to_unit(s, 7), 4);
        assert_eq!(to_byte(s, 2), 3);
        assert_eq!(to_byte(s, 3), 3); // the middle of the emoji
        assert_eq!(to_byte(s, 4), 7);
        assert_eq!(to_byte(s, 99), s.len());
    }

    #[test]
    fn words() {
        let s = "let x_1 = foo(bar);";
        assert_eq!(word_after(s, 0), 4);
        assert_eq!(word_after(s, 4), 8);
        assert_eq!(word_after(s, 10), 13);
        assert_eq!(word_before(s, 10), 8);
        assert_eq!(word_before(s, 8), 4);
        assert_eq!(word_before(s, 2), 0);
        assert_eq!(word_before(s, 0), 0);
        assert_eq!(word_after(s, s.len()), s.len());
    }

    #[test]
    fn typing() {
        let mut f = Field::with("abc");
        f.char('x', None);
        assert_eq!(f.text, "x"); // all of it was selected
        f.char('é', None);
        f.char('\u{8}', None);
        f.char('y', None);
        assert_eq!(f.text, "xy");
        // Taken back: what was typed last, what was deleted, and so on.
        let mut back = || {
            f.undo();
            f.text.clone()
        };
        assert_eq!(back(), "x");
        assert_eq!(back(), "xé");
        assert_eq!(back(), "x");
        assert_eq!(back(), "abc");
        assert_eq!(back(), "abc");
    }
}
