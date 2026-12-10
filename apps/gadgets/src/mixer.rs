//! The volume: of the PC, and of each program that makes sound. Drag a bar, click the speaker
//! to mute, or turn the mouse wheel for the PC's. Asked for every ten seconds while it can be
//! seen, on a worker, as the sound service may take its time.

use std::sync::mpsc::Receiver;

use crow_render::{Canvas, Rect};
use crow_win32::sound;

use crate::gadget::{Cx, Gadget, Grab, Kit, Look, Seen, TOLD, Type, card, white, work};
use crate::ink::{Back, Hue, Ink};
use crate::watch::W;

const PAD: f32 = 13.0;
const TOP: f32 = 12.0;
const ROW: f32 = 34.0;
/// Where a bar starts and ends.
const BAR: (f32, f32) = (PAD + 30.0, W - PAD - 34.0);
/// Programs shown at most.
const MANY: usize = 6;

const T_ASK: usize = 1;
const ASK_MS: u32 = 10_000;
const ASKED: u32 = TOLD;
const SET: u32 = TOLD + 1;

/// Part of [`Gadget::hit`]: the row times two, and one more for its speaker.
const SPEAKER: u32 = 1;

#[derive(Clone, PartialEq, Debug)]
enum Whose {
    /// A device, by its id.
    Pc(String),
    /// A program, by its process.
    Program(u32),
    /// Windows' own sounds.
    System,
}

#[derive(Clone, PartialEq, Debug)]
struct Row {
    whose: Whose,
    name: String,
    level: f32,
    muted: bool,
}

#[derive(Default)]
pub struct Mixer {
    rows: Option<Vec<Row>>,
    asking: Option<Receiver<Vec<Row>>>,
    setting: Option<Receiver<()>>,
    /// What is to be set when that is done.
    next: Option<Row>,
    /// The bar that was pressed last, and the one that is being dragged.
    held: usize,
    drag: Option<usize>,
}

/// Everything that can be set now.
fn rows() -> Vec<Row> {
    let mut v = Vec::new();
    let devices = sound::devices().unwrap_or_default();
    if let Some(d) = devices.into_iter().find(|d| d.output && d.default)
        && let Some((level, muted)) = d.volume
    {
        v.push(Row {
            whose: Whose::Pc(d.id),
            name: d.name,
            level,
            muted,
        });
    }
    for s in sound::sessions().unwrap_or_default().into_iter().take(MANY) {
        v.push(Row {
            whose: match s.system_sounds {
                true => Whose::System,
                false => Whose::Program(s.pid),
            },
            name: s.name,
            level: s.level,
            muted: s.muted,
        });
    }
    v
}

fn set(r: &Row) {
    let done = match &r.whose {
        Whose::Pc(id) => sound::set_level(id, r.level).and_then(|()| sound::set_mute(id, r.muted)),
        Whose::Program(_) | Whose::System => {
            let (pid, system) = match r.whose {
                Whose::Program(pid) => (pid, false),
                _ => (0, true),
            };
            sound::set_session_level(pid, system, r.level)
                .and_then(|()| sound::set_session_mute(pid, system, r.muted))
        }
    };
    if let Err(e) = done {
        eprintln!("volume not set: {e}");
    }
}

impl Mixer {
    pub fn new() -> Self {
        Self::default()
    }

    fn ask(&mut self, cx: &mut Cx<'_>) {
        let seen = cx.seen();
        cx.set_paused(seen != Seen::Yes);
        if seen == Seen::Off {
            return cx.win.kill_timer(T_ASK);
        }
        cx.win.set_loose_timer(T_ASK, ASK_MS, ASK_MS / 4);
        let busy = self.asking.is_some() || self.setting.is_some() || self.drag.is_some();
        if busy || (seen == Seen::Covered && self.rows.is_some()) {
            return;
        }
        self.asking = Some(work(cx.win, ASKED, rows));
    }

    /// Has row `i` be as it is shown now.
    fn apply(&mut self, cx: &mut Cx<'_>, i: usize) {
        let Some(r) = self.rows.as_ref().and_then(|r| r.get(i)).cloned() else {
            return;
        };
        cx.redraw_part = true;
        if self.setting.is_some() {
            self.next = Some(r);
        } else {
            self.setting = Some(work(cx.win, SET, move || set(&r)));
        }
    }

    fn slide(&mut self, cx: &mut Cx<'_>, i: usize, x: f32) {
        let v = ((x - BAR.0) / (BAR.1 - BAR.0)).clamp(0.0, 1.0);
        if let Some(r) = self.rows.as_mut().and_then(|r| r.get_mut(i)) {
            // In whole percents.
            (r.level, r.muted) = ((v * 100.0).round() / 100.0, false);
            self.drag = Some(i);
            self.apply(cx, i);
        }
    }

    fn list(&self) -> &[Row] {
        self.rows.as_deref().unwrap_or_default()
    }
}

impl Gadget for Mixer {
    fn size(&self) -> (f32, f32) {
        let n = self.list().len().max(1) as f32;
        (W, TOP + n * ROW + 6.0)
    }

