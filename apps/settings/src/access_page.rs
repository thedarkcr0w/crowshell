//! Settings > Accessibility: text size, Windows' magnifier, narrator and on-screen keyboard,
//! Sticky Keys, Filter Keys and Toggle Keys with their keyboard shortcuts (the "press Shift
//! five times" box players turn off), animation effects and always-underlined access keys
//! (`crow_win32::access`).

use crow_win32::access::{self, Helper, Keys, Prefs};
use crow_win32::{Win, elevated};

use crate::page::{Group, Note, Row, Source, button, choice};

/// Percent.
const SIZES: [u32; 6] = [100, 110, 125, 150, 175, 200];

#[derive(Clone, Copy)]
enum Switch {
    On(Keys),
    Shortcut(Keys),
    Animations,
    Underline,
}

/// The switches, with the first of those that are not about the keyboard.
const VISUAL: usize = 6;
const SWITCHES: [(Switch, char, &str, &str); 8] = [
    (
        Switch::On(Keys::Sticky),
        '\u{E765}',
        "Sticky keys",
        "Press Shift, Ctrl, Alt or the Windows key one at a time for shortcuts",
    ),
    (
        Switch::Shortcut(Keys::Sticky),
        '\u{E765}',
        "Sticky keys shortcut",
        "Pressing Shift five times turns Sticky keys on (the box that pops up in games)",
    ),
    (
        Switch::On(Keys::Filter),
        '\u{E765}',
        "Filter keys",
        "Ignore brief or repeated keystrokes",
    ),
    (
        Switch::Shortcut(Keys::Filter),
        '\u{E765}',
        "Filter keys shortcut",
        "Holding the right Shift key for eight seconds turns Filter keys on",
    ),
    (
        Switch::On(Keys::Toggle),
        '\u{E765}',
        "Toggle keys",
        "A tone when Caps Lock, Num Lock or Scroll Lock is pressed",
    ),
    (
        Switch::Shortcut(Keys::Toggle),
        '\u{E765}',
        "Toggle keys shortcut",
        "Holding Num Lock for five seconds turns Toggle keys on",
    ),
    (
        Switch::Animations,
        '\u{E768}',
        "Animation effects",
        "Windows and controls animate as they open, close and change",
    ),
    (
        Switch::Underline,
        '\u{E8DC}',
        "Always underline access keys",
        "Show the underlined letter of menu items and buttons without pressing Alt",
    ),
];

/// Windows' own helpers, which run by themselves.
const TOOLS: [(char, &str, &str, &str); 3] = [
    (
        '\u{E71E}',
        "Magnifier",
        "Makes part of the screen larger; Windows and Esc close it",
        "magnify.exe",
    ),
    (
        '\u{E7F3}',
        "Narrator",
        "Reads out what is on the screen; Ctrl+Windows+Enter stops it",
        "narrator.exe",
    ),
    (
        '\u{E765}',
        "On-screen keyboard",
        "Typed on with the mouse",
        "osk.exe",
    ),
];

const CURSORS: usize = 1;
const SIZE: usize = 10;
const TOOL: usize = 20;
const SWITCH: usize = 30;

pub struct AccessPage {
    prefs: Prefs,
}

impl AccessPage {
    pub fn new() -> Self {
        Self {
            prefs: access::read(),
        }
    }

    fn helper(&self, k: Keys) -> Option<Helper> {
        match k {
            Keys::Sticky => self.prefs.sticky,
            Keys::Filter => self.prefs.filter,
            Keys::Toggle => self.prefs.toggle,
        }
    }

    fn state(&self, s: Switch) -> Option<bool> {
        match s {
            Switch::On(k) => self.helper(k).map(|h| h.on),
            Switch::Shortcut(k) => self.helper(k).map(|h| h.shortcut),
            Switch::Animations => self.prefs.animations,
            Switch::Underline => self.prefs.underline_keys,
        }
    }

    fn flip(&self, s: Switch) -> Option<crow_win32::Result<()>> {
        let on = !self.state(s)?;
        Some(match s {
            Switch::On(k) => access::set_helper(
                k,
                Helper {
                    on,
                    ..self.helper(k)?
                },
            ),
            Switch::Shortcut(k) => access::set_helper(
                k,
                Helper {
                    shortcut: on,
                    ..self.helper(k)?
                },
            ),
            Switch::Animations => access::set_animations(on),
            Switch::Underline => access::set_underline_keys(on),
        })
    }
}

impl Source for AccessPage {
    fn refresh(&mut self) {
        self.prefs = access::read();
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut switches: Vec<Row> = SWITCHES
            .into_iter()
            .enumerate()
            .map(|(i, (s, glyph, title, sub))| {
                let row = Row::new(glyph, title, sub);
                match self.state(s) {
                    Some(on) => row.switched(on, SWITCH + i),
                    None => Row::new(glyph, title, "Windows doesn't say whether it is on"),
                }
            })
            .collect();
        let now = access::text_scale();
        let sizes = SIZES
            .iter()
            .enumerate()
            .map(|(i, p)| choice(format!("{p}%"), *p == now, SIZE + i))
            .collect();
        let mut seeing = vec![
            Row::new(
                '\u{E8E9}',
                "Text size",
                "Apps follow it when they start again",
            )
            .with(sizes),
        ];
        seeing.extend(switches.drain(VISUAL..));
        let pointer = Row::new(
            '\u{E962}',
            "Mouse pointer",
            "Larger or inverted ones, and where it is",
        );
        seeing.push(pointer.with(vec![button("Open", CURSORS)]));
        let tools = TOOLS
            .into_iter()
            .enumerate()
            .map(|(i, (glyph, title, sub, _))| {
                Row::new(glyph, title, sub).with(vec![button("Start", TOOL + i)])
            })
            .collect();
        vec![
            Group::new("Seeing", seeing),
            Group::new("Helpers", tools),
            Group::new("Keyboard", switches),
        ]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        let r = match id {
            CURSORS => crow_win32::shell::control_panel("main.cpl,,1"),
            id if id >= SWITCH => self.flip(SWITCHES.get(id - SWITCH)?.0)?,
            id if id >= TOOL => {
                let exe = elevated::system32(TOOLS.get(id - TOOL)?.3);
                crow_win32::shell::run(&exe, "")
            }
            id => access::set_text_scale(*SIZES.get(id.checked_sub(SIZE)?)?),
        };
        self.refresh();
        r.err()
            .map(|e| (format!("It didn't work: {}", e.message()), true))
    }
}
