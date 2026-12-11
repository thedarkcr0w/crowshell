//! Settings > Multitasking: the desktops and whose windows the dock and Alt+Tab show, what
//! dragging, the keys and the layouts do with windows, the places for them that the user
//! draws on a picture of a display, and Windows' own switches for arranging windows. The
//! dock does it all ([`crate::tell_dock`]); only the last ones are Windows'.

use crow_config::Settings;
use crow_config::zones::{MOST, Place, Zones};
use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::CARD;
use crow_theme::{ACCENT, FAINT, FONT, FONT_DISPLAY, MUTED, TEXT};
use crow_win32::arranging::Switch as Own;
use crow_win32::monitor::{self, Named};
use crow_win32::{Hwnd, Win};

use crate::page::{Group, ListPage, Note, Page, Row, Source, Stop, button, choice};

/// Switches of ours: `SWITCH + index` into [`SWITCHES`].
const SWITCH: usize = 1;
const IN_DOCK: usize = 50;
const IN_SWITCHER: usize = 52;
/// Windows' own: `OWN + index` into [`Own::ALL`].
const OWN: usize = 60;
const DISPLAY: usize = 100;
const TEMPLATE: usize = 120;
const REMOVE: usize = 140;
const CLEAR: usize = 141;
/// A program is no longer on every desktop.
const APP: usize = 200;

/// The room of the picture of a display.
const ROOM_H: f32 = 330.0;
/// Places are drawn on lines, so many across and down.
const GRID: (u16, u16) = (24, 12);
/// Less than this far is a click, in DIPs.
const CLICK: f32 = 6.0;

struct Switch {
    glyph: char,
    title: &'static str,
    sub: &'static str,
    flag: fn(&mut Settings) -> &mut bool,
}

const DESKTOPS: usize = 0;
const SNAP: usize = 1;
const DRAG: usize = 2;
const QUARTERS: usize = 3;
const LAYOUTS: usize = 4;
const BAR: usize = 5;
const ASSIST: usize = 6;
const RESIZE: usize = 7;
const GROUPS: usize = 8;
const ZONES: usize = 9;
const SHAKE: usize = 10;
const PLACES: usize = 11;

const SWITCHES: [Switch; 12] = [
    Switch {
        glyph: '\u{E7C4}',
        title: "Several desktops",
        sub: "Win+Ctrl+D makes another; off: every window is on one",
        flag: |s| &mut s.desktops,
    },
    Switch {
        glyph: '\u{E90E}',
        title: "Snap windows",
        sub: "Win and an arrow put the window in front into half of the display",
        flag: |s| &mut s.snap,
    },
    Switch {
        glyph: '\u{E7C2}',
        title: "Drag to the edges",
        sub: "A window dragged to an edge or a corner fills a half or a quarter",
        flag: |s| &mut s.snap_drag,
    },
    Switch {
        glyph: '\u{F0E2}',
        title: "Quarters with the arrows",
        sub: "From a half, Win+Up and Win+Down make a quarter",
        flag: |s| &mut s.snap_quarters,
    },
    Switch {
        glyph: '\u{E80A}',
        title: "Layouts with Win+Z",
        sub: "Pictures to choose from: a click, or the numbers on them",
        flag: |s| &mut s.snap_layouts,
    },
    Switch {
        glyph: '\u{E74A}',
        title: "Layouts while dragging",
        sub: "They come down when a window is dragged to the top of the display",
        flag: |s| &mut s.snap_bar,
    },
    Switch {
        glyph: '\u{E8A9}',
        title: "Offer the other windows",
        sub: "After one was snapped, choose which go into the rest of the display",
        flag: |s| &mut s.snap_assist,
    },
    Switch {
        glyph: '\u{E784}',
        title: "Resize windows together",
        sub: "The ones snapped beside a window that is resized give way",
        flag: |s| &mut s.snap_resize,
    },
    Switch {
        glyph: '\u{F168}',
        title: "Bring windows forward together",
        sub: "The ones snapped beside each other come to the front with one of them",
        flag: |s| &mut s.snap_groups,
    },
    Switch {
        glyph: '\u{E9E9}',
        title: "Drag with Shift",
        sub: "The places show, and the window goes into the one under the pointer",
        flag: |s| &mut s.snap_zones,
    },
    Switch {
        glyph: '\u{E7C2}',
        title: "Shake to minimize the others",
        sub: "Shake a window by its title bar; shake it again to bring them back",
        flag: |s| &mut s.shake,
    },
    Switch {
        glyph: '\u{E7F4}',
        title: "Back to their display",
        sub: "Windows of a display that was unplugged go back when it is there again",
        flag: |s| &mut s.remember_places,
    },
];

