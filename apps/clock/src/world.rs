//! What time it is elsewhere, now or (Compare, as Windows 10's world clock had it) at another
//! time of the day before or after.

use crow_render::{Color, Rect, TextStyle};
use crow_theme::window::CARD;
use crow_theme::{ACCENT, AMBER, FAINT, MUTED, PURPLE, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{Cx, Id, Kind, Ui};
use crow_win32::clock::{self, LocalTime};
use crow_win32::msg::*;
use crow_win32::timezone::{self, ZoneClock};

use crate::due;

pub const BOX: Id = (20, 0);
/// A place that is found, and one that goes.
const FOUND: u16 = 21;
const GONE: u16 = 22;
const ADD: Id = (23, 0);
/// Comparing: its button, the line the time is chosen on, and back to now.
const COMPARE: Id = (24, 0);
pub const TRACK: Id = (25, 0);
const NOW: Id = (26, 0);
const ROW: f32 = 34.0;
/// How far the line goes either way, in minutes; and the steps it takes.
const SPAN: i32 = 24 * 60;
const STEP: i32 = 15;
/// What the line takes of the page.
const BAR_H: f32 = 86.0;

struct Place {
    name: String,
    key: String,
    clock: Option<ZoneClock>,
}

/// A city Windows names in one of its time zones.
#[derive(Clone)]
struct City {
    name: String,
    key: String,
    /// Such as "UTC+01:00".
    offset: String,
}

#[derive(Default)]
pub struct World {
    places: Vec<Place>,
    /// Something is looked for.
    pub find: Option<Field>,
    cities: Vec<City>,
    found: Vec<usize>,
    pub scroll: f32,
    /// Comparing: minutes from now.
    pub compare: Option<i32>,
    /// The line, where it was drawn, and whether it is dragged.
    track: Rect,
    pub sliding: bool,
}

/// The minutes from now a place on the line stands for, in steps of a quarter of an hour.
fn shift_at(x: f32, track: Rect) -> i32 {
    let part = ((x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0);
    let m = (part * 2.0 - 1.0) * SPAN as f32;
    ((m / STEP as f32).round() as i32 * STEP).clamp(-SPAN, SPAN)
}

/// "In 3 h 30 min", "2 h ago", "Now".
fn from_now(shift: i32) -> String {
    let (h, m) = (shift.abs() / 60, shift.abs() % 60);
    let far = match (h, m) {
        (0, 0) => return "Now".into(),
        (_, 0) => format!("{h} h"),
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m} min"),
    };
    if shift > 0 {
        format!("In {far}")
    } else {
        format!("{far} ago")
    }
}

/// "(UTC+01:00) Amsterdam, Berlin, Bern": every one of them.
fn cities(display: &str, key: &str) -> Vec<City> {
    let (offset, names) = match display.strip_prefix('(').and_then(|s| s.split_once(") ")) {
        Some((o, n)) => (o, n),
        None => ("", display),
    };
    names
        .split(", ")
        .map(|n| City {
            name: n.trim().to_string(),
            key: key.to_string(),
            offset: offset.to_string(),
        })
        .collect()
}

/// How a time elsewhere differs from the one here.
fn difference(here: &LocalTime, there: &LocalTime) -> String {
    let minutes = |t: &LocalTime| {
        let d = clock::day_number(t.year(), t.month(), t.day());
        (
            d,
            d * 1440 + i64::from(t.hour()) * 60 + i64::from(t.minute()),
        )
    };
    let ((day, a), (other, b)) = (minutes(here), minutes(there));
    // The two were asked one after the other.
    let m = ((b - a) as f64 / 15.0).round() as i64 * 15;
    let (h, rest) = (m.abs() / 60, m.abs() % 60);
    let far = match (h, rest) {
        (0, 0) => "The same time".to_string(),
        (_, 0) => format!("{h} h"),
        (0, r) => format!("{r} min"),
        (_, r) => format!("{h} h {r} min"),
    };
    let far = match m {
        0 => far,
        1.. => format!("{far} ahead"),
        _ => format!("{far} behind"),
    };
    match other - day {
        0 => far,
        1.. => format!("Tomorrow, {far}"),
        _ => format!("Yesterday, {far}"),
    }
}

impl World {
    /// A place as it was kept.
    pub fn load(&mut self, s: &str) {
        if let Some((key, name)) = s.split_once('|') {
            self.add(name, key);
        }
    }

    pub fn to_text(&self) -> String {
        let line = |p: &Place| format!("place={}|{}\n", p.key, p.name);
        self.places.iter().map(line).collect()
    }

    pub fn add(&mut self, name: &str, key: &str) {
        self.places.push(Place {
            name: name.to_string(),
            key: key.to_string(),
            clock: ZoneClock::new(key),
        });
    }

    fn open(&mut self) {
        if self.cities.is_empty() {
            for z in timezone::zones() {
                self.cities.extend(cities(&z.display, &z.key));
            }
            self.cities.sort_by_key(|c| c.name.to_lowercase());
        }
        self.find = Some(Field::default());
        self.look();
    }

    fn look(&mut self) {
        let text = self.find.as_ref().map_or("", |f| f.text.trim());
        let text = text.to_lowercase();
        let hit = |c: &City| c.name.to_lowercase().contains(&text) || c.offset.contains(&text);
        let first = |c: &City| !c.name.to_lowercase().starts_with(&text);
        self.found = (0..self.cities.len())
            .filter(|&i| hit(&self.cities[i]))
            .collect();
        self.found.sort_by_key(|&i| first(&self.cities[i]));
        self.scroll = 0.0;
    }

    fn take(&mut self, k: usize) -> bool {
        let Some(c) = self.found.get(k).and_then(|i| self.cities.get(*i)).cloned() else {
            return false;
        };
        self.add(&c.name, &c.key);
        self.find = None;
        self.scroll = 0.0;
        true
    }

    /// A click; whether what is kept changed.
    pub fn click(&mut self, id: Id) -> bool {
        match id {
            ADD => self.open(),
            (FOUND, k) => return self.take(k),
            (GONE, i) if i < self.places.len() => {
                self.places.remove(i);
                return true;
            }
            COMPARE => self.compare = Some(0),
            NOW => self.compare = None,
            _ => {}
        }
        false
    }

    /// A key while something is looked for: whether it was wanted, and whether what is kept
    /// changed.
    pub fn key(&mut self, vk: u16, cx: &Cx<'_>) -> (bool, bool) {
        let Some(f) = &mut self.find else {
            return (false, false);
        };
        match vk {
            k if k == VK_ESCAPE.0 => self.find = None,
            k if k == VK_RETURN.0 => return (true, self.take(0)),
            k => {
                let wanted = f.key(k, cx);
                self.look();
                return (wanted, false);
            }
        }
        (true, false)
    }

    /// The line was pressed or dragged at `x`.
    pub fn slide(&mut self, x: f32) {
        self.compare = Some(shift_at(x, self.track));
    }

    /// Later (or earlier) by so many steps: the wheel, the arrows.
    pub fn shift_by(&mut self, steps: i32) {
        if let Some(c) = &mut self.compare {
            *c = (*c + steps * STEP).clamp(-SPAN, SPAN);
        }
    }

    pub fn char(&mut self, c: char, cx: &Cx<'_>) -> bool {
        let Some(f) = &mut self.find else {
            return false;
        };
        f.char(c, cx.win);
        self.look();
        true
    }

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, area: Rect, large: &TextStyle) {
        let area = Rect::new(area.x + 16.0, area.y, area.w - 32.0, area.h);
        match self.find.is_some() {
            true => self.draw_search(ui, area),
            false => self.draw_places(ui, area, large),
        }
    }

    /// The time to compare at: the line, what time it is here then, and back to now.
    fn draw_compare(&mut self, ui: &mut Ui<'_, '_>, area: Rect, here: &LocalTime, shift: i32) {
        let st = ui.st;
        let t = Rect::new(area.x + 4.0, area.y + 2.0, area.w - 90.0, 28.0);
        let when = String::from_utf16_lossy(&here.date_words("dddd"));
        let time = String::from_utf16_lossy(&here.time_short());
        let text = format!("{when} {time} here  \u{00B7}  {}", from_now(shift));
        ui.text(&text, &st.strong, t, TEXT);
        let b = Rect::new(area.right() - 76.0, area.y, 76.0, 30.0);
        ui.button(b, "Now", NOW, Kind::Normal);
        let track = Rect::new(area.x + 10.0, area.y + 38.0, area.w - 20.0, 24.0);
        self.track = track;
        ui.hit(track, TRACK);
        let mid = track.y + track.h / 2.0;
        let line = Rect::new(track.x, mid - 2.0, track.w, 4.0);
        ui.c.fill_round_rect(line, 2.0, Color::rgba(255, 255, 255, 0.14));
        let x_of = |m: i32| track.x + (m + SPAN) as f32 / (2 * SPAN) as f32 * track.w;
        let (now_x, at_x) = (x_of(0), x_of(shift));
        let done = Rect::new(now_x.min(at_x), mid - 2.0, (at_x - now_x).abs(), 4.0);
        ui.c.fill_round_rect(done, 2.0, ACCENT);
        for (m, label) in [
            (-SPAN, "−24 h"),
            (-SPAN / 2, "−12 h"),
            (0, "Now"),
            (SPAN / 2, "+12 h"),
            (SPAN, "+24 h"),
        ] {
            let x = x_of(m);
            ui.c.fill_rect(Rect::new(x - 0.5, mid + 5.0, 1.0, 5.0), FAINT);
            let r = Rect::new(x - 30.0, track.bottom(), 60.0, 16.0);
            ui.text(label, &st.small_c, r, FAINT);
        }
        let held = ui.hot(TRACK) || self.sliding;
        let k = if held { 9.0 } else { 8.0 };
        ui.c.fill_ellipse(at_x, mid, k, k, Color::rgba(255, 255, 255, 0.95));
        ui.c.fill_ellipse(at_x, mid, k - 3.0, k - 3.0, ACCENT);
    }

    fn draw_places(&mut self, ui: &mut Ui<'_, '_>, area: Rect, large: &TextStyle) {
        let st = ui.st;
        // What time it is here: now, or when it is compared at.
        // Another time is on a quarter of an hour, as the steps are.
        let moment = self.compare.map(|m| match m {
            0 => due::unix() as i64,
            m => due::unix() as i64 / 900 * 900 + i64::from(m) * 60,
        });
        let at = |c: Option<&ZoneClock>| match (moment, c) {
            (Some(t), Some(c)) => c.at(t.max(0) as u64).unwrap_or_else(|| c.now()),
            (Some(t), None) => clock::from_unix(t.max(0) as u64).unwrap_or_else(clock::now),
            (None, Some(c)) => c.now(),
            (None, None) => clock::now(),
        };
        let here = at(None);
        let area = match self.compare {
            Some(shift) => {
                self.draw_compare(ui, area, &here, shift);
                Rect::new(area.x, area.y + BAR_H, area.w, area.h - BAR_H)
            }
            None => area,
        };
        let rows = self.places.len() + 1;
        let all = rows as f32 * 80.0 + 60.0;
        self.scroll = self.scroll.clamp(0.0, (all - area.h).max(0.0));
        let top = area.y + 4.0 - self.scroll;
        let places = &self.places;
        ui.clip(area, |ui| {
            for i in 0..rows {
                let p = i.checked_sub(1).and_then(|i| places.get(i));
                let r = Rect::new(area.x, top + i as f32 * 80.0, area.w, 72.0);
                ui.c.fill_round_rect(r, 12.0, CARD);
                let t = p.map_or_else(|| at(None), |p| at(p.clock.as_ref()));
                let day = (6..18).contains(&t.hour());
                let (glyph, color) = if day {
                    ('\u{E706}', AMBER)
                } else {
                    ('\u{E708}', PURPLE)
                };
                let g = Rect::new(r.x + 14.0, r.y, 26.0, r.h);
                ui.glyph(glyph, &st.glyph, g, color);
                let n = Rect::new(r.x + 52.0, r.y + 13.0, r.w - 220.0, 24.0);
                ui.text(p.map_or("Here", |p| &p.name), &st.heading, n, TEXT);
                let d = Rect::new(n.x, r.y + 38.0, n.w, 20.0);
                let text = match p {
                    None => String::from_utf16_lossy(&t.date_words("dddd, d MMMM")),
                    Some(p) if p.clock.is_none() => "Windows no longer knows this place".into(),
                    Some(_) => difference(&here, &t),
                };
                ui.text(&text, &st.small, d, MUTED);
                let known = p.is_none_or(|p| p.clock.is_some());
                if known {
                    let time = String::from_utf16_lossy(&t.time_short());
                    let w = ui.width(&time, large);
                    let c = Rect::new(r.right() - w - 48.0, r.y, w + 4.0, r.h);
                    ui.text(&time, large, c, TEXT);
                }
                if i > 0 {
                    let b = Rect::new(r.right() - 38.0, r.y + 22.0, 28.0, 28.0);
                    let c = ui.plate(b, 8.0, (GONE, i - 1), Kind::Flat(false));
                    ui.glyph('\u{E711}', &st.glyph_small, b, c);
                }
            }
            let y = top + rows as f32 * 80.0;
            // Comparing is for when there is something to compare.
            let both = !places.is_empty() && self.compare.is_none();
            let x = area.x + area.w / 2.0 - if both { 146.0 } else { 70.0 };
            let b = Rect::new(x, y + 6.0, 140.0, 38.0);
            ui.button(b, "Add a place", ADD, Kind::Normal);
            if both {
                let b = Rect::new(x + 152.0, y + 6.0, 140.0, 38.0);
                ui.button(b, "Compare", COMPARE, Kind::Normal);
            }
        });
    }

    fn draw_search(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let Some(f) = &mut self.find else { return };
        let r = Rect::new(area.x, area.y + 4.0, area.w, 38.0);
        f.draw(ui, r, BOX, true, "Which city?");
        let list = Rect::new(
            area.x,
            r.bottom() + 8.0,
            area.w,
            area.bottom() - r.bottom() - 8.0,
        );
        if self.found.is_empty() {
            let t = Rect::new(list.x, list.y + 24.0, list.w, 24.0);
            let text = "Windows has no such city: try one nearby, or \"UTC+02\"";
            return ui.text(text, &st.body_c, t, MUTED);
        }
        let most = (self.found.len() as f32 * ROW - list.h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, most);
        let (scroll, cities) = (self.scroll, &self.cities);
        ui.clip(list, |ui| {
            for (k, c) in self.found.iter().map(|i| &cities[*i]).enumerate() {
                let r = Rect::new(list.x, list.y + k as f32 * ROW - scroll, list.w, ROW - 2.0);
                if r.bottom() < list.y || r.y > list.bottom() {
                    continue;
                }
                ui.plate(r, 8.0, (FOUND, k), Kind::Flat(false));
                let t = r.inset(14.0, 0.0);
                ui.text(&c.name, &st.body, t, TEXT);
                ui.text(&c.offset, &st.body_r, t, FAINT);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cities_of_a_zone() {
        let v = cities(
            "(UTC+01:00) Amsterdam, Berlin, Bern",
            "W. Europe Standard Time",
        );
        let names: Vec<&str> = v.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Amsterdam", "Berlin", "Bern"]);
        assert_eq!(v[1].offset, "UTC+01:00");
        assert_eq!(cities("Somewhere", "x")[0].name, "Somewhere");
    }

    #[test]
    fn how_far_away() {
        let here = clock::at(2026, 12, 31, 23, 30);
        let d = |y, m, day, h, min| difference(&here, &clock::at(y, m, day, h, min));
        assert_eq!(d(2026, 12, 31, 23, 31), "The same time");
        assert_eq!(d(2027, 1, 1, 5, 0), "Tomorrow, 5 h 30 min ahead");
        assert_eq!(d(2026, 12, 31, 17, 29), "6 h behind");
        let here = clock::at(2026, 3, 1, 1, 0);
        let there = clock::at(2026, 2, 28, 20, 0);
        assert_eq!(difference(&here, &there), "Yesterday, 5 h behind");
    }

    #[test]
    fn comparing() {
        let track = Rect::new(100.0, 0.0, 400.0, 20.0);
        assert_eq!(shift_at(300.0, track), 0);
        assert_eq!(shift_at(500.0, track), SPAN);
        assert_eq!(shift_at(-50.0, track), -SPAN);
        // A quarter of an hour at a time.
        assert_eq!(shift_at(305.0, track) % STEP, 0);
        assert_eq!(shift_at(305.0, track), 30);
        assert_eq!(from_now(0), "Now");
        assert_eq!(from_now(210), "In 3 h 30 min");
        assert_eq!(from_now(-120), "2 h ago");
        assert_eq!(from_now(45), "In 45 min");
        let mut w = World::default();
        w.shift_by(4);
        assert_eq!(w.compare, None); // not comparing: nothing to move
        w.click(COMPARE);
        w.shift_by(-200);
        assert_eq!(w.compare, Some(-SPAN));
        w.click(NOW);
        assert_eq!(w.compare, None);
    }

    #[test]
    fn comes_back() {
        let mut w = World::default();
        w.load("Tokyo Standard Time|Osaka");
        w.load("nonsense");
        assert_eq!(w.to_text(), "place=Tokyo Standard Time|Osaka\n");
    }
}
