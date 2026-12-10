//! Working for a while, resting for a while, and again; nothing disturbs while one works.

use std::time::{Duration, Instant};

use crow_render::Rect;
use crow_theme::window::CARD;
use crow_theme::{FAINT, GREEN, MUTED, TEXT};
use crow_ui::app::{Id, Kind, Ui};
use crow_win32::clock;

pub const DO: u16 = 30;
pub const GO: Id = (DO, 0);
pub const STOP: Id = (DO, 1);
pub const SKIP: Id = (DO, 2);
pub const QUIET: Id = (DO, 3);
/// Less and more of work, rest and rounds.
const LESS: u16 = 31;
const MORE: u16 = 32;
/// The wheel over them.
const PART: u16 = 33;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Session {
    pub resting: bool,
    /// From 1.
    pub round: u32,
    pub ends: Instant,
}

/// What happened: something to say.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Turn {
    Rest,
    Work,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Focus {
    /// Minutes, and how often.
    pub work: u32,
    pub rest: u32,
    pub rounds: u32,
    /// "Do not disturb" meanwhile.
    pub quiet: bool,
    pub session: Option<Session>,
    /// The last day, and the minutes of work on it.
    day: i64,
    minutes: u32,
    /// The last session came to its end.
    pub done: bool,
}

impl Default for Focus {
    fn default() -> Self {
        Self {
            work: 25,
            rest: 5,
            rounds: 4,
            quiet: true,
            session: None,
            day: 0,
            minutes: 0,
            done: false,
        }
    }
}

fn today() -> i64 {
    let t = clock::now();
    clock::day_number(t.year(), t.month(), t.day())
}

