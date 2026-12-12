//! Settings > Dock: where the dock is and what is on it, the Start menu, what dragging and
//! shortcuts do with windows, and whether CrowShell starts at sign-in. Saved at once; the
//! running dock is told ([`crate::tell_dock`]).

use crow_config::colors::{Click, Colors};
use crow_config::{Combine, DockAlign, DockDisplay, DockSize, DockStyle, Edge, Settings};
use crow_win32::monitor::{self, MonitorRects};
use crow_win32::timezone::{self, Zone};
use crow_win32::{Hwnd, Win};

use crate::dock_items::Items;
use crate::page::{Group, Note, Row, Source, TextBox, button, choice};
use crate::sign_in::{self, SignIn};

const DISPLAY: usize = 10;
const EDGE: usize = 30;
const STYLE: usize = 40;
const ALIGN: usize = 45;
const SIZE: usize = 50;
const COMBINE: usize = 55;
/// Switches: `SWITCH + index` into [`SWITCHES`].
const SWITCH: usize = 100;
const ADD_CLOCK: usize = 200;
/// What a click of the color picker does, and what it copies.
const COLOR_CLICK: usize = 60;
const COLOR_FORMATS: usize = 70;
const COLORS: usize = 71;
const COLOR_FORMAT: usize = 850;
/// Remove a clock.
const CLOCK: usize = 210;
/// An app whose icon always stands on the dock: `TRAY + index` into what is known.
const TRAY: usize = 600;
const MOST_TRAY: usize = 200;
/// Choose the tiles of quick settings; one is there or not, or goes before the one before.
const TILES: usize = 500;
const TILE: usize = 510;
const EARLIER: usize = 540;
/// Add the clock of one of Windows' time zones.
const ZONE: usize = 1000;

/// How many clocks the tooltip has room for.
const CLOCKS: usize = 5;

type Flag = fn(&mut Settings) -> &mut bool;

struct Switch {
    glyph: char,
    title: &'static str,
    sub: &'static str,
    flag: Flag,
}

const ALL_DISPLAYS: usize = 0;
const AUTOHIDE: usize = 1;
const PREVIEWS: usize = 2;
const PEEK: usize = 3;
const TOOLTIPS: usize = 4;
const SHOW_DESKTOP: usize = 5;
const SECONDS: usize = 6;
const WEEKS: usize = 7;
const WIN_KEY: usize = 8;
const RUN_BOX: usize = 9;
const SHAKE: usize = 10;
const FLIP: usize = 11;
const EXTRAS: usize = 12;
const TASKBAR: usize = 13;
const NO_EXPLORER: usize = 14;
const CLASSIC: usize = 15;
const MARKS: usize = 16;
const FLASH: usize = 17;
const FLASH_SHOWS: usize = 18;
const END_TASK: usize = 19;
const COLOR_PICKER: usize = 20;
const FOLDERS: usize = 21;
const WINDOWS_APPS: usize = 22;
const WEB: usize = 23;
const WIN_GAMES: usize = 24;

