//! Settings > Dock: where the dock is and what is on it, the Start menu, what dragging and
//! shortcuts do with windows, and whether CrowShell starts at sign-in. Saved at once; the
//! running dock is told ([`crate::tell_dock`]).

use crow_config::colors::{Click, Colors};
use crow_config::{Combine, DockAlign, DockDisplay, DockSize, DockStyle, Edge, Settings};
use crow_win32::monitor::{self, MonitorRects};
use crow_win32::timezone::{self, Zone};
use crow_win32::{Hwnd, Win};

use crate::page::{Group, Note, Row, Source, TextBox, button, choice};

/// The name of this user's sign-in (Run) entry for CrowShell.
const RUN_NAME: &str = "CrowShell";

const SIGN_IN: usize = 1;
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
const COLOR_FORMAT: usize = 500;
/// Remove a clock.
const CLOCK: usize = 210;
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
const LABELS: usize = 2;
const PREVIEWS: usize = 3;
const PEEK: usize = 4;
const TOOLTIPS: usize = 5;
const PC_INFO: usize = 6;
const SHOW_DESKTOP: usize = 7;
const SECONDS: usize = 8;
const WEEKS: usize = 9;
const WIN_KEY: usize = 10;
const RUN_BOX: usize = 11;
const SHAKE: usize = 12;
const FLIP: usize = 13;
const EXTRAS: usize = 14;
const TASKBAR: usize = 15;
const NO_EXPLORER: usize = 16;
const CLASSIC: usize = 17;
const END_TASK: usize = 18;
const COLOR_PICKER: usize = 19;

const SWITCHES: [Switch; 20] = [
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
        glyph: '\u{E8D2}',
        title: "Window titles",
        sub: "Beside the icons of open apps (not where the dock stands upright)",
        flag: |s| &mut s.labels,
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
        glyph: '\u{E9D9}',
        title: "PC info",
        sub: "CPU, RAM and GPU load, updated every 2 seconds",
        flag: |s| &mut s.pc_info,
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
        glyph: '\u{E782}',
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
];

pub struct DockPage {
    monitors: Vec<(MonitorRects, bool)>,
    at_sign_in: bool,
    /// Windows' time zones, once a clock is to be added.
    zones: Vec<Zone>,
    adding: bool,
    search: TextBox,
    /// The formats of colors are shown to choose from.
    formats: bool,
}

fn switch(s: &Settings, i: usize) -> Row {
    let w = &SWITCHES[i];
    let on = *(w.flag)(&mut s.clone());
    Row::new(w.glyph, w.title, w.sub).switched(on, SWITCH + i)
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
            monitors: monitor::all(),
            at_sign_in: crow_win32::startup::user_run(RUN_NAME).is_some(),
            zones: Vec::new(),
            adding: false,
            search: TextBox::default(),
            formats: false,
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

    /// The color picker's own settings, which it reads each time.
    fn change_colors(f: impl FnOnce(&mut Colors)) -> Note {
        let mut c = Colors::load();
        f(&mut c);
        let r = c.save();
        r.err()
            .map(|e| (format!("Couldn't save the settings: {e}"), true))
    }

    /// Adds or removes this user's sign-in entry, which runs the dock's supervisor
    /// (`crowshell.exe --supervise`, next to this app).
    fn toggle_sign_in(&mut self) -> Note {
        let want = !self.at_sign_in;
        let dock = std::env::current_exe()
            .ok()
            .and_then(|p| Some(p.parent()?.join("crowshell.exe")))
            .filter(|p| p.is_file());
        let r = match (want, dock) {
            (true, Some(d)) => crow_win32::startup::set_user_run(
                RUN_NAME,
                Some(&format!("\"{}\" --supervise", d.display())),
            ),
            (true, None) => return Some(("crowshell.exe is not next to Settings.".into(), true)),
            (false, _) => crow_win32::startup::set_user_run(RUN_NAME, None),
        };
        self.at_sign_in = crow_win32::startup::user_run(RUN_NAME).is_some();
        Some(match r {
            Ok(()) if self.at_sign_in => ("CrowShell will start when you sign in.".into(), false),
            Ok(()) => ("CrowShell will no longer start at sign-in.".into(), false),
            Err(e) => (
                format!("Couldn't change the sign-in entry: {}", e.message()),
                true,
            ),
        })
    }

    fn displays(&self) -> Vec<(DockDisplay, String)> {
        let mut v = vec![
            (DockDisplay::Primary, "Primary".to_string()),
            (DockDisplay::Largest, "Largest".to_string()),
        ];
        // A choice only where there is one.
        if self.monitors.len() > 1 {
            v.extend(self.monitors.iter().enumerate().map(|(i, (m, _))| {
                let size = format!("{}×{}", m.monitor.width(), m.monitor.height());
                (DockDisplay::Index(i), size)
            }));
        }
        v
    }

    fn clocks(&self, s: &Settings) -> Vec<Row> {
        let mut rows = vec![switch(s, SECONDS), switch(s, WEEKS)];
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
    fn refresh(&mut self) {
        self.monitors = monitor::all();
        self.at_sign_in = crow_win32::startup::user_run(RUN_NAME).is_some();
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
        let sign_in = Row::new(
            '\u{E7B5}',
            "Start CrowShell when I sign in",
            "And again if it crashes. Only your account",
        )
        .switched(self.at_sign_in, SIGN_IN);

        vec![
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
            Group::new(
                "Apps",
                vec![
                    switch(&s, LABELS),
                    Row::new(
                        '\u{E8F4}',
                        "Windows of an app share a button",
                        "Off with titles, it is as Windows XP did it",
                    )
                    .with(combines.collect()),
                    switch(&s, PREVIEWS),
                    switch(&s, PEEK),
                    switch(&s, TOOLTIPS),
                ],
            ),
            Group::new(
                "Beside them",
                vec![switch(&s, PC_INFO), switch(&s, SHOW_DESKTOP)],
            ),
            Group::new("Clock", self.clocks(&s)),
            Group::new(
                "Start",
                vec![
                    switch(&s, CLASSIC),
                    switch(&s, WIN_KEY),
                    switch(&s, RUN_BOX),
                ],
            ),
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
            Group::new(
                "CrowShell",
                vec![sign_in, switch(&s, TASKBAR), switch(&s, NO_EXPLORER)],
            ),
        ]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        // The dock and other pages save settings too.
        let mut s = Settings::load();
        match id {
            SIGN_IN => return self.toggle_sign_in(),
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

    fn typed(&mut self, c: char) -> Option<Note> {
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
        if self.adding {
            self.search.paste(text);
        }
    }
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