    fn has_settings(&self) -> bool {
        false
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let (w, h) = self.size();
        card(c, Rect::new(0.0, 0.0, w, h), 14.0);
        let ink = &mut Ink {
            c,
            kit,
            back: Back::Dark,
        };
        if self.list().is_empty() {
            let text = match self.rows {
                Some(_) => "Nothing can be heard here",
                None => "One moment",
            };
            let at = Rect::new(PAD, TOP, w - 2.0 * PAD, 28.0);
            ink.text(text, Type::text(11.0), at, ink.soft());
        }
        for (i, r) in self.list().iter().enumerate() {
            let y = TOP + i as f32 * ROW;
            let hue = match r.whose {
                _ if r.muted => Hue::White,
                Whose::Pc(_) => Hue::Accent,
                _ => Hue::Cyan,
            };
            let speaker = Rect::new(PAD - 2.0, y + 2.0, 24.0, 24.0);
            if look.hot == Some(i as u32 * 2 + SPEAKER) {
                ink.c.fill_round_rect(speaker, 6.0, white(0.14));
            }
            let glyph = match r.level {
                _ if r.muted => "\u{E74F}",
                v if v < 0.01 => "\u{E992}",
                v if v < 0.34 => "\u{E993}",
                v if v < 0.67 => "\u{E994}",
                _ => "\u{E995}",
            };
            let color = if r.muted { ink.soft() } else { ink.tone(hue) };
            ink.text(glyph, Type::glyph(14.0), speaker, color);
            let t = match r.whose {
                Whose::Pc(_) => Type::text(11.0).semibold(),
                _ => Type::text(11.0),
            };
            let at = Rect::new(BAR.0, y, BAR.1 - BAR.0, 16.0);
            let color = if r.muted { ink.soft() } else { ink.strong() };
            ink.text(&r.name, t, at, color);
            let part = if r.muted { 0.0 } else { r.level };
            let bar = Rect::new(BAR.0, y + 18.0, BAR.1 - BAR.0, 6.0);
            ink.bar(bar, part, hue);
            if look.hot == Some(i as u32 * 2) || self.drag == Some(i) {
                let x = (bar.x + bar.w * r.level).clamp(bar.x + 4.0, bar.right() - 4.0);
                ink.c.fill_ellipse(x, bar.y + 3.0, 6.0, 6.0, white(1.0));
            }
            let text = format!("{:.0}", r.level * 100.0);
            let at = Rect::new(w - PAD - 34.0, y + 11.0, 34.0, 18.0);
            ink.text(&text, Type::text(11.5).semibold().right(), at, color);
        }
    }

    fn part(&self) -> Option<Rect> {
        None // it changes when somebody touches it
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        let i = ((y - TOP) / ROW).floor();
        if i < 0.0 || i as usize >= self.list().len() {
            return None;
        }
        let i = i as u32;
        match x {
            x if x < BAR.0 - 4.0 => Some(i * 2 + SPEAKER),
            x if x <= BAR.1 + 6.0 && y - TOP - i as f32 * ROW > 13.0 => Some(i * 2),
            _ => None,
        }
    }

    fn grab(&mut self, cx: &mut Cx<'_>, hit: Option<u32>, x: f32, _y: f32) -> Grab {
        match hit {
            Some(h) if h % 2 == SPEAKER => Grab::Click,
            Some(h) => {
                let i = (h / 2) as usize;
                self.held = i;
                self.slide(cx, i, x);
                Grab::Take
            }
            None => Grab::Move,
        }
    }

    fn drag(&mut self, cx: &mut Cx<'_>, x: f32, _y: f32) {
        self.slide(cx, self.held, x);
    }

    fn click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        let Some(h) = hit.filter(|h| h % 2 == SPEAKER) else {
            return;
        };
        let i = (h / 2) as usize;
        if let Some(r) = self.rows.as_mut().and_then(|r| r.get_mut(i)) {
            r.muted = !r.muted;
            self.apply(cx, i);
        }
    }

    fn double_click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        self.click(cx, hit);
    }

    fn wheel(&mut self, cx: &mut Cx<'_>, notches: f32) {
        let Some(r) = self.rows.as_mut().and_then(|r| r.first_mut()) else {
            return;
        };
        if matches!(r.whose, Whose::Pc(_)) {
            r.level = ((r.level + notches * 0.02) * 100.0)
                .round()
                .clamp(0.0, 100.0)
                / 100.0;
            self.apply(cx, 0);
        }
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.ask(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.ask(cx);
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        self.ask(cx);
    }

    fn told(&mut self, cx: &mut Cx<'_>, msg: u32) {
        if msg == SET {
            self.setting = None;
            match self.next.take() {
                Some(r) => self.setting = Some(work(cx.win, SET, move || set(&r))),
                None => self.drag = None,
            }
            return;
        }
        let Some(rows) = self.asking.as_ref().and_then(|r| r.try_recv().ok()) else {
            return;
        };
        self.asking = None;
        // What somebody is dragging at the moment isn't taken from them.
        if self.setting.is_none() && self.drag.is_none() {
            cx.redraw = self.rows.as_ref() != Some(&rows);
            self.rows = Some(rows);
        }
    }

    fn show_sample(&mut self, _kit: &Kit) {
        let row = |whose, name: &str, level, muted| Row {
            whose,
            name: name.into(),
            level,
            muted,
        };
        self.rows = Some(vec![
            row(Whose::Pc(String::new()), "Headphones", 0.62, false),
            row(Whose::Program(1), "Player", 0.85, false),
            row(Whose::Program(2), "Firefox", 0.40, false),
            row(Whose::System, "System sounds", 0.30, true),
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_and_speakers_are_where_they_are_drawn() {
        let mut m = Mixer::new();
        m.show_sample(&Kit::new().unwrap());
        assert_eq!(m.hit(PAD + 4.0, TOP + 10.0), Some(1));
        assert_eq!(m.hit(120.0, TOP + 21.0), Some(0));
        assert_eq!(m.hit(120.0, TOP + 5.0), None); // the name: to move the gadget by
        assert_eq!(m.hit(120.0, TOP + 2.0 * ROW + 21.0), Some(4));
        assert_eq!(m.hit(120.0, TOP + 9.0 * ROW), None);
    }
}