const SWITCHES: [Switch; 25] = [
    Switch {
        glyph: '\u{E7F4}',
        title: "Dock on every display",
        sub: "A dock on each monitor; the main one on the display chosen above",
        flag: |s| &mut s.all_displays,
    },
    Switch {
        glyph: '\u{ED1A}',
        title: "Hide the dock",
        sub: "It comes when the pointer is at its edge, and takes no room",
        flag: |s| &mut s.autohide,
    },
    Switch {
        glyph: '\u{E737}',
        title: "Window previews",
        sub: "Rest the pointer on an app to see its windows, live",
        flag: |s| &mut s.previews,
    },
    Switch {
        glyph: '\u{E890}',
        title: "Peek",
        sub: "Resting on a preview shows the window in its place; at the dock's end, the desktop",
        flag: |s| &mut s.peek,
    },
    Switch {
        glyph: '\u{E8BD}',
        title: "Tooltips",
        sub: "The name of the app under the pointer",
        flag: |s| &mut s.tooltips,
    },
    Switch {
        glyph: '\u{E75B}',
        title: "Show desktop button",
        sub: "A strip at the dock's end (without it, the very end does the same unseen)",
        flag: |s| &mut s.show_desktop,
    },
    Switch {
        glyph: '\u{E823}',
        title: "Seconds on the clock",
        sub: "The dock then wakes every second, not every minute",
        flag: |s| &mut s.seconds,
    },
    Switch {
        glyph: '\u{E787}',
        title: "Week numbers in the calendar",
        sub: "",
        flag: |s| &mut s.weeks,
    },
    Switch {
        glyph: '\u{E765}',
        title: "Windows key opens Start",
        sub: "CrowShell's; off: Windows' own",
        flag: |s| &mut s.win_key,
    },
    Switch {
        glyph: '\u{E756}',
        title: "Run window",
        sub: "Win+R opens it; off: the launcher",
        flag: |s| &mut s.run_box,
    },
    Switch {
        glyph: '\u{E7C2}',
        title: "Shake to minimize the others",
        sub: "Shake a window by its title bar; shake it again to bring them back",
        flag: |s| &mut s.shake,
    },
    Switch {
        glyph: '\u{E81E}',
        title: "Flip 3D for Win+Tab",
        sub: "Off: Task View, and Flip 3D with Win+Shift+Tab",
        flag: |s| &mut s.flip3d,
    },
    Switch {
        glyph: '\u{E90E}',
        title: "Window tricks",
        sub: "Win+Ctrl+T keeps a window on top, Win+Ctrl+R rolls it up, Ctrl+Alt+wheel on its \
              title makes it see-through",
        flag: |s| &mut s.window_extras,
    },
    Switch {
        glyph: '\u{E7F8}',
        title: "Replace the Windows taskbar",
        sub: "Hide it while the dock runs. Off: the dock sits beside it",
        flag: |s| &mut s.replace_taskbar,
    },
    Switch {
        glyph: '\u{EC50}',
        title: "Run without Explorer",
        sub: "Closes Windows' taskbar and desktop after sign-in; CrowShell is all there is",
        flag: |s| &mut s.without_explorer,
    },
    Switch {
        glyph: '\u{E71D}',
        title: "Classic start menu",
        sub: "Start opens Windows 7's two columns in place of the launcher",
        flag: |s| &mut s.classic_start,
    },
    Switch {
        glyph: '\u{E896}',
        title: "Progress and badges on icons",
        sub: "Downloads and copying, unread messages, and an app's buttons in its preview. \
              Only without Explorer",
        flag: |s| &mut s.marks,
    },
    Switch {
        glyph: '\u{EA8F}',
        title: "Apps that want attention flash",
        sub: "Without Explorer it takes something Microsoft doesn't document, so it is off at first",
        flag: |s| &mut s.flash,
    },
    Switch {
        glyph: '\u{ED1A}',
        title: "A hidden dock comes out for them",
        sub: "While an app asks for you",
        flag: |s| &mut s.flash_shows,
    },
    Switch {
        glyph: '\u{EA39}',
        title: "End task",
        sub: "In the menu of an app on the dock, for one that doesn't answer",
        flag: |s| &mut s.end_task,
    },
    Switch {
        glyph: '\u{EF3C}',
        title: "Color picker",
        sub: "Win+Shift+C picks a color from the screen: click to copy it, Esc to leave, the \
              wheel to look closer",
        flag: |s| &mut s.color_picker,
    },
    Switch {
        glyph: '\u{E8B7}',
        title: "Folders of other programs open in Files",
        sub: "While Explorer is off: its window for \u{201C}Show in folder\u{201D} is closed, \
              and Files shows the folder",
        flag: |s| &mut s.folder_windows,
    },
    Switch {
        glyph: '\u{E71D}',
        title: "Windows' own apps in Start",
        sub: "Task Manager, Control Panel and others that CrowShell has its own of. Off: they \
              aren't found while Explorer is off",
        flag: |s| &mut s.windows_apps,
    },
    Switch {
        glyph: '\u{E774}',
        title: "Search the web from Start",
        sub: "A tile beside what was found opens the browser; nothing is sent before",
        flag: |s| &mut s.web,
    },
    Switch {
        glyph: '\u{E7FC}',
        title: "Windows key off in games",
        sub: "While a game fills the screen it does nothing, Win+ shortcuts too; off: the game \
              and Windows have it",
        flag: |s| &mut s.win_off_in_games,
    },
];

