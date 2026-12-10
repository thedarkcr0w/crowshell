//! Settings pages made of rows and buttons ([`crate::page::ListPage`]): Night light,
//! Aero-glass, Printers and Account.

use crow_config::{GlassEffect, NightSchedule, Settings};
use crow_win32::Win;
use crow_win32::account;
use crow_win32::printers::{self, Dialog, Printer};

use crate::page::{Button, Group, Note, Row, Source, button};

fn open(target: &str) -> Note {
    crow_win32::shell::open(target)
        .err()
        .map(|e| (format!("Can't open it: {}", e.message()), true))
}

// --- Night light ----------------------------------------------------------------------------

/// The dock does the tinting; this changes its settings.
pub struct Night;

const ON: usize = 1;
const OFF: usize = 2;
const NEVER: usize = 3;
const WINDOWS_NIGHT: usize = 4;
/// The choices of warmth, in percent: ids from [`WARMTH_ID`].
const WARMTH: [(&str, u8); 4] = [
    ("Slight", 25),
    ("Medium", 50),
    ("Warm", 75),
    ("Warmest", 100),
];
const WARMTH_ID: usize = 10;
/// The choices of hours (minutes after midnight): ids from [`HOURS_ID`].
const HOURS: [(&str, (u16, u16)); 3] = [
    ("8 PM to 6 AM", (20 * 60, 6 * 60)),
    ("9 PM to 7 AM", (21 * 60, 7 * 60)),
    ("11 PM to 8 AM", (23 * 60, 8 * 60)),
];
const HOURS_ID: usize = 20;

/// "9:30 PM" in the 24-hour form the settings file uses: "21:30".
fn hour(m: u16) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

impl Source for Night {
    fn groups(&mut self) -> Vec<Group> {
        let s = Settings::load();
        let on = |label: &str, on: bool, id: usize| Button {
            label: label.into(),
            on,
            id,
        };
        let mut hours = vec![on("Never", s.night_schedule.is_none(), NEVER)];
        hours.extend(
            HOURS.iter().enumerate().map(|(i, (l, h))| {
                on(l, s.night_schedule == Some(NightSchedule(*h)), HOURS_ID + i)
            }),
        );
        let when = match s.night_schedule {
            Some(NightSchedule((from, to))) => {
                format!("Turns on at {} and off at {}", hour(from), hour(to))
            }
            None => "Stays as you leave it".into(),
        };
        let hdr = crow_win32::display::hdr_at_positions()
            .iter()
            .any(|(_, h)| h.enabled);
        let mut rows = vec![
            Row {
                glyph: '\u{E706}',
                title: "Night light".into(),
                sub: "Warmer colors, easier on the eyes in the evening".into(),
                buttons: vec![on("On", s.night_on, ON), on("Off", !s.night_on, OFF)],
            },
            Row {
                glyph: '\u{E793}',
                title: "Warmth".into(),
                sub: "How far the colors move toward orange".into(),
                buttons: WARMTH
                    .iter()
                    .enumerate()
                    .map(|(i, (l, p))| on(l, s.night_warmth == *p, WARMTH_ID + i))
                    .collect(),
            },
            Row {
                glyph: '\u{E823}',
                title: "Every evening".into(),
                sub: when,
                buttons: hours,
            },
        ];
        if hdr {
            rows.push(Row {
                glyph: '\u{E7F4}',
                title: "A display is in HDR".into(),
                sub: "Night light here does not reach HDR displays; Windows' own does".into(),
                buttons: vec![button("Windows' Night light", WINDOWS_NIGHT)],
            });
        }
        vec![Group {
            title: String::new(),
            rows,
        }]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        if id == WINDOWS_NIGHT {
            return open("ms-settings:nightlight");
        }
        let mut s = Settings::load();
        match id {
            ON | OFF => s.night_on = id == ON,
            NEVER => s.night_schedule = None,
            _ if id >= HOURS_ID => {
                s.night_schedule = HOURS.get(id - HOURS_ID).map(|h| NightSchedule(h.1));
            }
            _ => {
                if let Some((_, p)) = WARMTH.get(id.wrapping_sub(WARMTH_ID)) {
                    s.night_warmth = *p;
                    s.night_on = true; // so the choice can be seen
                }
            }
        }
        if let Err(e) = s.save() {
            return Some((format!("Can't save: {e}"), true));
        }
        crate::tell_dock();
        match crow_win32::Hwnd::find_by_class(crate::DOCK_CLASS) {
            Some(_) => None,
            None => Some(("Night light works while the dock runs.".into(), false)),
        }
    }
}