/// Where a place is: from the left, the top, its width and height.
type Where = (u16, u16, u16, u16);

/// Places to begin with.
const TEMPLATES: [(&str, &[Where]); 4] = [
    ("Halves", &[(0, 0, 5000, 10000), (5000, 0, 5000, 10000)]),
    (
        "Thirds",
        &[
            (0, 0, 3333, 10000),
            (3333, 0, 3334, 10000),
            (6667, 0, 3333, 10000),
        ],
    ),
    (
        "Wide middle",
        &[
            (0, 0, 2500, 10000),
            (2500, 0, 5000, 10000),
            (7500, 0, 2500, 10000),
        ],
    ),
    (
        "Grid",
        &[
            (0, 0, 5000, 5000),
            (5000, 0, 5000, 5000),
            (0, 5000, 5000, 5000),
            (5000, 5000, 5000, 5000),
        ],
    ),
];

/// A drag on the picture, from and to (0 to 1), and how far it went in DIPs.
#[derive(Clone, Copy)]
struct Stroke {
    from: (f32, f32),
    to: (f32, f32),
    far: f32,
}

struct Rows {
    own: [Option<bool>; 4],
    displays: Vec<Named>,
    /// The display whose places are shown.
    display: usize,
    zones: Zones,
    selected: Option<usize>,
    stroke: Option<Stroke>,
    explorer: bool,
}

/// "chrome.exe" of a path.
fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

impl Rows {
    fn new() -> Self {
        let mut r = Self {
            own: [None; 4],
            displays: Vec::new(),
            display: 0,
            zones: Zones::default(),
            selected: None,
            stroke: None,
            explorer: false,
        };
        r.refresh();
        r
    }

    fn switch(s: &Settings, i: usize) -> Row {
        let w = &SWITCHES[i];
        let on = *(w.flag)(&mut s.clone());
        Row::new(w.glyph, w.title, w.sub).switched(on, SWITCH + i)
    }

    fn places(&self) -> &[Place] {
        let d = self.displays.get(self.display);
        d.map_or(&[], |d| self.zones.of(&d.name))
    }

    /// Changes the places of the display that is shown, and keeps them.
    fn set_places(&mut self, places: Vec<Place>) -> Note {
        let name = self.displays.get(self.display)?.name.clone();
        self.selected = None;
        self.zones.set(&name, places);
        match self.zones.save() {
            Ok(()) => None, // read when a window is dragged
            Err(e) => Some((format!("Couldn't save the places: {e}"), true)),
        }
    }

    fn own_row(&self, i: usize) -> Row {
        let (glyph, title, sub) = match Own::ALL[i] {
            Own::Arranging => (
                '\u{E90E}',
                "Arrange windows",
                "All of Windows' own; the others count only with it",
            ),
            Own::DockMoving => (
                '\u{E7C2}',
                "Dock at the edges",
                "A window moved to the top, left or right edge",
            ),
            Own::SnapSizing => (
                '\u{E784}',
                "Size to the display's height",
                "A window whose border is dragged to the top or bottom",
            ),
            Own::DragFromMaximized => (
                '\u{E923}',
                "Drag out of maximized",
                "A maximized window dragged by its title bar gets its size back",
            ),
        };
        match self.own[i] {
            Some(on) => Row::new(glyph, title, sub).switched(on, OWN + i),
            None => Row::new(glyph, title, "Windows doesn't say"),
        }
    }

    fn zone_rows(&self, s: &Settings) -> Vec<Row> {
        let mut rows = vec![Self::switch(s, ZONES)];
        if self.displays.len() > 1 {
            let each = self.displays.iter().enumerate().map(|(i, d)| {
                let m = d.rects.monitor;
                let label = format!("{}×{}", m.width(), m.height());
                choice(label, i == self.display, DISPLAY + i)
            });
            rows.push(
                Row::new('\u{E7F4}', "Display", "Each has places of its own").with(each.collect()),
            );
        }
        let templates = TEMPLATES.iter().enumerate();
        rows.push(
            Row::new('\u{E80A}', "Begin with", "In place of the ones there are")
                .with(templates.map(|(i, t)| button(t.0, TEMPLATE + i)).collect()),
        );
        rows.push(Row::room(ROOM_H));
        let n = self.places().len();
        if n > 0 {
            let mut buttons = Vec::new();
            if self.selected.is_some() {
                buttons.push(button("Remove this one", REMOVE));
            }
            buttons.push(button("Remove all", CLEAR));
            let (title, sub) = match self.selected {
                Some(i) => (format!("Place {}", i + 1), "Chosen in the picture"),
                None if n == 1 => ("1 place".into(), "Click it to choose it"),
                None => (format!("{n} places"), "Click one to choose it"),
            };
            rows.push(Row::new('\u{E74D}', title, sub).with(buttons));
        }
        rows
    }
}