pub struct DockPage {
    /// The displays, with the number Windows gives each.
    monitors: Vec<(MonitorRects, String)>,
    sign_in: SignIn,
    /// Windows' time zones, once a clock is to be added.
    zones: Vec<Zone>,
    adding: bool,
    search: TextBox,
    /// The formats of colors are shown to choose from.
    formats: bool,
    /// Apps that have an icon in the notification area: the program's file name, the app's.
    tray: Vec<(String, String)>,
    /// The tiles of quick settings are being chosen.
    tiles: bool,
    /// What is beside the apps.
    items: Items,
}

/// The apps whose icons can be on the dock: those the dock has seen, and those chosen.
fn tray_apps(s: &Settings) -> Vec<(String, String)> {
    let mut v = crow_config::trayapps::load();
    for exe in &s.tray_apps {
        if !v.iter().any(|(e, _)| e == exe) {
            v.push((exe.clone(), exe.trim_end_matches(".exe").to_string()));
        }
    }
    v.sort_by_key(|(_, name)| name.to_lowercase());
    v.truncate(MOST_TRAY);
    v
}

fn switch(s: &Settings, i: usize) -> Row {
    let w = &SWITCHES[i];
    let on = *(w.flag)(&mut s.clone());
    Row::new(w.glyph, w.title, w.sub).switched(on, SWITCH + i)
}

/// Every display, with the number Windows gives it ("\\.\DISPLAY2" is 2, as on the Display
/// page), or its place in the list.
fn displays_now() -> Vec<(MonitorRects, String)> {
    let all = monitor::all();
    let devices = monitor::devices();
    let same = devices.len() == all.len();
    let number = |i: usize| -> String {
        let device = devices.get(i).filter(|_| same).map_or("", |d| d.1.as_str());
        let digits = device.len() - device.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        match digits {
            0 => (i + 1).to_string(),
            n => device[device.len() - n..].to_string(),
        }
    };
    let all = all.into_iter().enumerate();
    all.map(|(i, (m, _))| (m, number(i))).collect()
}

/// What the buttons for displays of these sizes say: the size, and where two have the same
/// one, Windows' number for each.
fn display_labels(sizes: &[(i32, i32, &str)]) -> Vec<String> {
    let twice = |w, h| sizes.iter().filter(|s| (s.0, s.1) == (w, h)).count() > 1;
    (sizes.iter())
        .map(|&(w, h, n)| match twice(w, h) {
            true => format!("{w}\u{D7}{h} ({n})"),
            false => format!("{w}\u{D7}{h}"),
        })
        .collect()
}

/// "(UTC+09:00) Osaka, Sapporo, Tokyo" is a long name for a clock.
fn short_name(display: &str) -> String {
    let places = display.split_once(')').map_or(display, |(_, p)| p).trim();
    places
        .rsplit(',')
        .next()
        .unwrap_or(places)
        .trim()
        .to_string()
}

impl DockPage {
    pub fn new() -> Self {
        Self {
            monitors: displays_now(),
            sign_in: SignIn::new(),
            zones: Vec::new(),
            adding: false,
            search: TextBox::default(),
            tray: tray_apps(&Settings::load()),
            tiles: false,
            formats: false,
            items: Items::new(),
        }
    }