// --- Aero-glass -----------------------------------------------------------------------------

/// See-through windows, dock and panels.
pub struct AeroGlass;

const EFFECTS: [(&str, GlassEffect, &str); 3] = [
    ("Clear", GlassEffect::Clear, "You see straight through"),
    (
        "Blurry",
        GlassEffect::Blurry,
        "What is behind is blurred, as in Windows 7",
    ),
    (
        "Frosted",
        GlassEffect::Frosted,
        "Blurred behind milky, grainy glass",
    ),
];
const TINTS: [(&str, u8); 5] = [
    ("Lightest", 15),
    ("Light", 32),
    ("Medium", 50),
    ("Dark", 68),
    ("Darkest", 85),
];
const TINT_ID: usize = 20;

impl Source for AeroGlass {
    fn groups(&mut self) -> Vec<Group> {
        let s = Settings::load();
        let on = |label: &str, on: bool, id: usize| Button {
            label: label.into(),
            on,
            id,
        };
        let effect = EFFECTS
            .iter()
            .find(|e| e.1 == s.glass_effect)
            .map_or("", |e| e.2);
        let saver = s.aero_glass && crow_win32::power::status().saver;
        let row = |glyph, title: &str, sub: &str, buttons| Row {
            glyph,
            title: title.into(),
            sub: sub.into(),
            buttons,
        };
        let about = if saver {
            "Paused while battery saver is on"
        } else {
            "See-through dock, panels, menus and windows"
        };
        let effects = EFFECTS
            .iter()
            .enumerate()
            .map(|(i, e)| on(e.0, s.aero_glass && e.1 == s.glass_effect, WARMTH_ID + i));
        let tints = TINTS
            .iter()
            .enumerate()
            .map(|(i, t)| on(t.0, s.aero_glass && t.1 == s.glass_tint, TINT_ID + i));
        let switch = vec![on("On", s.aero_glass, ON), on("Off", !s.aero_glass, OFF)];
        vec![Group {
            title: String::new(),
            rows: vec![
                row('\u{E81E}', "Aero-glass", about, switch),
                row('\u{E790}', "Effect", effect, effects.collect()),
                row(
                    '\u{E7B3}',
                    "Tint",
                    "Darker is easier to read",
                    tints.collect(),
                ),
            ],
        }]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        let mut s = Settings::load();
        match id {
            ON | OFF => s.aero_glass = id == ON,
            _ if id >= TINT_ID => {
                if let Some(t) = TINTS.get(id - TINT_ID) {
                    s.glass_tint = t.1;
                    s.aero_glass = true; // so the choice can be seen
                }
            }
            _ => {
                if let Some(e) = EFFECTS.get(id.wrapping_sub(WARMTH_ID)) {
                    s.glass_effect = e.1;
                    s.aero_glass = true;
                }
            }
        }
        if let Err(e) = s.save() {
            return Some((format!("Can't save: {e}"), true));
        }
        crate::tell_dock();
        None
    }
}

// --- Printers -------------------------------------------------------------------------------

#[derive(Default)]
pub struct Printers {
    list: Vec<Printer>,
}

const ADD: usize = 1;
const SERVICES: usize = 2;
/// Printer `i`'s buttons: `PRINTER_ID + 10 * i` plus one of these.
const PRINTER_ID: usize = 100;
const DEFAULT: usize = 0;
const QUEUE: usize = 1;
const TEST: usize = 2;
const PROPERTIES: usize = 3;

