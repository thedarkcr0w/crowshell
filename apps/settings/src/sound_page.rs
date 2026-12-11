//! Settings > Sound: output and input devices (default marked) and the apps playing, each with
//! a level slider and mute. Read when the page opens and when the window is activated; changes
//! apply at once. Below them, what else there is to set ([`crate::sound_more`]).

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, GREEN, MUTED, RED, TEXT};
use crow_ui::stops;
use crow_win32::Win;
use crow_win32::sound::{self, AppSession, Device};

use crate::icons::Icons;
use crate::page::{Act, ListPage, Note, Page, Stop};
use crate::sound_more::More;

const ROW_H: f32 = 56.0;
const HEAD_H: f32 = 40.0;
const GAP: f32 = 6.0;
const LINKS_H: f32 = 52.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    /// Slider of a row, with the level at the click.
    Level(usize, u32),
    Mute(usize),
    Link(usize),
    /// "Make default" on a device row.
    MakeDefault(usize),
    /// "Use for calls" on a device row.
    Calls(usize),
    /// Something below.
    More(usize),
}

const MORE: usize = 100_000;

impl Hit {
    /// As a page's number of it; the levels are dragged instead.
    fn code(self) -> usize {
        match self {
            Hit::Level(i, _) => i,
            Hit::Mute(i) => 1000 + i,
            Hit::Link(i) => 2000 + i,
            Hit::MakeDefault(i) => 3000 + i,
            Hit::Calls(i) => 4000 + i,
            Hit::More(i) => MORE + i,
        }
    }

    fn of(code: usize) -> Option<Self> {
        Some(match (code / 1000, code % 1000) {
            _ if code >= MORE => Hit::More(code - MORE),
            (1, i) => Hit::Mute(i),
            (2, i) => Hit::Link(i),
            (3, i) => Hit::MakeDefault(i),
            (4, i) => Hit::Calls(i),
            _ => return None,
        })
    }
}