impl Source for Rows {
    fn refresh(&mut self) {
        self.own = Own::ALL.map(Own::get);
        self.displays = monitor::named();
        self.display = self.display.min(self.displays.len().saturating_sub(1));
        self.zones = Zones::load();
        self.selected = None;
        self.explorer = crow_win32::taskbar::primary().is_some();
    }

    fn groups(&mut self) -> Vec<Group> {
        let s = Settings::load();
        let two = |on: bool, id| {
            vec![
                choice("This desktop", !on, id),
                choice("All desktops", on, id + 1),
            ]
        };
        let mut desktops = vec![
            Self::switch(&s, DESKTOPS),
            Row::new('\u{E75B}', "The dock shows windows of", "")
                .with(two(s.desktops_in_dock, IN_DOCK)),
            Row::new('\u{E8AB}', "Alt+Tab shows windows of", "")
                .with(two(s.desktops_in_switcher, IN_SWITCHER)),
        ];
        for (i, p) in s.desktops_everywhere.iter().enumerate() {
            desktops.push(
                Row::new('\u{E718}', file_name(p), "Its windows are on every desktop")
                    .icon(Some(p.clone()))
                    .with(vec![button("Only on one", APP + i)]),
            );
        }
        let mut about = "Win+Ctrl+Left and Right change the desktop, and with Shift take the \
                         window in front along. Win+Ctrl+F4 closes one: its windows go to the \
                         one beside it. Win+Tab shows them all; drag a window onto one there. \
                         Win+Ctrl+Alt+Home brings every window here."
            .to_string();
        if self.explorer {
            about = "Explorer is running: its own desktops and snapping are there, not these. "
                .to_string()
                + &about;
        }
        vec![
            Group::new("Desktops", desktops).about(about),
            Group::new(
                "Snapping",
                [SNAP, DRAG, QUARTERS, LAYOUTS, BAR, ASSIST, RESIZE, GROUPS]
                    .iter()
                    .map(|i| Self::switch(&s, *i))
                    .collect(),
            ),
            Group::new("Places of your own", self.zone_rows(&s)).about(
                "Draw places for windows on the picture of the display: press and drag. Then \
                 hold Shift while you drag a window. They are among the layouts of Win+Z too.",
            ),
            Group::new(
                "Windows",
                vec![Self::switch(&s, SHAKE), Self::switch(&s, PLACES)],
            ),
            Group::new(
                "Windows' own",
                (0..Own::ALL.len()).map(|i| self.own_row(i)).collect(),
            )
            .about("Windows and some apps go by these."),
        ]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        let mut s = Settings::load();
        match id {
            OWN.. if id < OWN + Own::ALL.len() => {
                let i = id - OWN;
                let on = !self.own[i]?;
                let r = Own::ALL[i].set(on);
                self.own = Own::ALL.map(Own::get);
                return Some(match r {
                    Ok(true) => ("Windows does it that way now.".into(), false),
                    Ok(false) => ("Windows left it as it was.".into(), true),
                    Err(e) => (format!("Windows refused: {}", e.message()), true),
                });
            }
            DISPLAY.. if id < TEMPLATE => {
                (self.display, self.selected) = (id - DISPLAY, None);
                return None;
            }
            TEMPLATE.. if id < TEMPLATE + TEMPLATES.len() => {
                let places = TEMPLATES[id - TEMPLATE].1.iter();
                return self.set_places(
                    places
                        .filter_map(|p| Place::new(p.0, p.1, p.2, p.3))
                        .collect(),
                );
            }
            REMOVE => {
                let i = self.selected?;
                let mut places = self.places().to_vec();
                if i < places.len() {
                    places.remove(i);
                }
                return self.set_places(places);
            }
            CLEAR => return self.set_places(Vec::new()),
            APP.. => {
                if id - APP < s.desktops_everywhere.len() {
                    s.desktops_everywhere.remove(id - APP);
                }
            }
            IN_DOCK.. if id < IN_DOCK + 2 => s.desktops_in_dock = id > IN_DOCK,
            IN_SWITCHER.. if id < IN_SWITCHER + 2 => s.desktops_in_switcher = id > IN_SWITCHER,
            _ => {
                let on = (SWITCHES.get(id.checked_sub(SWITCH)?)?.flag)(&mut s);
                *on = !*on;
            }
        }
        if let Err(e) = s.save() {
            return Some((format!("Couldn't save the settings: {e}"), true));
        }
        let running = Hwnd::find_by_class(crate::DOCK_CLASS).is_some();
        if running {
            crate::tell_dock();
        }
        let said = match running {
            true => "Saved. The dock has been updated.",
            false => "Saved. The dock will use it the next time it starts.",
        };
        Some((said.into(), false))
    }
}