impl Source for Printers {
    fn groups(&mut self) -> Vec<Group> {
        let mut rows = Vec::new();
        self.list = match printers::list() {
            Ok(l) => l,
            Err(_) => {
                rows.push(Row {
                    glyph: '\u{E7BA}',
                    title: "Windows' print service is off".into(),
                    sub: "Start \u{201C}Print Spooler\u{201D} in Services to see and add printers"
                        .into(),
                    buttons: vec![button("Open Services", SERVICES)],
                });
                Vec::new()
            }
        };
        for (i, p) in self.list.iter().enumerate() {
            let id = PRINTER_ID + 10 * i;
            let mut sub = match (p.trouble, p.jobs) {
                (Some(t), _) => t.to_string(),
                (None, 0) => "Ready".into(),
                (None, 1) => "1 document waiting".into(),
                (None, n) => format!("{n} documents waiting"),
            };
            if p.default {
                sub.insert_str(0, "Default \u{B7} ");
            }
            sub.push_str(&format!(" \u{B7} {}", p.driver));
            let mut buttons = Vec::new();
            if !p.default {
                buttons.push(button("Make default", id + DEFAULT));
            }
            buttons.push(button("Queue", id + QUEUE));
            buttons.push(button("Test page", id + TEST));
            buttons.push(button("Properties", id + PROPERTIES));
            rows.push(Row {
                glyph: '\u{E749}',
                title: p.name.clone(),
                sub,
                buttons,
            });
        }
        rows.push(Row {
            glyph: '\u{E710}',
            title: "Add a printer or scanner".into(),
            sub: "Windows looks for devices nearby and on the network".into(),
            buttons: vec![button("Add", ADD)],
        });
        vec![Group {
            title: String::new(),
            rows,
        }]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        match id {
            ADD => return open("ms-settings:printers"),
            SERVICES => return open("services.msc"),
            _ => {}
        }
        let (i, what) = (id.checked_sub(PRINTER_ID)? / 10, id % 10);
        let p = self.list.get(i)?;
        let r = match what {
            DEFAULT => printers::set_default(&p.name),
            QUEUE => printers::open(&p.name, Dialog::Queue),
            TEST => printers::open(&p.name, Dialog::TestPage),
            _ => printers::open(&p.name, Dialog::Properties),
        };
        r.err()
            .map(|e| (format!("{}: {}", p.name, e.message()), true))
    }
}

// --- Account --------------------------------------------------------------------------------

pub struct Account;

const ACCOUNT_LINKS: [(char, &str, &str, &str); 4] = [
    (
        '\u{E8D7}',
        "Sign-in options",
        "Password, PIN, Windows Hello",
        "ms-settings:signinoptions",
    ),
    (
        '\u{E77B}',
        "Your info",
        "Picture, Microsoft account",
        "ms-settings:yourinfo",
    ),
    (
        '\u{E716}',
        "Other users",
        "Add people, change what they may do",
        "ms-settings:otherusers",
    ),
    (
        '\u{E715}',
        "Email & accounts",
        "Accounts apps sign in with",
        "ms-settings:emailandaccounts",
    ),
];
const LOCK: usize = 1;
const LINK_ID: usize = 10;

impl Source for Account {
    fn groups(&mut self) -> Vec<Group> {
        let kind = |a: &account::Account| {
            let role = if a.admin { "Administrator" } else { "Standard" };
            match &a.online {
                Some(o) if !o.is_empty() => format!("{role} \u{B7} Microsoft account {o}"),
                _ => format!("{role} \u{B7} Local account"),
            }
        };
        let row = |a: &account::Account, buttons| Row {
            glyph: '\u{E77B}',
            title: if a.full_name.is_empty() {
                a.name.clone()
            } else {
                a.full_name.clone()
            },
            sub: kind(a),
            buttons,
        };
        let all = account::list();
        let mut groups = Vec::new();
        if let Some((me, others)) = all.split_first() {
            groups.push(Group {
                title: "Signed in".into(),
                rows: vec![row(me, vec![button("Lock", LOCK)])],
            });
            if !others.is_empty() {
                groups.push(Group {
                    title: "Also on this PC".into(),
                    rows: others.iter().map(|a| row(a, Vec::new())).collect(),
                });
            }
        }
        groups.push(Group {
            title: "In Windows Settings".into(),
            rows: ACCOUNT_LINKS
                .iter()
                .enumerate()
                .map(|(i, (glyph, title, sub, _))| Row {
                    glyph: *glyph,
                    title: (*title).into(),
                    sub: (*sub).into(),
                    buttons: vec![button("Open", LINK_ID + i)],
                })
                .collect(),
        });
        groups
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        if id == LOCK {
            return crow_win32::session::lock()
                .err()
                .map(|e| (format!("Can't lock: {}", e.message()), true));
        }
        open(ACCOUNT_LINKS.get(id.checked_sub(LINK_ID)?)?.3)
    }
}
