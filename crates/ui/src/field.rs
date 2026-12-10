//! A line of text that can be edited, for windows made of [`crate::kit`].

use crow_render::Rect;
use crow_theme::window::{BORDER, CARD};
use crow_theme::{ACCENT, FAINT, MUTED, TEXT};
use crow_win32::Win;
use crow_win32::msg::{VK_BACK, VK_END, VK_HOME, VK_LEFT, VK_RIGHT};

use crate::kit::{Cx, Ui, VK_DELETE, utf16};

/// What a key did to a field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Typed {
    /// Nothing: the key is not the field's.
    No,
    /// The caret moved.
    Yes,
    Changed,
}

/// The caret and the selection's other end count characters.
#[derive(Clone, Default, Debug)]
pub struct Field {
    pub text: String,
    caret: usize,
    anchor: usize,
    scroll: f32,
    /// A password: dots are shown.
    pub hidden: bool,
    /// Where its text is, after it was drawn.
    area: Rect,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Field {
    pub fn with(text: &str) -> Self {
        let mut f = Self::default();
        f.set(text);
        f
    }

    /// One that shows dots.
    pub fn password() -> Self {
        Self {
            hidden: true,
            ..Default::default()
        }
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.caret = self.len();
        self.anchor = self.caret;
        self.scroll = 0.0;
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.len();
    }

    /// Selects a file's name without its extension.
    pub fn select_stem(&mut self) {
        let dot = self.text.rfind('.').filter(|i| *i > 0);
        self.anchor = 0;
        self.caret = dot.map_or(self.len(), |i| self.text[..i].chars().count());
    }

    fn byte(&self, at: usize) -> usize {
        self.text
            .char_indices()
            .nth(at)
            .map_or(self.text.len(), |(i, _)| i)
    }

    /// What is shown of its first `n` characters.
    fn shown(&self, n: usize) -> String {
        match self.hidden {
            true => "\u{2022}".repeat(n),
            false => self.text[..self.byte(n)].to_string(),
        }
    }

    fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    fn replace(&mut self, with: &str) {
        let (a, b) = self.selection();
        let (ba, bb) = (self.byte(a), self.byte(b));
        self.text.replace_range(ba..bb, with);
        self.caret = a + with.chars().count();
        self.anchor = self.caret;
    }

    /// The start of the word before `at`, or of the one after it.
    fn word(&self, at: usize, back: bool) -> usize {
        let t: Vec<char> = self.text.chars().collect();
        let mut i = at;
        for word in [!back, back] {
            while back && i > 0 && is_word(t[i - 1]) == word {
                i -= 1;
            }
            while !back && i < t.len() && is_word(t[i]) == word {
                i += 1;
            }
        }
        i
    }

    /// A character that was typed, control characters included.
    pub fn char(&mut self, ch: char, win: Option<Win>) -> Typed {
        match ch {
            '\u{8}' => {
                if self.caret == self.anchor {
                    self.anchor = self.caret.saturating_sub(1);
                }
                self.replace("");
                Typed::Changed
            }
            // Ctrl+Backspace: the word before the caret.
            '\u{7F}' => {
                self.anchor = self.word(self.caret, true);
                self.replace("");
                Typed::Changed
            }
            '\u{1}' => {
                self.select_all();
                Typed::Yes
            }
            '\u{3}' | '\u{18}' if self.hidden => Typed::No,
            '\u{3}' | '\u{18}' => {
                if self.caret == self.anchor {
                    self.select_all();
                }
                let (a, b) = self.selection();
                let (a, b) = (self.byte(a), self.byte(b));
                if let Some(win) = win {
                    let _ = crow_win32::clipboard::set_text(win, &self.text[a..b]);
                }
                if ch == '\u{18}' {
                    self.replace("");
                    return Typed::Changed;
                }
                Typed::Yes
            }
            '\u{16}' => {
                let t = win.and_then(crow_win32::clipboard::get_text);
                let t: String = t
                    .unwrap_or_default()
                    .trim_end_matches(['\r', '\n'])
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                self.replace(&t);
                Typed::Changed
            }
            c if c.is_control() => Typed::No,
            c => {
                self.replace(c.encode_utf8(&mut [0; 4]));
                Typed::Changed
            }
        }
    }

    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool) -> Typed {
        let n = self.len();
        let (a, b) = self.selection();
        let leave = !shift && a != b;
        let to = match vk {
            k if k == VK_LEFT.0 && ctrl => self.word(self.caret, true),
            k if k == VK_RIGHT.0 && ctrl => self.word(self.caret, false),
            k if k == VK_LEFT.0 && leave => a,
            k if k == VK_RIGHT.0 && leave => b,
            k if k == VK_LEFT.0 => self.caret.saturating_sub(1),
            k if k == VK_RIGHT.0 => (self.caret + 1).min(n),
            k if k == VK_HOME.0 => 0,
            k if k == VK_END.0 => n,
            VK_DELETE => {
                if a == b {
                    self.anchor = (self.caret + 1).min(n);
                }
                self.replace("");
                return Typed::Changed;
            }
            // Arrives as a character.
            k if k == VK_BACK.0 => return Typed::Yes,
            _ => return Typed::No,
        };
        self.caret = to;
        if !shift {
            self.anchor = to;
        }
        Typed::Yes
    }