pub struct MultitaskPage {
    list: ListPage<Rows>,
    number: TextStyle,
    hint: TextStyle,
}

impl MultitaskPage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            list: ListPage::new(r, Rows::new())?,
            number: r.text_style(FONT_DISPLAY, 20.0, S, Align::Center)?,
            hint: r.text_style(FONT, 12.0, N, Align::Center)?,
        })
    }

    /// Where the picture of the display is.
    fn screen(&self, area: Rect) -> Option<Rect> {
        let rows = &self.list.source;
        let m = rows.displays.get(rows.display)?.rects.work;
        let room = self.list.room(area)?.inset(20.0, 20.0);
        let (w, h) = (m.width().max(1) as f32, m.height().max(1) as f32);
        let s = (room.w / w).min(room.h / h);
        let (w, h) = (w * s, h * s);
        let (x, y) = (room.x + (room.w - w) / 2.0, room.y + (room.h - h) / 2.0);
        Some(Rect::new(x, y, w, h))
    }

    fn draw_screen(&self, c: &mut Canvas<'_>, room: Rect, screen: Rect) {
        let rows = &self.list.source;
        c.fill_round_rect(room, 12.0, CARD);
        c.fill_round_rect(screen, 8.0, Color::rgba(0, 0, 0, 0.3));
        let at = |p: &Place| {
            let f = |v: u16| f32::from(v) / f32::from(crow_config::zones::WHOLE);
            Rect::new(
                screen.x + f(p.x) * screen.w,
                screen.y + f(p.y) * screen.h,
                f(p.w) * screen.w,
                f(p.h) * screen.h,
            )
            .inset(2.0, 2.0)
        };
        for (i, p) in rows.places().iter().enumerate() {
            let r = at(p);
            let on = rows.selected == Some(i);
            let fill = match on {
                true => ACCENT.with_alpha(0.4),
                false => Color::rgba(255, 255, 255, 0.1),
            };
            c.fill_round_rect(r, 6.0, fill);
            let edge = if on { ACCENT } else { TEXT.with_alpha(0.3) };
            c.stroke_round_rect(r.inset(0.5, 0.5), 5.5, edge, 1.0);
            let n: Vec<u16> = (i + 1).to_string().encode_utf16().collect();
            c.text(&n, &self.number, r, if on { TEXT } else { MUTED });
        }
        if let Some(k) = rows.stroke.filter(|k| k.far > CLICK) {
            if let Some(p) = Place::between(k.from, k.to, GRID) {
                let r = at(&p);
                c.fill_round_rect(r, 6.0, ACCENT.with_alpha(0.3));
                c.stroke_round_rect(r.inset(1.0, 1.0), 5.0, ACCENT, 2.0);
            }
        } else if rows.places().is_empty() {
            let t: Vec<u16> = "Press and drag here to draw a place"
                .encode_utf16()
                .collect();
            c.text(&t, &self.hint, screen, FAINT);
        }
    }
}