fn length(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

impl Focus {
    pub fn load(&mut self, s: &str) {
        let n: Vec<u32> = s.split(' ').filter_map(|n| n.parse().ok()).collect();
        if let [work, rest, rounds, quiet, day, minutes] = n[..] {
            self.work = work.clamp(5, 240);
            self.rest = rest.clamp(1, 60);
            self.rounds = rounds.clamp(1, 12);
            self.quiet = quiet == 1;
            (self.day, self.minutes) = (day.into(), minutes);
        }
    }

    pub fn to_text(self) -> String {
        format!(
            "focus={} {} {} {} {} {}\n",
            self.work,
            self.rest,
            self.rounds,
            u8::from(self.quiet),
            self.day,
            self.minutes
        )
    }

    fn minutes_today(&self) -> u32 {
        if self.day == today() { self.minutes } else { 0 }
    }

    /// Until when nothing is to disturb.
    pub fn quiet_until(&self) -> Option<Instant> {
        let s = self.session.filter(|s| self.quiet && !s.resting)?;
        Some(s.ends)
    }

    pub fn start(&mut self, now: Instant) {
        self.done = false;
        self.session = Some(Session {
            resting: false,
            round: 1,
            ends: now + Duration::from_secs(u64::from(self.work) * 60),
        });
    }

    /// Work or rest is over, or skipped.
    pub fn turn(&mut self, now: Instant) -> Option<Turn> {
        let s = self.session?;
        let after = |m: u32| now + Duration::from_secs(u64::from(m) * 60);
        if s.resting {
            self.session = Some(Session {
                resting: false,
                round: s.round + 1,
                ends: after(self.work),
            });
            return Some(Turn::Work);
        }
        let left = s.ends.saturating_duration_since(now).as_secs() as u32;
        self.minutes = self.minutes_today() + (self.work * 60).saturating_sub(left) / 60;
        self.day = today();
        if s.round >= self.rounds {
            self.session = None;
            self.done = true;
            return Some(Turn::Done);
        }
        self.session = Some(Session {
            resting: true,
            ends: after(self.rest),
            ..s
        });
        Some(Turn::Rest)
    }

    pub fn stop(&mut self, now: Instant) {
        if self.session.is_some_and(|s| !s.resting) {
            let rounds = std::mem::replace(&mut self.rounds, 0);
            self.turn(now); // what was done counts
            self.rounds = rounds;
        }
        self.session = None;
        self.done = false;
    }

    /// The wheel, or a click on less or more; whether it was one.
    pub fn click(&mut self, id: Id) -> bool {
        let by = match id.0 {
            LESS => -1,
            MORE => 1,
            _ => return false,
        };
        self.wheel((PART, id.1), by)
    }

    pub fn wheel(&mut self, id: Id, by: i32) -> bool {
        if id.0 != PART && id.0 != LESS && id.0 != MORE {
            return false;
        }
        let slow = self.rest < 10;
        let (v, step, most) = match id.1 {
            0 => (&mut self.work, 5, 240),
            1 => (&mut self.rest, if slow { 1 } else { 5 }, 60),
            _ => (&mut self.rounds, 1, 12),
        };
        let least = if id.1 == 0 { 5 } else { 1 };
        *v = (*v as i32 + step * by).clamp(least, most) as u32;
        true
    }

    /// How long it still is, and which part of all of it.
    pub fn left(&self, now: Instant) -> (Duration, f32) {
        let Some(s) = self.session else {
            return (Duration::ZERO, 0.0);
        };
        let all = if s.resting { self.rest } else { self.work } * 60;
        let left = s.ends.saturating_duration_since(now);
        (left, left.as_secs_f32() / all as f32)
    }

    /// What stands below the dial.
    pub fn draw(&self, ui: &mut Ui<'_, '_>, area: Rect, y: f32) {
        let st = ui.st;
        let (cx, w) = (area.x + area.w / 2.0, 130.0);
        let today = format!("Today: {}", length(self.minutes_today()));
        let t = Rect::new(area.x, area.bottom() - 30.0, area.w, 24.0);
        ui.text(&today, &st.small_c, t, FAINT);
        if let Some(s) = self.session {
            let b = Rect::new(cx - w - 6.0, y, w, 42.0);
            let label = match (s.resting, s.round >= self.rounds) {
                (true, _) => "Back to work",
                (_, true) => "Finish now",
                _ => "Rest now",
            };
            ui.button(b, label, SKIP, Kind::Primary);
            ui.button(Rect::new(cx + 6.0, y, w, 42.0), "Stop", STOP, Kind::Normal);
            if self.quiet && !s.resting {
                let t = Rect::new(area.x, y + 56.0, area.w, 24.0);
                ui.text(
                    "\u{201C}Do not disturb\u{201D} is on",
                    &st.small_c,
                    t,
                    MUTED,
                );
            }
            return;
        }
        ui.button(
            Rect::new(cx - w / 2.0, y, w, 42.0),
            "Start",
            GO,
            Kind::Primary,
        );
        if self.done {
            let t = Rect::new(area.x, y - 34.0, area.w, 24.0);
            ui.text("Well done.", &st.strong_c, t, GREEN);
        }
    }

    /// What can be chosen, instead of a dial.
    pub fn draw_choices(&self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let x = area.x + (area.w - 360.0) / 2.0;
        let values = [
            length(self.work),
            length(self.rest),
            self.rounds.to_string(),
        ];
        let rows = [
            ("Work", "Minutes in one go"),
            ("Rest", "In between"),
            ("Times", "How often, until it is over"),
        ];
        for (i, ((name, about), value)) in rows.into_iter().zip(values).enumerate() {
            let r = Rect::new(x, area.y + 12.0 + i as f32 * 70.0, 360.0, 62.0);
            ui.c.fill_round_rect(r, 12.0, CARD);
            let t = Rect::new(r.x + 18.0, r.y + 11.0, 170.0, 20.0);
            ui.text(name, &st.strong, t, TEXT);
            let t = Rect::new(r.x + 18.0, r.y + 31.0, 170.0, 20.0);
            ui.text(about, &st.small, t, MUTED);
            let v = Rect::new(r.right() - 168.0, r.y + 14.0, 150.0, 34.0);
            ui.hit(v, (PART, i));
            ui.text(&value, &st.body_c, v, TEXT);
            let b = Rect::new(v.x, v.y, 34.0, 34.0);
            let c = ui.plate(b, 8.0, (LESS, i), Kind::Normal);
            ui.glyph('\u{E738}', &st.glyph_small, b, c);
            let b = Rect::new(v.right() - 34.0, v.y, 34.0, 34.0);
            let c = ui.plate(b, 8.0, (MORE, i), Kind::Normal);
            ui.glyph('\u{E710}', &st.glyph_small, b, c);
        }
        let r = Rect::new(x, area.y + 222.0, 360.0, 62.0);
        ui.c.fill_round_rect(r, 12.0, CARD);
        let t = Rect::new(r.x + 18.0, r.y + 11.0, 240.0, 20.0);
        ui.text("Do not disturb", &st.strong, t, TEXT);
        let t = Rect::new(r.x + 18.0, r.y + 31.0, 260.0, 20.0);
        ui.text("No banners while you work", &st.small, t, MUTED);
        let s = Rect::new(r.right() - 62.0, r.y + 19.0, 44.0, 24.0);
        crate::switch(ui, s, self.quiet, QUIET);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn works_and_rests() {
        let t = Instant::now();
        let min = |m: u64| Duration::from_secs(60 * m);
        let mut f = Focus {
            rounds: 2,
            ..Focus::default()
        };
        f.start(t);
        assert_eq!(f.quiet_until(), Some(t + min(25)));
        assert_eq!(f.turn(t + min(25)), Some(Turn::Rest));
        assert_eq!(f.quiet_until(), None);
        assert_eq!(f.left(t + min(25)).0, min(5));
        assert_eq!(f.turn(t + min(30)), Some(Turn::Work));
        assert_eq!(f.turn(t + min(55)), Some(Turn::Done));
        assert_eq!((f.session, f.minutes_today()), (None, 50));
        // Stopped half way: what was done counts.
        f.start(t);
        f.stop(t + min(10));
        assert_eq!((f.minutes_today(), f.rounds, f.done), (60, 2, false));
        let mut g = Focus::default();
        g.load(f.to_text().trim().strip_prefix("focus=").unwrap());
        assert_eq!(g, f);
    }

    #[test]
    fn more_and_less() {
        let mut f = Focus::default();
        assert!(f.click((MORE, 0)) && f.click((LESS, 1)) && f.click((LESS, 2)));
        assert_eq!((f.work, f.rest, f.rounds), (30, 4, 3));
        assert!(!f.click(GO));
        (0..99).for_each(|_| _ = f.click((LESS, 0)));
        assert_eq!(f.work, 5);
    }
}
