//! Settings pages made of rows and buttons ([`crate::page::ListPage`]): Night light and
//! Aero-glass.

use crow_config::{GlassEffect, NightSchedule, Settings};
use crow_win32::Win;

use crate::page::{Group, Note, Row, Source, choice as on};

// --- Night light ----------------------------------------------------------------------------

/// The dock does the tinting; this changes its settings.
pub struct Night;

const ON: usize = 1;
const OFF: usize = 2;
const NEVER: usize = 3;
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

        let mut hours = vec![on("Never", s.night_schedule.is_none(), NEVER)];
        hours.extend(HOURS.iter().enumerate().map(|(i, (l, h))| {
            on(
                *l,
                s.night_schedule == Some(NightSchedule(*h)),
                HOURS_ID + i,
            )
        }));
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
            Row::new(
                '\u{E706}',
                "Night light",
                "Warmer colors, easier on the eyes in the evening",
            )
            .with(vec![on("On", s.night_on, ON), on("Off", !s.night_on, OFF)]),
            Row::new(
                '\u{E793}',
                "Warmth",
                "How far the colors move toward orange",
            )
            .with(
                WARMTH
                    .iter()
                    .enumerate()
                    .map(|(i, (l, p))| on(*l, s.night_warmth == *p, WARMTH_ID + i))
                    .collect(),
            ),
            Row::new('\u{E823}', "Every evening", when).with(hours),
        ];
        if hdr {
            rows.push(Row::new(
                '\u{E7F4}',
                "A display is in HDR",
                "Night light does not reach displays in HDR; turn HDR off on the Display page",
            ));
        }
        vec![Group::new("", rows)]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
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

        let effect = EFFECTS
            .iter()
            .find(|e| e.1 == s.glass_effect)
            .map_or("", |e| e.2);
        let saver = s.aero_glass && crow_win32::power::status().saver;
        let row =
            |glyph, title: &str, sub: &str, buttons| Row::new(glyph, title, sub).with(buttons);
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
        vec![Group::new(
            "",
            vec![
                row('\u{E81E}', "Aero-glass", about, switch),
                row('\u{E790}', "Effect", effect, effects.collect()),
                row(
                    '\u{E7B3}',
                    "Tint",
                    "Darker is easier to read",
                    tints.collect(),
                ),
            ],
        )]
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