const LINKS: [(&str, Act); 3] = [
    ("Sounds of events", Act::Go(crate::SEC_SOUNDS)),
    ("Notifications", Act::Go(crate::SEC_NOTES)),
    ("Who may use a microphone", Act::Go(crate::SEC_PERMISSIONS)),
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
    error: Option<String>,
    st: Styles,
    more: ListPage<More>,
    /// The app icons seen so far.
    icons: Icons,
    /// The row whose level is dragged.
    dragged: Option<usize>,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl SoundPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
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
            more: ListPage::new(r, More::new(win))?,
            icons: Icons::new(48),
            dragged: None,
        };
        p.read();
        Ok(p)
    }

    fn read(&mut self) {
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

    fn lines_height(&self) -> f32 {
        self.lines().iter().map(Self::line_h).sum::<f32>()
    }

    /// Where what is below begins.
    fn below(&self, area: Rect) -> Rect {
        Rect::new(area.x, area.y + self.lines_height() + 8.0, area.w, area.h)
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
        // In a small window the name gets its share.
        let w = (row.w - 384.0).clamp(80.0, 220.0);
        let x = row.right() - 64.0 - 52.0 - w;
        Rect::new(x, row.y + ROW_H / 2.0 - 3.0, w, 6.0)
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
        let below = self.below(area);
        let y = below.y + self.more.height(below);
        let w = (area.w - 2.0 * 8.0) / 3.0;
        (0..LINKS.len())
            .map(|i| Rect::new(area.x + i as f32 * (w + 8.0), y, w, 40.0))
            .collect()
    }

    /// `area` is in content coordinates (already shifted by the scroll).
    fn find(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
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
            .or_else(|| self.more.hit(self.below(area), x, y).map(Hit::More))
    }

    /// Drags the level of a row to `x`.
    fn drag_to(&mut self, area: Rect, x: f32) -> Note {
        let i = self.dragged?;
        let r = self.rows(area).into_iter().find(|r| r.0 == i)?.1;
        let s = Self::slider(r);
        let level = ((x - s.x) / s.w).clamp(0.0, 1.0);
        self.apply(Hit::Level(i, (level * 100.0).round() as u32))
            .map(|m| (m, true))
    }

    /// Applies a slider or mute click. Returns a message on failure.
    fn apply(&mut self, hit: Hit) -> Option<String> {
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
                    self.read();
                    r
                }
                _ => Ok(()),
            },
            Hit::Calls(i) => match lines.get(i) {
                Some(Line::Device(d)) => {
                    let r = sound::set_default_for_calls(&self.devices[*d].id);
                    self.read();
                    r
                }
                _ => Ok(()),
            },
            Hit::Link(_) | Hit::More(_) => Ok(()),
        };
        r.err().map(|e| format!("Can't change it: {}", e.message()))
    }

    fn draw_lines(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, hover: Option<Hit>) {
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
                    if let Some(e) = &a.exe {
                        self.icons.want(r, e);
                    }
                    let icons = self.icons.images();
                    let icon = a.exe.as_ref().and_then(|e| icons.get(e)?.as_ref());
                    let sub = if a.active { "Playing" } else { "" };
                    self.draw_row(
                        c,
                        Rect::new(area.x, y, area.w, ROW_H),
                        i,
                        match icon {
                            Some(img) => RowIcon::Image(img),
                            None if a.exe.is_some() && self.icons.coming() => RowIcon::Glyph(" "),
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
            let w = Self::slider(r).x - line.right() - 20.0;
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

impl Page for SoundPage {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        self.more.place(self.below(area), title)
    }

    fn refresh(&mut self) {
        self.read();
        self.more.refresh();
    }

    fn woke(&mut self) -> Note {
        self.more.woke()
    }

    fn height(&self, area: Rect) -> f32 {
        let below = self.below(area);
        below.y - area.y + self.more.height(below) + LINKS_H
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.find(area, x, y).map(Hit::code)
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        let below = self.below(area);
        let rows = Rect::new(area.x, area.y, area.w, below.y - area.y);
        let mut v = stops::find(rows, |x, y| self.find(area, x, y).map(Hit::code));
        let more = self.more.stops(below).into_iter();
        v.extend(more.map(|(h, r)| (MORE + h, r)));
        let links = self.links(area).into_iter().enumerate();
        v.extend(links.map(|(i, r)| (Hit::Link(i).code(), r)));
        v
    }

    fn typing(&self) -> Option<usize> {
        self.more.typing().map(|h| MORE + h)
    }

    fn is_field(&self, hit: usize) -> bool {
        hit.checked_sub(MORE).is_some_and(|h| self.more.is_field(h))
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        if let Some(h) = hit.checked_sub(MORE) {
            return self.more.nudge(h, by, area);
        }
        if Hit::of(hit).is_some() {
            return None; // a button
        }
        let now = match self.lines().get(hit)? {
            Line::Device(d) => self.devices[*d].volume?.0,
            Line::App(a) => self.apps[*a].level,
            _ => return None,
        };
        let level = ((now + by).clamp(0.0, 1.0) * 100.0).round() as u32;
        let note = self.apply(Hit::Level(hit, level)).map(|m| (m, true));
        self.more.refresh();
        Some(note)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        match Hit::of(hit)? {
            Hit::Link(i) => LINKS[i].1.run(win),
            Hit::More(h) => self.more.click(h, win),
            h => self.apply(h).map(|m| (m, true)),
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        self.more.typed(c)
    }

    fn pasted(&mut self, text: &str) {
        self.more.pasted(text);
    }

    fn window(&mut self, win: Win) {
        self.more.window(win);
    }

    fn settle(&mut self) {
        self.more.settle();
        // CROWSHELL_SNAPSHOT_OPEN=3: the fourth device's rows.
        let open = std::env::var("CROWSHELL_SNAPSHOT_OPEN").ok();
        if let Some(i) = open.and_then(|v| v.parse().ok()) {
            self.more.source.toggle(i);
            self.more.settle();
        }
    }

    fn tick(&mut self) -> Note {
        self.more.tick()
    }

    fn ticking(&self) -> bool {
        self.more.ticking()
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        match self.find(area, x, y) {
            Some(Hit::Level(i, _)) => {
                self.dragged = Some(i);
                let _ = self.drag_to(area, x);
                true
            }
            Some(Hit::More(_)) => self.more.press(self.below(area), x, y),
            _ => false,
        }
    }

    fn drag(&mut self, area: Rect, x: f32, y: f32) {
        match self.dragged {
            Some(_) => drop(self.drag_to(area, x)),
            None => self.more.drag(self.below(area), x, y),
        }
    }

    fn release(&mut self) -> Note {
        match self.dragged.take() {
            Some(_) => {
                self.more.refresh();
                None
            }
            None => {
                let note = self.more.release();
                self.read();
                note
            }
        }
    }

    fn minimized(&self) {
        self.more.minimized();
        self.icons.release();
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        self.draw_lines(c, r, area, hover.and_then(Hit::of));
        if let Some(e) = &self.error {
            let at = Rect::new(area.x + 4.0, area.y + HEAD_H - 14.0, area.w, 20.0);
            c.text(&utf16(e), &self.st.sub, at, RED);
        }
        let below = hover.and_then(|h| h.checked_sub(MORE));
        self.more.draw(c, r, self.below(area), view, below);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_have_numbers() {
        for h in [
            Hit::Mute(3),
            Hit::Link(1),
            Hit::MakeDefault(0),
            Hit::Calls(12),
            Hit::More(0),
        ] {
            assert_eq!(Hit::of(h.code()), Some(h));
        }
        assert_eq!(Hit::of(Hit::Level(5, 40).code()), None);
    }
}