    fn color_rows(&self, s: &Settings) -> Vec<Row> {
        let c = Colors::load();
        let clicks = Click::ALL.iter().enumerate();
        let clicks =
            clicks.map(|(i, (v, _, label))| choice(*label, c.click == *v, COLOR_CLICK + i));
        let mut rows = vec![
            switch(s, COLOR_PICKER),
            Row::new(
                '\u{E8B0}',
                "A click",
                "The middle button always keeps picking",
            )
            .with(clicks.collect()),
            Row::new('\u{E8C8}', "It is copied as", "").with(vec![
                button("All formats and colors", COLORS),
                choice(&c.format, self.formats, COLOR_FORMATS),
            ]),
        ];
        if self.formats {
            let all = c.formats().enumerate();
            rows.extend(all.map(|(i, f)| Row::pick(f.0, f.0 == c.format, COLOR_FORMAT + i)));
        }
        rows
    }

    /// The icons that always stand on the dock.
    fn icons(&self, s: &Settings) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .tray
            .iter()
            .enumerate()
            .map(|(i, (exe, name))| {
                let on = s.tray_apps.contains(exe);
                let sub = if on {
                    "Always on the dock"
                } else {
                    "Among the background apps"
                };
                Row::new('\u{E7C4}', name.clone(), sub).switched(on, TRAY + i)
            })
            .collect();
        if rows.is_empty() {
            let sub = "They are listed here once the dock has seen one";
            rows.push(Row::new('\u{E7C4}', "No app has an icon yet", sub));
        }
        rows
    }

    /// The color picker's own settings, which it reads each time.
    fn change_colors(f: impl FnOnce(&mut Colors)) -> Note {
        let mut c = Colors::load();
        f(&mut c);
        let r = c.save();
        r.err()
            .map(|e| (format!("Couldn't save the settings: {e}"), true))
    }

    /// The tiles of quick settings.
    fn tile_rows(&self, s: &Settings) -> Vec<Row> {
        let chosen = s.quick_tiles();
        let label = |i: &usize| crow_config::QUICK_TILES.get(*i).map_or("", |t| t.1);
        let label_of = if self.tiles { "Close" } else { "Choose" };
        let sub: Vec<&str> = chosen.iter().map(label).collect();
        let mut rows =
            vec![Row::new('\u{E8A9}', "Tiles", sub.join(", ")).with(vec![button(label_of, TILES)])];
        if self.tiles {
            let others = (0..crow_config::QUICK_TILES.len()).filter(|i| !chosen.contains(i));
            for (at, i) in chosen.iter().copied().chain(others).enumerate() {
                let on = at < chosen.len();
                let mut row = Row::new(' ', label(&i), "");
                if on && at > 0 {
                    row = row.with(vec![button("Earlier", EARLIER + i)]);
                }
                rows.push(row.switched(on, TILE + i));
            }
        }
        rows
    }

    fn displays(&self) -> Vec<(DockDisplay, String)> {
        let mut v = vec![
            (DockDisplay::Primary, "Primary".to_string()),
            (DockDisplay::Largest, "Largest".to_string()),
        ];
        // A choice only where there is one.
        if self.monitors.len() > 1 {
            let sizes: Vec<_> = (self.monitors.iter())
                .map(|(m, n)| (m.monitor.width(), m.monitor.height(), n.as_str()))
                .collect();
            let labels = display_labels(&sizes).into_iter().enumerate();
            v.extend(labels.map(|(i, label)| (DockDisplay::Index(i), label)));
        }
        v
    }

    fn clocks(&self, s: &Settings) -> Vec<Row> {
        let mut rows = self.items.clock(s);
        rows.extend([switch(s, SECONDS), switch(s, WEEKS)]);
        for (i, (name, zone)) in s.zones.iter().enumerate() {
            let now = timezone::ZoneClock::new(zone).map_or_else(
                || "Windows doesn't know this time zone".into(),
                |z| String::from_utf16_lossy(&z.now().time_short()),
            );
            let remove = vec![button("Remove", CLOCK + i)];
            rows.push(Row::new('\u{E774}', name.clone(), now).with(remove));
        }
        if s.zones.len() < CLOCKS {
            let sub = match (self.adding, self.search.0.as_str()) {
                (false, _) => "Shown when the pointer rests on the dock's clock".to_string(),
                (true, "") => "Type to search".into(),
                (true, q) => format!("\u{201C}{q}\u{201D}"),
            };
            let label = if self.adding { "Close" } else { "Add" };
            rows.push(
                Row::new('\u{E774}', "Clock of another place", sub)
                    .with(vec![button(label, ADD_CLOCK)]),
            );
        }
        if self.adding {
            let q = self.search.0.to_lowercase();
            rows.extend(
                self.zones
                    .iter()
                    .enumerate()
                    .filter(|(_, z)| z.display.to_lowercase().contains(&q))
                    .map(|(i, z)| Row::pick(&z.display, false, ZONE + i)),
            );
        }
        rows
    }
}

