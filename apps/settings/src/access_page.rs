//! Settings > Accessibility: Sticky Keys, Filter Keys and Toggle Keys with their keyboard
//! shortcuts (the "press Shift five times" box players turn off), animation effects,
//! always-underlined access keys, and how long notifications stay (`crow_win32::access`).

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, MUTED, TEXT};
use crow_win32::access::{self, Helper, Keys, Prefs};

const ROW_H: f32 = 64.0;
const GAP: f32 = 8.0;
const HEAD: f32 = 36.0;

/// Notification durations offered, seconds.
const DURATIONS: [(u32, &str); 6] = [
    (5, "5 s"),
    (7, "7 s"),
    (15, "15 s"),
    (30, "30 s"),
    (60, "1 min"),
    (300, "5 min"),
];

pub const LINKS: [(&str, &str); 3] = [
    ("Text size", "ms-settings:easeofaccess-display"),
    ("Narrator", "ms-settings:easeofaccess-narrator"),
    (
        "Accessibility in Windows Settings",
        "ms-settings:easeofaccess",
    ),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Switch {
    On(Keys),
    Shortcut(Keys),
    Animations,
    Underline,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Switch(Switch),
    Duration(u32),
    Link(usize),
}

/// Rows: heading or (switch, title, subtitle).
enum Row {
    Head(&'static str),
    Switch(Switch, &'static str, &'static str),
    Durations,
}

const ROWS: [Row; 12] = [
    Row::Head("Keyboard"),
    Row::Switch(
        Switch::On(Keys::Sticky),
        "Sticky keys",
        "Press Shift, Ctrl, Alt or the Windows key one at a time for shortcuts",
    ),
    Row::Switch(
        Switch::Shortcut(Keys::Sticky),
        "Sticky keys shortcut",
        "Pressing Shift five times turns Sticky keys on (the box that pops up in games)",
    ),
    Row::Switch(
        Switch::On(Keys::Filter),
        "Filter keys",
        "Ignore brief or repeated keystrokes",
    ),
    Row::Switch(
        Switch::Shortcut(Keys::Filter),
        "Filter keys shortcut",
        "Holding the right Shift key for eight seconds turns Filter keys on",
    ),
    Row::Switch(
        Switch::On(Keys::Toggle),
        "Toggle keys",
        "A tone when Caps Lock, Num Lock or Scroll Lock is pressed",
    ),
    Row::Switch(
        Switch::Shortcut(Keys::Toggle),
        "Toggle keys shortcut",
        "Holding Num Lock for five seconds turns Toggle keys on",
    ),
    Row::Head("Visual effects"),
    Row::Switch(
        Switch::Animations,
        "Animation effects",
        "Windows and controls animate as they open, close and change",
    ),
    Row::Switch(
        Switch::Underline,
        "Always underline access keys",
        "Show the underlined letter of menu items and buttons without pressing Alt",
    ),
    Row::Durations,
    Row::Head("More"),
];

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    pill: TextStyle,
    button: TextStyle,
}

pub struct AccessPage {
    prefs: Prefs,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl AccessPage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            prefs: access::read(),
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                pill: r.text_style(FONT, 12.0, S, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        })
    }

    pub fn refresh(&mut self) {
        self.prefs = access::read();
    }

    fn layout(area: Rect) -> (Vec<(&'static Row, Rect)>, Vec<Rect>) {
        let mut y = area.y;
        let mut out = Vec::new();
        for r in &ROWS {
            let h = match r {
                Row::Head(_) => HEAD,
                _ => ROW_H,
            };
            out.push((r, Rect::new(area.x, y, area.w, h)));
            y += h + if matches!(r, Row::Head(_)) { 0.0 } else { GAP };
        }
        let w = (area.w - 2.0 * 8.0) / 3.0;
        let links = (0..LINKS.len())
            .map(|i| Rect::new(area.x + i as f32 * (w + 8.0), y, w, 40.0))
            .collect();
        (out, links)
    }

    fn switch_rect(row: Rect) -> Rect {
        Rect::new(
            row.right() - 16.0 - 44.0,
            row.y + (ROW_H - 22.0) / 2.0,
            44.0,
            22.0,
        )
    }

    fn pills(row: Rect) -> Vec<(u32, &'static str, Rect)> {
        let w = 58.0;
        let x0 = row.right() - 14.0 - DURATIONS.len() as f32 * (w + 4.0) + 4.0;
        DURATIONS
            .iter()
            .enumerate()
            .map(|(i, (s, l))| {
                (
                    *s,
                    *l,
                    Rect::new(
                        x0 + i as f32 * (w + 4.0),
                        row.y + (ROW_H - 30.0) / 2.0,
                        w,
                        30.0,
                    ),
                )
            })
            .collect()
    }

    pub fn content_height(&self, area: Rect) -> f32 {
        Self::layout(area).1[0].bottom() + 16.0 - area.y
    }

    fn state(&self, s: Switch) -> Option<bool> {
        let p = &self.prefs;
        let helper = |k: Keys| match k {
            Keys::Sticky => p.sticky,
            Keys::Filter => p.filter,
            Keys::Toggle => p.toggle,
        };
        match s {
            Switch::On(k) => helper(k).map(|h| h.on),
            Switch::Shortcut(k) => helper(k).map(|h| h.shortcut),
            Switch::Animations => p.animations,
            Switch::Underline => p.underline_keys,
        }
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        let (rows, links) = Self::layout(area);
        for (row, r) in rows {
            if !r.contains(x, y) {
                continue;
            }
            return match row {
                Row::Switch(s, ..) => Some(Hit::Switch(*s)),
                Row::Durations => Self::pills(r)
                    .into_iter()
                    .find(|(_, _, p)| p.contains(x, y))
                    .map(|(s, ..)| Hit::Duration(s)),
                Row::Head(_) => None,
            };
        }
        links.iter().position(|r| r.contains(x, y)).map(Hit::Link)
    }

    pub fn apply(&mut self, hit: Hit) -> Option<(String, bool)> {
        let r = match hit {
            Hit::Switch(s) => {
                let cur = self.state(s)?;
                match s {
                    Switch::On(k) | Switch::Shortcut(k) => {
                        let mut h: Helper = match k {
                            Keys::Sticky => self.prefs.sticky,
                            Keys::Filter => self.prefs.filter,
                            Keys::Toggle => self.prefs.toggle,
                        }?;
                        if matches!(s, Switch::On(_)) {
                            h.on = !cur;
                        } else {
                            h.shortcut = !cur;
                        }
                        access::set_helper(k, h)
                    }
                    Switch::Animations => access::set_animations(!cur),
                    Switch::Underline => access::set_underline_keys(!cur),
                }
            }
            Hit::Duration(sec) => access::set_message_seconds(sec),
            Hit::Link(i) => crow_win32::shell::open(LINKS[i].1),
        };
        self.refresh();
        r.err()
            .map(|e| (format!("Couldn't change that: {}", e.message()), true))
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
        let (rows, links) = Self::layout(area);
        for (row, r) in rows {
            match row {
                Row::Head(t) => c.text(
                    &utf16(t),
                    &self.st.head,
                    Rect::new(r.x + 4.0, r.y, r.w, r.h),
                    TEXT,
                ),
                Row::Switch(s, title, sub) => {
                    let hov = hover == Some(Hit::Switch(*s));
                    c.fill_round_rect(r, 12.0, if hov { CARD_HOVER } else { CARD });
                    let sw = Self::switch_rect(r);
                    c.text(
                        &utf16(title),
                        &self.st.title,
                        Rect::new(r.x + 18.0, r.y + 12.0, sw.x - r.x - 28.0, 22.0),
                        TEXT,
                    );
                    c.text(
                        &utf16(sub),
                        &self.st.sub,
                        Rect::new(r.x + 18.0, r.y + 34.0, sw.x - r.x - 28.0, 18.0),
                        MUTED,
                    );
                    match self.state(*s) {
                        Some(on) => {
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
                        None => c.text(
                            &utf16("Not readable"),
                            &self.st.sub,
                            Rect::new(sw.x - 60.0, r.y, 110.0, r.h),
                            FAINT,
                        ),
                    }
                }
                Row::Durations => {
                    c.fill_round_rect(r, 12.0, CARD);
                    let pills = Self::pills(r);
                    let first = pills[0].2.x;
                    c.text(
                        &utf16("Show notifications for"),
                        &self.st.title,
                        Rect::new(r.x + 18.0, r.y + 12.0, first - r.x - 28.0, 22.0),
                        TEXT,
                    );
                    c.text(
                        &utf16("How long a notification stays before it goes"),
                        &self.st.sub,
                        Rect::new(r.x + 18.0, r.y + 34.0, first - r.x - 28.0, 18.0),
                        MUTED,
                    );
                    for (sec, label, pr) in pills {
                        let on = self.prefs.message_seconds == Some(sec);
                        let bg = if on {
                            ACCENT
                        } else if hover == Some(Hit::Duration(sec)) {
                            CARD_HOVER
                        } else {
                            Color::rgba(255, 255, 255, 0.06)
                        };
                        c.fill_round_rect(pr, 8.0, bg);
                        c.text(
                            &utf16(label),
                            &self.st.pill,
                            pr,
                            if on { TEXT } else { MUTED },
                        );
                    }
                }
            }
        }
        for (i, lr) in links.iter().enumerate() {
            c.fill_round_rect(
                *lr,
                10.0,
                if hover == Some(Hit::Link(i)) {
                    CARD_HOVER
                } else {
                    CARD
                },
            );
            c.text(&utf16(LINKS[i].0), &self.st.button, *lr, TEXT);
        }
    }
}
