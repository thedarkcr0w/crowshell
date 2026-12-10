//! Settings > Sound: output and input devices (default marked) and the apps playing on the
//! default output, each with a level slider and mute. Read when the page opens and when the
//! window is activated; changes apply at once.

use std::collections::HashMap;

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, GREEN, MUTED, TEXT};
use crow_win32::sound::{self, AppSession, Device};

use crate::page::Act;

const ROW_H: f32 = 56.0;
const HEAD_H: f32 = 40.0;
const GAP: f32 = 6.0;
const LINKS_H: f32 = 52.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// Slider of a row, with the level at the click.
    Level(usize, u32),
    Mute(usize),
    Link(usize),
    /// "Make default" on a device row.
    MakeDefault(usize),
    /// "Use for calls" on a device row.
    Calls(usize),
}

pub const LINKS: [(&str, Act); 3] = [
    ("Format, balance and enhancements", Act::Panel("mmsys.cpl")),
    ("Microphones", Act::Panel("mmsys.cpl,,1")),
    ("Sounds of events", Act::Go(crate::SEC_SOUNDS)),
];

enum Line {
    Head(&'static str),
    Device(usize),
    App(usize),
    Empty(&'static str),
}

struct Styles {
    head: TextStyle,
    name: TextStyle,
    sub: TextStyle,
    value: TextStyle,
    glyph: TextStyle,
    link: TextStyle,
}

pub struct SoundPage {
    devices: Vec<Device>,
    apps: Vec<AppSession>,
    pub error: Option<String>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl SoundPage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            devices: Vec::new(),
            apps: Vec::new(),
            error: None,
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                name: r.text_style(FONT, 12.5, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.0, N, Align::Leading)?,
                value: r.text_style(FONT, 12.0, N, Align::Trailing)?,
                glyph: r.text_style(FONT_ICONS, 16.0, N, Align::Center)?,
                link: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        };
        p.refresh();
        Ok(p)
    }

    pub fn refresh(&mut self) {
        match sound::devices() {
            Ok(d) => {
                self.devices = d;
                self.error = None;
            }
            Err(e) => self.error = Some(format!("Can't read audio devices: {}", e.message())),
        }
        self.apps = sound::sessions().unwrap_or_default();
    }

    fn lines(&self) -> Vec<Line> {
        let mut v = vec![Line::Head("Output")];
        let outs: Vec<usize> = (0..self.devices.len())
            .filter(|&i| self.devices[i].output)
            .collect();
        if outs.is_empty() {
            v.push(Line::Empty("No output device"));
        }
        v.extend(outs.into_iter().map(Line::Device));
        v.push(Line::Head("Input"));
        let ins: Vec<usize> = (0..self.devices.len())
            .filter(|&i| !self.devices[i].output)
            .collect();
        if ins.is_empty() {
            v.push(Line::Empty("No microphone"));
        }
        v.extend(ins.into_iter().map(Line::Device));
        v.push(Line::Head("Apps"));
        if self.apps.is_empty() {
            v.push(Line::Empty("No app is using sound"));
        }
        v.extend((0..self.apps.len()).map(Line::App));
        v
    }

    fn line_h(l: &Line) -> f32 {
        match l {
            Line::Head(_) => HEAD_H,
            Line::Empty(_) => 36.0,
            _ => ROW_H + GAP,
        }
    }

    pub fn content_height(&self) -> f32 {
        self.lines().iter().map(Self::line_h).sum::<f32>() + LINKS_H + 16.0
    }

    /// (row index for hits, rect) of rows with controls, in content coordinates.
    fn rows(&self, area: Rect) -> Vec<(usize, Rect)> {
        let mut y = area.y;
        let mut out = Vec::new();
        for (i, l) in self.lines().iter().enumerate() {
            if matches!(l, Line::Device(_) | Line::App(_)) {
                out.push((i, Rect::new(area.x, y, area.w, ROW_H)));
            }
            y += Self::line_h(l);
        }
        out
    }

    fn slider(row: Rect) -> Rect {
        Rect::new(
            row.right() - 64.0 - 52.0 - 220.0,
            row.y + ROW_H / 2.0 - 3.0,
            220.0,
            6.0,
        )
    }

    fn make_default(row: Rect) -> Rect {
        Rect::new(row.x + 50.0, row.y + 29.0, 96.0, 20.0)
    }

    fn for_calls(row: Rect) -> Rect {
        Rect::new(row.x + 150.0, row.y + 29.0, 100.0, 20.0)
    }

    fn mute_button(row: Rect) -> Rect {
        Rect::new(row.right() - 52.0, row.y + (ROW_H - 36.0) / 2.0, 36.0, 36.0)
    }

    fn links(&self, area: Rect) -> Vec<Rect> {
        let y = area.y + self.lines().iter().map(Self::line_h).sum::<f32>() + 8.0;
        let w = (area.w - 2.0 * 8.0) / 3.0;
        (0..LINKS.len())
            .map(|i| Rect::new(area.x + i as f32 * (w + 8.0), y, w, 40.0))
            .collect()
    }