    /// The character nearest to the mouse.
    fn at_mouse(&self, cx: &Cx<'_>) -> usize {
        let x = cx.at.0 - self.area.x + self.scroll;
        let mut best = (f32::MAX, 0);
        for i in 0..=self.len() {
            let t = utf16(&self.shown(i));
            let w = cx.r.measure(&t, &cx.st.body);
            if (w - x).abs() >= best.0 {
                break;
            }
            best = ((w - x).abs(), i);
        }
        best.1
    }

    /// Puts the caret where the mouse is; `extend` selects up to there.
    pub fn click(&mut self, cx: &Cx<'_>, extend: bool) {
        self.caret = self.at_mouse(cx);
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// The mouse went down on it: once, or for the second time (selects a word).
    pub fn press(&mut self, cx: &Cx<'_>, double: bool) {
        if !double {
            let shift = crow_win32::msg::key_down(crow_win32::msg::VK_SHIFT);
            return self.click(cx, shift);
        }
        let at = self.at_mouse(cx);
        let t: Vec<char> = self.text.chars().collect();
        let (mut a, mut b) = (at, at);
        while a > 0 && is_word(t[a - 1]) {
            a -= 1;
        }
        while b < t.len() && is_word(t[b]) {
            b += 1;
        }
        (self.anchor, self.caret) = (a, b);
    }

    /// Draws it in a box. `hint` shows while it is empty.
    pub fn draw<I: Copy + PartialEq>(
        &mut self,
        ui: &mut Ui<'_, '_, I>,
        r: Rect,
        id: I,
        focused: bool,
        glyph: Option<char>,
        hint: &str,
    ) {
        ui.c.fill_round_rect(r, 8.0, CARD);
        let edge = r.inset(0.5, 0.5);
        if focused {
            ui.c.stroke_round_rect(edge, 7.5, ACCENT, 1.0);
        } else if ui.hot(id) {
            ui.c.stroke_round_rect(edge, 7.5, BORDER, 1.0);
        }
        ui.hit(r, id);
        let mut x = r.x + 10.0;
        if let Some(g) = glyph {
            let at = Rect::new(r.x + 8.0, r.y, 18.0, r.h);
            ui.glyph(g, &ui.st.glyph, at, MUTED);
            x += 22.0;
        }
        let area = Rect::new(x, r.y, r.right() - x - 10.0, r.h);
        self.area = area;
        let at = |n: usize| {
            let t = utf16(&self.shown(n));
            ui.r.measure(&t, &ui.st.body)
        };
        let (a, b) = self.selection();
        let (caret, from, to) = (at(self.caret), at(a), at(b));
        if !focused {
            self.scroll = 0.0;
        } else if caret - self.scroll > area.w - 2.0 {
            self.scroll = caret - area.w + 2.0;
        } else if caret < self.scroll {
            self.scroll = caret;
        }
        let left = area.x - self.scroll;
        ui.clip(Rect::new(area.x - 1.0, r.y, area.w + 3.0, r.h), |ui| {
            if self.text.is_empty() {
                // Beside the caret, not under it.
                let at = Rect::new(area.x + 3.0, area.y, area.w - 3.0, area.h);
                ui.text(hint, &ui.st.body, at, FAINT);
            }
            if focused && a != b {
                let sel = Rect::new(left + from, r.y + (r.h - 20.0) / 2.0, to - from, 20.0);
                ui.c.fill_rect(sel, ACCENT.with_alpha(0.45));
            }
            let wide = if focused {
                Rect::new(left, r.y, 8000.0, r.h)
            } else {
                area
            };
            ui.text(&self.shown(self.len()), &ui.st.body, wide, TEXT);
            if focused && a == b {
                let line = Rect::new(left + caret, r.y + (r.h - 16.0) / 2.0, 1.5, 16.0);
                ui.c.fill_rect(line, ACCENT);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_edits_text() {
        let mut f = Field::with("abc");
        assert_eq!(f.char('d', None), Typed::Changed);
        f.key(VK_LEFT.0, false, false);
        f.key(VK_LEFT.0, false, true);
        f.char('X', None);
        assert_eq!(f.text, "abXd");
        f.char('\u{8}', None);
        f.key(VK_HOME.0, false, false);
        f.key(VK_DELETE, false, false);
        assert_eq!(f.text, "bd");
        f.set("one two.txt");
        f.char('\u{7F}', None);
        assert_eq!(f.text, "one two.");
        f.set("report.final.docx");
        f.select_stem();
        f.char('ü', None);
        assert_eq!(f.text, "ü.docx");
        f.set("one two");
        f.key(VK_LEFT.0, true, false);
        f.char('-', None);
        assert_eq!(f.text, "one -two");
        f.key(VK_HOME.0, false, false);
        f.key(VK_RIGHT.0, true, false);
        f.char('+', None);
        assert_eq!(f.text, "one -+two");
    }
}
