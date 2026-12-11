//! Settings > Mouse & keyboard: primary button, pointer speed, "Enhance pointer precision"
//! (mouse acceleration), wheel scrolling, scrolling inactive windows, double-click speed,
//! ClickLock, snapping to buttons, hovering, key repeat delay and rate, and the text cursor
//! (`crow_win32::inputprefs`).
//!
//! Sliders follow the cursor while the button is held and apply when it is let go, so
//! Windows saves and broadcasts each setting once, not on every mouse move.

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, MUTED, TEXT};
use crow_win32::inputprefs::{self, NO_BLINK, PAGE_SCROLL, Prefs};

use crate::page::Act;

const ROW_H: f32 = 64.0;
const GAP: f32 = 8.0;
const HEAD: f32 = 36.0;
const SLIDER_W: f32 = 260.0;

pub const LINKS: [(&str, Act); 4] = [
    ("Mouse pointers", Act::Go(crate::SEC_POINTERS)),
    ("Game controllers", Act::Go(crate::SEC_GAMEPADS)),
    ("Keyboard layouts", Act::Go(crate::SEC_REGION)),
    ("Typing & clipboard", Act::Go(crate::SEC_TYPING)),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slider {
    PointerSpeed,
    ScrollLines,
    DoubleClick,
    RepeatDelay,
    RepeatRate,
    ScrollChars,
    LockTime,
    Hover,
    /// Its last step is "doesn't blink".
    Blink,
    CaretWidth,
}

impl Slider {
    fn range(self) -> (u32, u32) {
        match self {
            Slider::PointerSpeed => (1, 20),
            Slider::ScrollLines => (1, 100),
            Slider::DoubleClick => (200, 900),
            Slider::RepeatDelay => (0, 3),
            Slider::RepeatRate => (0, 31),
            Slider::ScrollChars => (1, 20),
            // In tenths of a second, as the two below.
            Slider::LockTime => (2, 22),
            Slider::Hover => (1, 20),
            Slider::Blink => (2, 13),
            Slider::CaretWidth => (1, 20),
        }
    }
}

/// The last step of [`Slider::Blink`].
const STILL: u32 = 13;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Switch {
    Precision,
    ScrollInactive,
    ClickLock,
    Snap,
    Reverse,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// Left (`false`) or right (`true`) primary button.
    Primary(bool),
    /// Lines (`false`) or a screen at a time (`true`).
    ScrollPage(bool),
    Slider(Slider, u32),
    Switch(Switch),
    Link(usize),
}

impl Hit {
    /// As a number, for [`crate::page::Page::hit`].
    pub fn code(self) -> usize {
        match self {
            Hit::Primary(right) => usize::from(right),
            Hit::ScrollPage(page) => 2 + usize::from(page),
            Hit::Switch(s) => 4 + s as usize,
            Hit::Slider(s, _) => 10 + s as usize,
            Hit::Link(i) => 30 + i,
        }
    }

    /// The other way round; a slider without where it was clicked.
    pub fn from_code(c: usize) -> Option<Self> {
        Some(match c {
            0 | 1 => Hit::Primary(c == 1),
            2 | 3 => Hit::ScrollPage(c == 3),
            4 => Hit::Switch(Switch::Precision),
            5 => Hit::Switch(Switch::ScrollInactive),
            6 => Hit::Switch(Switch::ClickLock),
            7 => Hit::Switch(Switch::Snap),
            8 => Hit::Switch(Switch::Reverse),
            10..30 => Hit::Slider(Slider::PointerSpeed, 0),
            _ => Hit::Link(c.checked_sub(30).filter(|i| *i < LINKS.len())?),
        })
    }
}

enum Row {
    Pills(&'static str, &'static str, [(&'static str, Hit); 2]),
    Slider(Slider, &'static str),
    Switch(Switch, &'static str, &'static str),
    /// What of these is connected.
    Others(&'static str),
}

const MOUSE: [Row; 14] = [
    Row::Pills(
        "Primary mouse button",
        "The button that clicks; the other one opens menus",
        [("Left", Hit::Primary(false)), ("Right", Hit::Primary(true))],
    ),
    Row::Slider(Slider::PointerSpeed, "Mouse pointer speed"),
    Row::Switch(
        Switch::Precision,
        "Enhance pointer precision",
        "Mouse acceleration: fast movements carry the pointer further. Most players turn it off.",
    ),
    Row::Pills(
        "Roll the wheel to scroll",
        "Several lines at a time, or a whole screen",
        [
            ("Lines", Hit::ScrollPage(false)),
            ("One screen", Hit::ScrollPage(true)),
        ],
    ),
    Row::Slider(Slider::ScrollLines, "Lines to scroll at a time"),
    Row::Switch(
        Switch::Reverse,
        "Reverse the wheel",
        "Down scrolls up, as on a phone. Counts from the next sign-in",
    ),
    Row::Switch(
        Switch::ScrollInactive,
        "Scroll inactive windows when hovering over them",
        "The wheel scrolls the window under the pointer without clicking it first",
    ),
    Row::Slider(Slider::ScrollChars, "Characters to scroll sideways"),
    Row::Slider(Slider::DoubleClick, "Double-click speed"),
    Row::Switch(
        Switch::ClickLock,
        "ClickLock",
        "Select or drag without holding the button down: hold it a moment, then click to let go",
    ),
    Row::Slider(Slider::LockTime, "Hold for ClickLock"),
    Row::Switch(
        Switch::Snap,
        "Move the pointer to the default button",
        "In dialog boxes it goes to OK or Apply by itself",
    ),
    Row::Slider(Slider::Hover, "Hover time"),
    Row::Others("Touchpad, touch screen and pen"),
];

const KEYBOARD: [Row; 4] = [
    Row::Slider(Slider::RepeatDelay, "Repeat delay"),
    Row::Slider(Slider::RepeatRate, "Repeat rate"),
    Row::Slider(Slider::Blink, "Cursor blinking"),
    Row::Slider(Slider::CaretWidth, "Cursor width"),
];

/// Headings (y, title), rows with their rectangles, and the links, top to bottom.
type Layout = (
    Vec<(f32, &'static str)>,
    Vec<(&'static Row, Rect)>,
    Vec<Rect>,
);

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    value: TextStyle,
    pill: TextStyle,
    button: TextStyle,
}

pub struct InputPage {
    prefs: Prefs,
    others: inputprefs::Others,
    /// A slider being dragged: shown at this value until the button is let go.
    preview: Option<(Slider, u32)>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl InputPage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            prefs: inputprefs::read(),
            others: inputprefs::others(),
            preview: None,
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                value: r.text_style(FONT, 12.0, N, Align::Trailing)?,
                pill: r.text_style(FONT, 12.0, S, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        })
    }

    pub fn refresh(&mut self) {
        self.prefs = inputprefs::read();
        self.others = inputprefs::others();
    }

    /// The slider's value now (the dragged value while dragging).
    fn value(&self, s: Slider) -> Option<u32> {
        if let Some((d, v)) = self.preview
            && d == s
        {
            return Some(v);
        }
        let p = &self.prefs;
        match s {
            Slider::PointerSpeed => p.pointer_speed,
            Slider::ScrollLines => p.scroll_lines.filter(|&l| l != PAGE_SCROLL),
            Slider::DoubleClick => Some(p.double_click_ms),
            Slider::RepeatDelay => p.repeat_delay,
            Slider::RepeatRate => p.repeat_rate,
            Slider::ScrollChars => p.scroll_chars,
            Slider::LockTime => p.click_lock_ms.map(|ms| ms / 100),
            Slider::Hover => p.hover_ms.map(|ms| ms / 100),
            Slider::Blink if p.blink_ms == NO_BLINK => Some(STILL),
            Slider::Blink => Some((p.blink_ms / 100).min(STILL - 1)),
            Slider::CaretWidth => p.caret_width,
        }
    }

    fn value_text(s: Slider, v: u32) -> String {
        match s {
            Slider::PointerSpeed => format!("{v}{}", if v == 10 { " (default)" } else { "" }),
            Slider::ScrollLines => format!("{v} line{}", if v == 1 { "" } else { "s" }),
            Slider::DoubleClick => format!("{v} ms"),
            Slider::RepeatDelay => format!("about {} ms", 250 * (v + 1)),
            // 0 is about 2.5 repeats a second, 31 about 30.
            Slider::RepeatRate => {
                format!("about {:.0} per second", 2.5 + v as f32 * 27.5 / 31.0)
            }
            Slider::ScrollChars => {
                format!("{v} character{}", if v == 1 { "" } else { "s" })
            }
            Slider::LockTime => format!("{:.1} seconds", v as f32 / 10.0),
            Slider::Hover => format!("{} ms", v * 100),
            Slider::Blink if v >= STILL => "Doesn't blink".into(),
            Slider::Blink => format!("every {:.1} seconds", v as f32 / 5.0),
            Slider::CaretWidth => format!("{v} pixel{}", if v == 1 { "" } else { "s" }),
        }
    }

    fn sub_text(s: Slider) -> &'static str {
        match s {
            Slider::PointerSpeed => "How far the pointer moves for a movement of the mouse",
            Slider::ScrollLines => "Lines moved by one notch of the wheel",
            Slider::DoubleClick => {
                "The longest gap between two clicks that still counts as a double-click"
            }
            Slider::RepeatDelay => "How long a key is held before it starts repeating",
            Slider::RepeatRate => "How fast a held key repeats",
            Slider::ScrollChars => "Moved by one notch of a wheel that is tilted to the side",
            Slider::LockTime => "How long the button is held until it stays down",
            Slider::Hover => "How long the pointer rests on something until it counts",
            Slider::Blink => "The line in text where you type",
            Slider::CaretWidth => "How wide that line is; apps see it when they start again",
        }
    }

    // Layout: "Mouse" heading, its rows, "Keyboard" heading, its rows, then links.
    fn rows(&self, area: Rect) -> Layout {
        let mut y = area.y;
        let mut heads = Vec::new();
        let mut rows = Vec::new();
        for (title, list) in [("Mouse", &MOUSE[..]), ("Keyboard", &KEYBOARD[..])] {
            heads.push((y, title));
            y += HEAD;
            for r in list {
                rows.push((r, Rect::new(area.x, y, area.w, ROW_H)));
                y += ROW_H + GAP;
            }
            y += GAP;
        }
        let w = (area.w - 2.0 * 8.0) / 3.0;
        let links = (0..LINKS.len())
            .map(|i| {
                let (line, at) = ((i / 3) as f32, (i % 3) as f32);
                Rect::new(area.x + at * (w + 8.0), y + line * 48.0, w, 40.0)
            })
            .collect();
        (heads, rows, links)
    }

    /// Where the row called `title` is.
    pub fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        let (_, rows, _) = self.rows(area);
        let named = |r: &Row| match r {
            Row::Pills(t, ..) | Row::Slider(_, t) | Row::Switch(_, t, _) | Row::Others(t) => {
                t.eq_ignore_ascii_case(title)
            }
        };
        rows.iter().find(|(r, _)| named(r)).map(|r| r.1)
    }

    fn track(row: Rect) -> Rect {
        Rect::new(row.right() - 18.0 - SLIDER_W, row.y + 40.0, SLIDER_W, 6.0)
    }

    fn pills(row: Rect, n: usize) -> Vec<Rect> {
        let w = 104.0;
        let x0 = row.right() - 14.0 - n as f32 * (w + 4.0) + 4.0;
        (0..n)
            .map(|i| {
                Rect::new(
                    x0 + i as f32 * (w + 4.0),
                    row.y + (ROW_H - 30.0) / 2.0,
                    w,
                    30.0,
                )
            })
            .collect()
    }

    fn switch(row: Rect) -> Rect {
        Rect::new(
            row.right() - 16.0 - 44.0,
            row.y + (ROW_H - 22.0) / 2.0,
            44.0,
            22.0,
        )
    }

    pub fn content_height(&self, area: Rect) -> f32 {
        let (_, _, links) = self.rows(area);
        links.last().map_or(0.0, |l| l.bottom() + 16.0 - area.y)
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        let (_, rows, links) = self.rows(area);
        for (row, r) in rows {
            if !r.contains(x, y) {
                continue;
            }
            match row {
                Row::Pills(_, _, opts) => {
                    return Self::pills(r, 2)
                        .into_iter()
                        .zip(opts)
                        .find(|(p, _)| p.contains(x, y))
                        .map(|(_, (_, h))| *h);
                }
                Row::Slider(s, _) => {
                    let t = Self::track(r);
                    if x < t.x - 10.0 || x > t.right() + 10.0 {
                        return None;
                    }
                    if *s == Slider::ScrollLines && self.prefs.scroll_lines == Some(PAGE_SCROLL) {
                        return None; // off while the wheel scrolls a screen at a time
                    }
                    return Some(Self::slider_at(r, *s, x));
                }
                Row::Switch(s, _, _) => return Some(Hit::Switch(*s)),
                Row::Others(_) => return None,
            }
        }
        links.iter().position(|r| r.contains(x, y)).map(Hit::Link)
    }

    /// Slider `s` dragged to `x`.
    pub fn slider_at(area: Rect, s: Slider, x: f32) -> Hit {
        let t = Self::track(Rect::new(area.x, area.y, area.w, ROW_H));
        let (lo, hi) = s.range();
        let f = ((x - t.x) / t.w).clamp(0.0, 1.0);
        Hit::Slider(s, lo + (f * (hi - lo) as f32).round() as u32)
    }

    /// An arrow key on the slider whose [`Hit::code`] this is, if it is one.
    pub fn nudge(&mut self, code: usize, by: f32) -> Option<Option<(String, bool)>> {
        let s = MOUSE.iter().chain(&KEYBOARD).find_map(|r| match r {
            Row::Slider(s, _) if Hit::Slider(*s, 0).code() == code => Some(*s),
            _ => None,
        })?;
        let (lo, hi) = s.range();
        let step = ((hi - lo) as f32 * by.abs()).round().max(1.0) as u32;
        let now = self.value(s).unwrap_or(lo);
        let to = match by < 0.0 {
            true => now.saturating_sub(step).max(lo),
            false => (now + step).min(hi),
        };
        Some(self.apply(Hit::Slider(s, to)))
    }

    /// The slider being dragged, as the click that would apply its shown value.
    pub fn dragged(&self) -> Option<Hit> {
        self.preview.map(|(s, v)| Hit::Slider(s, v))
    }

    /// Shows a dragged slider's value without applying it.
    pub fn preview(&mut self, hit: Hit) {
        if let Hit::Slider(s, v) = hit {
            self.preview = Some((s, v));
        }
    }

    /// Applies a click (or the end of a slider drag); returns an error to show, if any.
    pub fn apply(&mut self, hit: Hit) -> Option<(String, bool)> {
        self.preview = None;
        let r = match hit {
            Hit::Primary(right) => inputprefs::set_swap_buttons(right),
            Hit::ScrollPage(page) => {
                inputprefs::set_scroll_lines(if page { PAGE_SCROLL } else { 3 })
            }
            Hit::Slider(s, v) => match s {
                Slider::PointerSpeed => inputprefs::set_pointer_speed(v),
                Slider::ScrollLines => inputprefs::set_scroll_lines(v),
                Slider::DoubleClick => inputprefs::set_double_click(v),
                Slider::RepeatDelay => inputprefs::set_repeat_delay(v),
                Slider::RepeatRate => inputprefs::set_repeat_rate(v),
                Slider::ScrollChars => inputprefs::set_scroll_chars(v),
                Slider::LockTime => inputprefs::set_click_lock_ms(v * 100),
                Slider::Hover => inputprefs::set_hover(v * 100),
                Slider::Blink if v >= STILL => inputprefs::set_blink(NO_BLINK),
                Slider::Blink => inputprefs::set_blink(v * 100),
                Slider::CaretWidth => inputprefs::set_caret_width(v),
            },
            Hit::Switch(Switch::ClickLock) => {
                inputprefs::set_click_lock(!self.prefs.click_lock.unwrap_or(false))
            }
            Hit::Switch(Switch::Snap) => {
                inputprefs::set_snap_to_button(!self.prefs.snap_to_button.unwrap_or(false))
            }
            Hit::Switch(Switch::Reverse) => crow_win32::ownpage::WHEEL_REVERSED.flip(),
            Hit::Switch(Switch::Precision) => {
                inputprefs::set_precision(!self.prefs.precision.unwrap_or(false))
            }
            Hit::Switch(Switch::ScrollInactive) => {
                inputprefs::set_scroll_inactive(!self.prefs.scroll_inactive.unwrap_or(false))
            }
            Hit::Link(_) => Ok(()), // `main` goes there
        };
        self.refresh();
        r.err()
            .map(|e| (format!("Couldn't change that: {}", e.message()), true))
    }

    fn row_text(&self, c: &mut Canvas<'_>, r: Rect, title: &str, sub: &str, right: f32) {
        c.text(
            &utf16(title),
            &self.st.title,
            Rect::new(r.x + 18.0, r.y + 12.0, right - r.x - 28.0, 22.0),
            TEXT,
        );
        c.text(
            &utf16(sub),
            &self.st.sub,
            Rect::new(r.x + 18.0, r.y + 34.0, right - r.x - 28.0, 18.0),
            MUTED,
        );
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
        let (heads, rows, links) = self.rows(area);
        for (y, t) in heads {
            c.text(
                &utf16(t),
                &self.st.head,
                Rect::new(area.x + 4.0, y, area.w, HEAD),
                TEXT,
            );
        }
        let p = &self.prefs;
        for (row, r) in rows {
            match row {
                Row::Pills(title, sub, opts) => {
                    c.fill_round_rect(r, 12.0, CARD);
                    let pills = Self::pills(r, 2);
                    self.row_text(c, r, title, sub, pills[0].x);
                    for (pr, (label, h)) in pills.iter().zip(opts) {
                        let on = match h {
                            Hit::Primary(right) => p.swap_buttons == *right,
                            Hit::ScrollPage(page) => {
                                p.scroll_lines.is_some_and(|l| (l == PAGE_SCROLL) == *page)
                            }
                            _ => false,
                        };
                        let bg = if on {
                            ACCENT
                        } else if hover == Some(*h) {
                            CARD_HOVER
                        } else {
                            Color::rgba(255, 255, 255, 0.06)
                        };
                        c.fill_round_rect(*pr, 8.0, bg);
                        c.text(
                            &utf16(label),
                            &self.st.pill,
                            *pr,
                            if on { TEXT } else { MUTED },
                        );
                    }
                }
                Row::Slider(s, title) => {
                    c.fill_round_rect(r, 12.0, CARD);
                    let t = Self::track(r);
                    self.row_text(c, r, title, Self::sub_text(*s), t.x);
                    let v = self.value(*s);
                    let disabled = v.is_none();
                    let text = match v {
                        Some(v) => Self::value_text(*s, v),
                        None if *s == Slider::ScrollLines => "Off: a screen at a time".into(),
                        None => "Not readable".into(),
                    };
                    c.text(
                        &utf16(&text),
                        &self.st.value,
                        Rect::new(t.x, r.y + 10.0, t.w, 22.0),
                        if disabled { FAINT } else { TEXT },
                    );
                    c.fill_round_rect(t, 3.0, Color::rgba(255, 255, 255, 0.14));
                    if let Some(v) = v {
                        let (lo, hi) = s.range();
                        let f = (v.clamp(lo, hi) - lo) as f32 / (hi - lo).max(1) as f32;
                        let kx = t.x + f * t.w;
                        c.fill_round_rect(Rect::new(t.x, t.y, kx - t.x, t.h), 3.0, ACCENT);
                        c.fill_ellipse(kx, t.y + 3.0, 8.0, 8.0, TEXT);
                        c.stroke_ellipse(kx, t.y + 3.0, 8.0, 8.0, ACCENT, 2.0);
                    }
                }
                Row::Others(title) => {
                    c.fill_round_rect(r, 12.0, CARD);
                    self.row_text(c, r, title, &self.others.text(), r.right());
                }
                Row::Switch(s, title, sub) => {
                    let hov = hover == Some(Hit::Switch(*s));
                    c.fill_round_rect(r, 12.0, if hov { CARD_HOVER } else { CARD });
                    let sw = Self::switch(r);
                    self.row_text(c, r, title, sub, sw.x);
                    let on = match s {
                        Switch::Precision => p.precision,
                        Switch::ScrollInactive => p.scroll_inactive,
                        Switch::ClickLock => p.click_lock,
                        Switch::Snap => p.snap_to_button,
                        Switch::Reverse => Some(crow_win32::ownpage::WHEEL_REVERSED.on()),
                    };
                    let Some(on) = on else {
                        c.text(
                            &utf16("Not readable"),
                            &self.st.value,
                            Rect::new(sw.x - 120.0, r.y, 160.0, r.h),
                            FAINT,
                        );
                        continue;
                    };
                    c.fill_round_rect(
                        sw,
                        11.0,
                        if on {
                            ACCENT
                        } else {
                            Color::rgba(255, 255, 255, 0.16)
                        },
                    );
                    let kx = if on { sw.right() - 11.0 } else { sw.x + 11.0 };
                    c.fill_ellipse(kx, sw.y + 11.0, 8.0, 8.0, TEXT);
                }
            }
        }
        for (i, r) in links.iter().enumerate() {
            let bg = if hover == Some(Hit::Link(i)) {
                CARD_HOVER
            } else {
                CARD
            };
            c.fill_round_rect(*r, 10.0, bg);
            c.text(&utf16(LINKS[i].0), &self.st.button, *r, TEXT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Hit, InputPage, Slider, Switch};

    #[test]
    fn clicks_as_numbers() {
        for h in [
            Hit::Primary(true),
            Hit::ScrollPage(false),
            Hit::Switch(Switch::Precision),
            Hit::Switch(Switch::Snap),
            Hit::Switch(Switch::Reverse),
            Hit::Link(3),
        ] {
            assert_eq!(Hit::from_code(h.code()), Some(h));
        }
        let slider = Hit::from_code(Hit::Slider(Slider::CaretWidth, 3).code());
        assert!(matches!(slider, Some(Hit::Slider(..))));
        assert_eq!(Hit::from_code(30 + super::LINKS.len()), None);
    }

    #[test]
    fn value_texts() {
        assert_eq!(
            InputPage::value_text(Slider::PointerSpeed, 10),
            "10 (default)"
        );
        assert_eq!(InputPage::value_text(Slider::ScrollLines, 1), "1 line");
        assert_eq!(
            InputPage::value_text(Slider::RepeatDelay, 0),
            "about 250 ms"
        );
        assert_eq!(
            InputPage::value_text(Slider::RepeatRate, 31),
            "about 30 per second"
        );
        assert_eq!(InputPage::value_text(Slider::Blink, 5), "every 1.0 seconds");
        assert_eq!(InputPage::value_text(Slider::Blink, 13), "Doesn't blink");
        assert_eq!(InputPage::value_text(Slider::LockTime, 12), "1.2 seconds");
    }
}