impl Page for MultitaskPage {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        self.list.place(area, title)
    }

    fn refresh(&mut self) {
        Page::refresh(&mut self.list);
    }

    fn woke(&mut self) -> Note {
        self.list.woke()
    }

    fn settle(&mut self) {
        // For snapshots: places, one of them chosen.
        if std::env::var_os("CROWSHELL_SNAPSHOT_ZONES").is_some() {
            let rows = &mut self.list.source;
            let name = rows.displays.first().map(|d| d.name.clone());
            let places = TEMPLATES[2].1.iter();
            let places = places.filter_map(|p| Place::new(p.0, p.1, p.2, p.3));
            rows.zones.set(&name.unwrap_or_default(), places.collect());
            rows.selected = Some(1);
        }
        self.list.reload();
    }

    fn height(&self, area: Rect) -> f32 {
        Page::height(&self.list, area)
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.list.hit(area, x, y)
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        self.list.stops(area)
    }

    fn typing(&self) -> Option<usize> {
        self.list.typing()
    }

    fn is_field(&self, hit: usize) -> bool {
        self.list.is_field(hit)
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        self.list.nudge(hit, by, area)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        self.list.click(hit, win)
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        let Some(s) = self.screen(area).filter(|s| s.contains(x, y)) else {
            return self.list.press(area, x, y);
        };
        let at = ((x - s.x) / s.w, (y - s.y) / s.h);
        self.list.source.stroke = Some(Stroke {
            from: at,
            to: at,
            far: 0.0,
        });
        true
    }

    fn drag(&mut self, area: Rect, x: f32, y: f32) {
        let screen = self.screen(area);
        let (Some(k), Some(s)) = (&mut self.list.source.stroke, screen) else {
            return self.list.drag(area, x, y);
        };
        k.to = ((x - s.x) / s.w, (y - s.y) / s.h);
        let (dx, dy) = ((k.to.0 - k.from.0) * s.w, (k.to.1 - k.from.1) * s.h);
        k.far = k.far.max(dx.hypot(dy));
    }

    fn release(&mut self) -> Note {
        let Some(k) = self.list.source.stroke.take() else {
            return self.list.release();
        };
        let rows = &mut self.list.source;
        let mut note = None;
        if k.far <= CLICK {
            // The smallest one there; once more, and it is no longer chosen.
            let there = rows.places().iter().enumerate();
            let hit = there
                .filter(|(_, p)| p.contains(k.from.0, k.from.1))
                .min_by_key(|(_, p)| u32::from(p.w) * u32::from(p.h))
                .map(|(i, _)| i);
            rows.selected = hit.filter(|h| rows.selected != Some(*h));
        } else if let Some(p) = Place::between(k.from, k.to, GRID) {
            let mut places = rows.places().to_vec();
            if places.len() >= MOST {
                note = Some((format!("{MOST} places are as many as there can be."), true));
            } else {
                places.push(p);
                note = rows.set_places(places);
            }
        }
        self.list.reload();
        note
    }

    fn minimized(&self) {
        self.list.minimized();
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        ListPage::draw(&self.list, c, r, area, view, hover);
        if let (Some(room), Some(screen)) = (self.list.room(area), self.screen(area))
            && room.bottom() > view.y
            && room.y < view.bottom()
        {
            self.draw_screen(c, room, screen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_switch_is_its_own() {
        for (i, a) in SWITCHES.iter().enumerate() {
            let mut s = Settings::default();
            let on = (a.flag)(&mut s);
            *on = !*on;
            for b in &SWITCHES[i + 1..] {
                let before = *(b.flag)(&mut Settings::default());
                assert_eq!(*(b.flag)(&mut s), before, "{}", b.title);
            }
        }
        // What can be clicked doesn't run into each other.
        assert!(SWITCH + SWITCHES.len() <= IN_DOCK && IN_SWITCHER + 2 <= OWN);
        assert!(OWN + Own::ALL.len() <= DISPLAY && TEMPLATE + TEMPLATES.len() <= REMOVE);
    }

    #[test]
    fn templates_are_on_the_display() {
        for (name, places) in TEMPLATES {
            for p in places {
                assert!(Place::new(p.0, p.1, p.2, p.3).is_some(), "{name}");
            }
        }
    }

    #[test]
    fn places_are_drawn_and_chosen() {
        let r = Renderer::new().unwrap();
        let mut p = MultitaskPage::new(&r).unwrap();
        // Nothing of the user's is read or written.
        p.list.source.zones = Zones::default();
        p.list.reload();
        let area = Rect::new(248.0, 92.0, 904.0, 624.0);
        let Some(s) = p.screen(area) else {
            return; // no display
        };
        assert!(!p.press(area, area.x + 5.0, area.y + 5.0));
        assert!(p.press(area, s.x + 10.0, s.y + 10.0));
        p.drag(area, s.x + s.w / 2.0, s.bottom() + 40.0);
        let k = p.list.source.stroke.take().unwrap();
        let place = Place::between(k.from, k.to, GRID).unwrap();
        assert_eq!((place.x, place.w, place.h), (0, 5000, 10000));
        let name = p.list.source.displays[0].name.clone();
        p.list.source.zones.set(&name, vec![place]);
        let click = |p: &mut MultitaskPage, x: f32| {
            p.press(area, s.x + x * s.w, s.y + s.h / 2.0);
            p.release();
            p.list.source.selected
        };
        assert_eq!(click(&mut p, 0.2), Some(0));
        assert_eq!(click(&mut p, 0.2), None);
        assert_eq!(click(&mut p, 0.8), None);
    }
}
