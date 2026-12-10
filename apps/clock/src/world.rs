//! What time it is elsewhere.

use crow_render::{Rect, TextStyle};
use crow_theme::window::CARD;
use crow_theme::{AMBER, FAINT, MUTED, PURPLE, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{Cx, Id, Kind, Ui};
use crow_win32::clock::{self, LocalTime};
use crow_win32::msg::*;
use crow_win32::timezone::{self, ZoneClock};

pub const BOX: Id = (20, 0);
/// A place that is found, and one that goes.
const FOUND: u16 = 21;
const GONE: u16 = 22;
const ADD: Id = (23, 0);
const ROW: f32 = 34.0;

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

    fn draw_places(&mut self, ui: &mut Ui<'_, '_>, area: Rect, large: &TextStyle) {
        let st = ui.st;
        let here = clock::now();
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
                let t = p.map_or_else(clock::now, |p| {
                    p.clock.as_ref().map_or_else(clock::now, ZoneClock::now)
                });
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
                    None => String::from_utf16_lossy(&t.date_picture("dddd, d MMMM")),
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
            let b = Rect::new(area.x + area.w / 2.0 - 70.0, y + 6.0, 140.0, 38.0);
            ui.button(b, "Add a place", ADD, Kind::Normal);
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
    fn comes_back() {
        let mut w = World::default();
        w.load("Tokyo Standard Time|Osaka");
        w.load("nonsense");
        assert_eq!(w.to_text(), "place=Tokyo Standard Time|Osaka\n");
    }
}