impl Source for DockPage {
    fn window(&mut self, win: Win) {
        self.items.window(win);
        self.sign_in.window(win);
    }

    fn woke(&mut self) -> Note {
        self.items.woke();
        self.sign_in.woke()
    }

    fn refresh(&mut self) {
        self.items.refresh();
        self.monitors = displays_now();
        self.sign_in.refresh();
        self.tray = tray_apps(&Settings::load());
    }

    fn groups(&mut self) -> Vec<Group> {
        let s = Settings::load();
        let displays = self
            .displays()
            .into_iter()
            .enumerate()
            .map(|(i, (d, label))| choice(label, s.dock_display == d, DISPLAY + i))
            .collect();
        let edges = Edge::ALL.iter().enumerate().map(|(i, e)| {
            let label = match e {
                Edge::Bottom => "Bottom",
                Edge::Top => "Top",
                Edge::Left => "Left",
                Edge::Right => "Right",
            };
            choice(label, s.dock_edge == *e, EDGE + i)
        });
        let styles = DockStyle::ALL.iter().enumerate().map(|(i, v)| {
            let label = match v {
                DockStyle::Floating => "Floating",
                DockStyle::Bar => "Whole edge",
            };
            choice(label, s.dock_style == *v, STYLE + i)
        });
        let aligns = DockAlign::ALL.iter().enumerate().map(|(i, v)| {
            let label = match (v, s.dock_edge.upright()) {
                (DockAlign::Center, _) => "Middle",
                (DockAlign::Start, false) => "Left",
                (DockAlign::Start, true) => "Top",
            };
            choice(label, s.dock_align == *v, ALIGN + i)
        });
        let sizes = DockSize::ALL.iter().enumerate().map(|(i, v)| {
            let label = match v {
                DockSize::Small => "Small",
                DockSize::Medium => "Medium",
                DockSize::Large => "Large",
            };
            choice(label, s.dock_size == *v, SIZE + i)
        });
        let combines = Combine::ALL.iter().enumerate().map(|(i, v)| {
            let label = match v {
                Combine::Always => "Always",
                Combine::WhenFull => "When full",
                Combine::Never => "Never",
            };
            choice(label, s.combine == *v, COMBINE + i)
        });
        let mut crowshell = self.sign_in.rows();
        crowshell.extend([
            switch(&s, TASKBAR),
            switch(&s, NO_EXPLORER),
            switch(&s, FOLDERS),
        ]);
        let mut shell = self.sign_in.shell_rows(&s);
        shell.push(switch(&s, WINDOWS_APPS));

        let mut apps = self.items.apps(&s);
        apps.extend([
            Row::new(
                '\u{E8F4}',
                "Windows of an app share a button",
                "Off with titles, it is as Windows XP did it",
            )
            .with(combines.collect()),
            switch(&s, PREVIEWS),
            switch(&s, PEEK),
            switch(&s, TOOLTIPS),
            switch(&s, MARKS),
            switch(&s, FLASH),
            switch(&s, FLASH_SHOWS),
        ]);
        apps.extend(self.items.more_apps(&s));
        let mut start = vec![
            switch(&s, CLASSIC),
            switch(&s, WIN_KEY),
            switch(&s, WIN_GAMES),
            switch(&s, RUN_BOX),
            switch(&s, WEB),
        ];
        start.extend(self.items.start(&s));

        let mut groups = vec![
            Group::new(
                "",
                vec![
                    Row::new('\u{E7F4}', "Display", "Primary follows Windows").with(displays),
                    switch(&s, ALL_DISPLAYS),
                    Row::new('\u{E90E}', "Edge of the screen", "").with(edges.collect()),
                    Row::new('\u{E75B}', "Shape", "").with(styles.collect()),
                    Row::new('\u{E8E3}', "Apps are in the", "").with(aligns.collect()),
                    Row::new('\u{E740}', "Size", "").with(sizes.collect()),
                    switch(&s, AUTOHIDE),
                ],
            ),
            Group::new("Apps", apps),
            self.items.cards(&s, switch(&s, SHOW_DESKTOP)),
        ];
        groups.extend(self.items.details(&s));
        groups.extend([
            Group::new("Icons of background apps", self.icons(&s)),
            Group::new("Quick settings", self.tile_rows(&s)),
            Group::new("Clock", self.clocks(&s)),
            Group::new("Start", start),
            Group::new(
                "Windows",
                vec![
                    switch(&s, SHAKE),
                    switch(&s, FLIP),
                    switch(&s, EXTRAS),
                    switch(&s, END_TASK),
                ],
            ),
            Group::new("Colors", self.color_rows(&s)),
            Group::new("CrowShell", crowshell),
            Group::new("Windows' own shell", shell),
        ]);
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        // The dock and other pages save settings too.
        let mut s = Settings::load();
        match id {
            id if id <= sign_in::LAST => return self.sign_in.click(id, win),
            id if Items::mine(id) => {
                if !self.items.click(id, &mut s) {
                    return None;
                }
            }
            ADD_CLOCK => {
                self.adding = !self.adding;
                self.search = TextBox::default();
                if self.zones.is_empty() {
                    self.zones = timezone::zones();
                }
                return None;
            }
            COLORS => return crate::open_ours("crowshell-colors.exe"),
            COLOR_FORMATS => {
                self.formats = !self.formats;
                return None;
            }
            id if (COLOR_FORMAT..ZONE).contains(&id) => {
                self.formats = false;
                return Self::change_colors(|c| {
                    let name = c.formats().nth(id - COLOR_FORMAT).map(|f| f.0.to_string());
                    c.format = name.unwrap_or_default();
                });
            }
            id if (COLOR_CLICK..COLOR_FORMATS).contains(&id) => {
                let click = Click::ALL.get(id - COLOR_CLICK)?.0;
                return Self::change_colors(|c| c.click = click);
            }
            id if id >= ZONE => {
                let z = self.zones.get(id - ZONE)?;
                s.zones.push((short_name(&z.display), z.key.clone()));
                self.adding = false;
            }
            id if id >= TRAY => {
                let (exe, _) = self.tray.get(id - TRAY)?.clone();
                match s.tray_apps.iter().position(|a| *a == exe) {
                    Some(at) => {
                        s.tray_apps.remove(at);
                    }
                    None => s.tray_apps.push(exe),
                }
            }
            TILES => {
                self.tiles = !self.tiles;
                return None;
            }
            id if id >= EARLIER => {
                let mut tiles = s.quick_tiles();
                let at = tiles.iter().position(|t| *t == id - EARLIER)?;
                tiles.swap(at.checked_sub(1)?, at);
                s.set_quick_tiles(&tiles);
            }
            id if id >= TILE => {
                let mut tiles = s.quick_tiles();
                match tiles.iter().position(|t| *t == id - TILE) {
                    // One stays.
                    Some(_) if tiles.len() == 1 => return None,
                    Some(at) => {
                        tiles.remove(at);
                    }
                    None => tiles.push(id - TILE),
                }
                s.set_quick_tiles(&tiles);
            }
            id if id >= CLOCK => {
                let i = id - CLOCK;
                if i < s.zones.len() {
                    s.zones.remove(i);
                }
            }
            id if id >= SWITCH => {
                let on = (SWITCHES.get(id - SWITCH)?.flag)(&mut s);
                *on = !*on;
            }
            id if id >= COMBINE => s.combine = *Combine::ALL.get(id - COMBINE)?,
            id if id >= SIZE => s.dock_size = *DockSize::ALL.get(id - SIZE)?,
            id if id >= ALIGN => s.dock_align = *DockAlign::ALL.get(id - ALIGN)?,
            id if id >= STYLE => s.dock_style = *DockStyle::ALL.get(id - STYLE)?,
            id if id >= EDGE => s.dock_edge = *Edge::ALL.get(id - EDGE)?,
            id => s.dock_display = self.displays().get(id.checked_sub(DISPLAY)?)?.0,
        }
        save(&s)
    }