    /// `area` is in content coordinates (already shifted by the scroll).
    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        for (i, r) in self.rows(area) {
            let s = Self::slider(r);
            if Rect::new(s.x - 8.0, r.y, s.w + 16.0, r.h).contains(x, y) {
                let level = ((x - s.x) / s.w).clamp(0.0, 1.0);
                return Some(Hit::Level(i, (level * 100.0).round() as u32));
            }
            if Self::mute_button(r).contains(x, y) {
                return Some(Hit::Mute(i));
            }
            let lines = self.lines();
            if let Some(Line::Device(d)) = lines.get(i)
                && !self.devices[*d].default
                && Self::make_default(r).contains(x, y)
            {
                return Some(Hit::MakeDefault(i));
            }
            if let Some(Line::Device(d)) = lines.get(i)
                && !self.devices[*d].calls
                && Self::for_calls(r).contains(x, y)
            {
                return Some(Hit::Calls(i));
            }
        }
        self.links(area)
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Link)
    }

    /// Applies a slider or mute click. Returns a message on failure.
    pub fn apply(&mut self, hit: Hit) -> Option<String> {
        let lines = self.lines();
        let r = match hit {
            Hit::Level(i, pct) => match lines.get(i) {
                Some(Line::Device(d)) => {
                    let d = &mut self.devices[*d];
                    if let Some(v) = d.volume.as_mut() {
                        v.0 = pct as f32 / 100.0;
                    }
                    sound::set_level(&d.id, pct as f32 / 100.0)
                }
                Some(Line::App(a)) => {
                    let a = &mut self.apps[*a];
                    a.level = pct as f32 / 100.0;
                    sound::set_session_level(a.pid, a.system_sounds, a.level)
                }
                _ => Ok(()),
            },
            Hit::Mute(i) => match lines.get(i) {
                Some(Line::Device(d)) => {
                    let d = &mut self.devices[*d];
                    let v = d.volume.as_mut()?;
                    v.1 = !v.1;
                    sound::set_mute(&d.id, v.1)
                }
                Some(Line::App(a)) => {
                    let a = &mut self.apps[*a];
                    a.muted = !a.muted;
                    sound::set_session_mute(a.pid, a.system_sounds, a.muted)
                }
                _ => Ok(()),
            },
            Hit::MakeDefault(i) => match lines.get(i) {
                Some(Line::Device(d)) => {
                    let id = self.devices[*d].id.clone();
                    let r = sound::set_default(&id);
                    self.refresh();
                    r
                }
                _ => Ok(()),
            },
            Hit::Calls(i) => match lines.get(i) {
                Some(Line::Device(d)) => {
                    let r = sound::set_default_for_calls(&self.devices[*d].id);
                    self.refresh();
                    r
                }
                _ => Ok(()),
            },
            Hit::Link(_) => Ok(()), // `main` goes there
        };
        r.err().map(|e| format!("Can't change it: {}", e.message()))
    }

    /// App icon paths of the mixer rows, to load.
    pub fn icon_paths(&self) -> Vec<String> {
        self.apps.iter().filter_map(|a| a.exe.clone()).collect()
    }

    pub fn draw(
        &self,
        c: &mut Canvas<'_>,
        area: Rect,
        hover: Option<Hit>,
        icons: &HashMap<String, Option<Image>>,
    ) {
        let mut y = area.y;
        for (i, l) in self.lines().iter().enumerate() {
            let h = Self::line_h(l);
            match l {
                Line::Head(t) => {
                    c.text(
                        &utf16(t),
                        &self.st.head,
                        Rect::new(area.x + 4.0, y + 12.0, area.w, 24.0),
                        TEXT,
                    );
                }
                Line::Empty(t) => {
                    c.text(
                        &utf16(t),
                        &self.st.sub,
                        Rect::new(area.x + 4.0, y, area.w, 30.0),
                        FAINT,
                    );
                }
                Line::Device(d) => {
                    let d = &self.devices[*d];
                    let glyph = if d.output { "\u{E767}" } else { "\u{E720}" };
                    let sub = if d.default {
                        if d.output {
                            "Default output"
                        } else {
                            "Default input"
                        }
                    } else {
                        "Make default"
                    };
                    self.draw_row(
                        c,
                        Rect::new(area.x, y, area.w, ROW_H),
                        i,
                        RowIcon::Glyph(glyph),
                        &d.name,
                        sub,
                        d.default,
                        d.volume,
                        hover,
                    );
                    self.draw_device(c, Rect::new(area.x, y, area.w, ROW_H), i, d, hover);
                }
                Line::App(a) => {
                    let a = &self.apps[*a];
                    let icon = a
                        .exe
                        .as_ref()
                        .and_then(|e| icons.get(&e.to_lowercase()))
                        .and_then(|o| o.as_ref());
                    let sub = if a.active { "Playing" } else { "" };
                    self.draw_row(
                        c,
                        Rect::new(area.x, y, area.w, ROW_H),
                        i,
                        match icon {
                            Some(img) => RowIcon::Image(img),
                            None => RowIcon::Glyph(if a.system_sounds {
                                "\u{E7F3}"
                            } else {
                                "\u{E8D6}"
                            }),
                        },
                        &a.name,
                        sub,
                        a.active,
                        Some((a.level, a.muted)),
                        hover,
                    );
                }
            }
            y += h;
        }
        for (i, r) in self.links(area).iter().enumerate() {
            let bg = if hover == Some(Hit::Link(i)) {
                CARD_HOVER
            } else {
                CARD
            };
            c.fill_round_rect(*r, 10.0, bg);
            c.text(&utf16(LINKS[i].0), &self.st.link, *r, TEXT);
        }
    }

    /// What a device's row says besides its name and whether it is the default.
    fn draw_device(&self, c: &mut Canvas<'_>, r: Rect, i: usize, d: &Device, hover: Option<Hit>) {
        let at = Self::for_calls(r);
        let (text, color) = match (d.calls, hover == Some(Hit::Calls(i))) {
            (true, _) => ("Calls use it", GREEN),
            (false, true) => ("Use for calls", TEXT),
            (false, false) => ("Use for calls", ACCENT),
        };
        let line = Rect::new(at.x, at.y, at.w, 18.0);
        c.text(&utf16(text), &self.st.sub, line, color);
        if let Some(f) = &d.format {
            let w = Self::slider(r).x - line.right() - 70.0;
            let line = Rect::new(line.right(), line.y, w.max(0.0), 18.0);
            c.text(&utf16(f), &self.st.sub, line, MUTED);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(
        &self,
        c: &mut Canvas<'_>,
        r: Rect,
        i: usize,
        icon: RowIcon<'_>,
        name: &str,
        sub: &str,
        highlight: bool,
        volume: Option<(f32, bool)>,
        hover: Option<Hit>,
    ) {
        c.fill_round_rect(r, 12.0, CARD);
        let ir = Rect::new(r.x + 14.0, r.y + (ROW_H - 28.0) / 2.0, 28.0, 28.0);
        match icon {
            RowIcon::Image(img) => c.image(img, ir.inset(2.0, 2.0), 1.0),
            RowIcon::Glyph(g) => c.text(&utf16(g), &self.st.glyph, ir, MUTED),
        }
        let s = Self::slider(r);
        let tw = s.x - (r.x + 54.0) - 70.0;
        let has_sub = !sub.is_empty();
        c.text(
            &utf16(name),
            &self.st.name,
            Rect::new(
                r.x + 54.0,
                r.y + if has_sub { 9.0 } else { 0.0 },
                tw,
                if has_sub { 20.0 } else { ROW_H },
            ),
            TEXT,
        );
        if has_sub {
            c.text(
                &utf16(sub),
                &self.st.sub,
                Rect::new(r.x + 54.0, r.y + 29.0, tw, 18.0),
                if highlight {
                    GREEN
                } else if sub == "Make default" {
                    if hover == Some(Hit::MakeDefault(i)) {
                        TEXT
                    } else {
                        ACCENT
                    }
                } else {
                    MUTED
                },
            );
        }
        let Some((level, muted)) = volume else {
            c.text(
                &utf16("No volume control"),
                &self.st.sub,
                Rect::new(s.x, r.y, s.w, ROW_H),
                FAINT,
            );
            return;
        };
        c.fill_round_rect(s, 3.0, BORDER);
        let color = if muted { FAINT } else { ACCENT };
        c.fill_round_rect(Rect::new(s.x, s.y, s.w * level, s.h), 3.0, color);
        let kx = s.x + s.w * level;
        c.fill_ellipse(kx, s.y + s.h / 2.0, 8.0, 8.0, TEXT);
        c.fill_ellipse(kx, s.y + s.h / 2.0, 4.0, 4.0, color);
        c.text(
            &utf16(&format!("{:.0}%", level * 100.0)),
            &self.st.value,
            Rect::new(s.right() + 8.0, r.y, 46.0, ROW_H),
            if muted { FAINT } else { TEXT },
        );
        let m = Self::mute_button(r);
        if hover == Some(Hit::Mute(i)) {
            c.fill_round_rect(m, 8.0, CARD_HOVER);
        }
        let g = if muted { "\u{E74F}" } else { "\u{E767}" };
        c.text(
            &utf16(g),
            &self.st.glyph,
            m,
            if muted {
                Color::rgba(255, 99, 99, 1.0)
            } else {
                TEXT
            },
        );
    }
}

enum RowIcon<'a> {
    Image(&'a Image),
    Glyph(&'a str),
}