    fn busy(&self) -> bool {
        self.sign_in.busy()
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let mut s = Settings::load();
        if let Some(changed) = self.items.typed(c, &mut s) {
            return Some(if changed { save(&s) } else { None });
        }
        if !self.adding {
            return None;
        }
        if c == '\u{1b}' {
            self.adding = false;
        } else if !self.search.type_char(c) {
            return None;
        }
        Some(None)
    }

    fn pasted(&mut self, text: &str) {
        self.items.pasted(text);
        if self.adding {
            self.search.paste(text);
        }
    }
}

/// Saves the settings and tells the dock.
pub(crate) fn save(s: &Settings) -> Note {
    if let Err(e) = s.save() {
        return Some((format!("Couldn't save the settings: {e}"), true));
    }
    let running = Hwnd::find_by_class(crate::DOCK_CLASS).is_some();
    if running {
        crate::tell_dock();
    }
    let said = if running {
        "Saved. The dock has been updated."
    } else {
        "Saved. The dock will use it the next time it starts."
    };
    Some((said.into(), false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_is_named_after_a_place() {
        assert_eq!(short_name("(UTC+09:00) Osaka, Sapporo, Tokyo"), "Tokyo");
        assert_eq!(
            short_name("(UTC) Coordinated Universal Time"),
            "Coordinated Universal Time"
        );
        assert_eq!(short_name("Mars"), "Mars");
    }

    #[test]
    fn displays_of_one_size_are_told_apart() {
        let two = display_labels(&[(2560, 1440, "2"), (2560, 1440, "1")]);
        assert_eq!(two, ["2560\u{D7}1440 (2)", "2560\u{D7}1440 (1)"]);
        let other = display_labels(&[(2560, 1440, "1"), (1920, 1080, "2")]);
        assert_eq!(other, ["2560\u{D7}1440", "1920\u{D7}1080"]);
    }

    #[test]
    fn every_switch_is_its_own() {
        for (i, a) in SWITCHES.iter().enumerate() {
            let mut s = Settings::default();
            let before = s.clone();
            let on = (a.flag)(&mut s);
            *on = !*on;
            assert_ne!(s, before);
            for b in &SWITCHES[i + 1..] {
                assert_eq!(
                    *(b.flag)(&mut s),
                    *(b.flag)(&mut before.clone()),
                    "{}",
                    b.title
                );
            }
        }
    }
}
