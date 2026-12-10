//! What the keys of an MCHOSE keyboard can do, in words, and where the keys are.

/// What a key does: three bytes, which are a kind and two that go with it.
///
/// - `10 modifiers usage`: a key or a combination; the modifiers as in a HID keyboard report
///   (Ctrl 1, Shift 2, Alt 4, Windows 8, and 16 times that on the right), the usage of the HID
///   usage tables.
/// - `20 button 0`, `21 0 01/FF`: the mouse's buttons and wheel.
/// - `30 low high`: a usage of the consumer page (media keys).
/// - `F0 what 0`: the keyboard's own. `F0 FF n`: layer n while it is held.
/// - `70 n how`: macro n. `90` to `95`: see [`super::settings::Special`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Action(pub u8, pub u8, pub u8);

/// The key does nothing.
pub const NOTHING: Action = Action(0x10, 0, 0);

/// HID usages of keyboard keys (HID Usage Tables 1.5, page 7) and what is on them.
const USAGES: &[(u8, &str)] = &[
    (0x29, "Esc"),
    (0x3A, "F1"),
    (0x3B, "F2"),
    (0x3C, "F3"),
    (0x3D, "F4"),
    (0x3E, "F5"),
    (0x3F, "F6"),
    (0x40, "F7"),
    (0x41, "F8"),
    (0x42, "F9"),
    (0x43, "F10"),
    (0x44, "F11"),
    (0x45, "F12"),
    (0x35, "`"),
    (0x1E, "1"),
    (0x1F, "2"),
    (0x20, "3"),
    (0x21, "4"),
    (0x22, "5"),
    (0x23, "6"),
    (0x24, "7"),
    (0x25, "8"),
    (0x26, "9"),
    (0x27, "0"),
    (0x2D, "-"),
    (0x2E, "="),
    (0x2A, "Backspace"),
    (0x2B, "Tab"),
    (0x14, "Q"),
    (0x1A, "W"),
    (0x08, "E"),
    (0x15, "R"),
    (0x17, "T"),
    (0x1C, "Y"),
    (0x18, "U"),
    (0x0C, "I"),
    (0x12, "O"),
    (0x13, "P"),
    (0x2F, "["),
    (0x30, "]"),
    (0x31, "\\"),
    (0x39, "Caps Lock"),
    (0x04, "A"),
    (0x16, "S"),
    (0x07, "D"),
    (0x09, "F"),
    (0x0A, "G"),
    (0x0B, "H"),
    (0x0D, "J"),
    (0x0E, "K"),
    (0x0F, "L"),
    (0x33, ";"),
    (0x34, "'"),
    (0x28, "Enter"),
    (0x1D, "Z"),
    (0x1B, "X"),
    (0x06, "C"),
    (0x19, "V"),
    (0x05, "B"),
    (0x11, "N"),
    (0x10, "M"),
    (0x36, ","),
    (0x37, "."),
    (0x38, "/"),
    (0x2C, "Space"),
    (0x65, "Menu"),
    (0x46, "Print Screen"),
    (0x47, "Scroll Lock"),
    (0x48, "Pause"),
    (0x49, "Insert"),
    (0x4A, "Home"),
    (0x4B, "Page Up"),
    (0x4C, "Delete"),
    (0x4D, "End"),
    (0x4E, "Page Down"),
    (0x52, "Up"),
    (0x51, "Down"),
    (0x50, "Left"),
    (0x4F, "Right"),
    (0x53, "Num Lock"),
    (0x62, "Num 0"),
    (0x59, "Num 1"),
    (0x5A, "Num 2"),
    (0x5B, "Num 3"),
    (0x5C, "Num 4"),
    (0x5D, "Num 5"),
    (0x5E, "Num 6"),
    (0x5F, "Num 7"),
    (0x60, "Num 8"),
    (0x61, "Num 9"),
    (0x63, "Num ."),
    (0x54, "Num /"),
    (0x55, "Num *"),
    (0x56, "Num -"),
    (0x57, "Num +"),
    (0x58, "Num Enter"),
    (0x64, "\\ (ISO)"),
    (0x68, "F13"),
    (0x69, "F14"),
    (0x6A, "F15"),
    (0x6B, "F16"),
    (0x6C, "F17"),
    (0x6D, "F18"),
    (0x6E, "F19"),
    (0x6F, "F20"),
    (0x70, "F21"),
    (0x71, "F22"),
    (0x72, "F23"),
    (0x73, "F24"),
];

/// The bits of the modifiers. "Ctrl" alone is the left one.
const MODIFIERS: [(u8, &str); 8] = [
    (0x01, "Ctrl"),
    (0x02, "Shift"),
    (0x04, "Alt"),
    (0x08, "Windows"),
    (0x10, "Right Ctrl"),
    (0x20, "Right Shift"),
    (0x40, "Right Alt"),
    (0x80, "Right Windows"),
];

const MOUSE: &[(Action, &str)] = &[
    (Action(0x20, 0x01, 0), "Left click"),
    (Action(0x20, 0x02, 0), "Right click"),
    (Action(0x20, 0x04, 0), "Middle click"),
    (Action(0x20, 0x08, 0), "Mouse back"),
    (Action(0x20, 0x10, 0), "Mouse forward"),
    (Action(0x21, 0, 0x01), "Scroll up"),
    (Action(0x21, 0, 0xFF), "Scroll down"),
];

const MEDIA: &[(Action, &str)] = &[
    (Action(0x30, 0xCD, 0), "Play or pause"),
    (Action(0x30, 0xB5, 0), "Next song"),
    (Action(0x30, 0xB6, 0), "Previous song"),
    (Action(0x30, 0xB7, 0), "Stop playing"),
    (Action(0x30, 0xE9, 0), "Volume up"),
    (Action(0x30, 0xEA, 0), "Volume down"),
    (Action(0x30, 0xE2, 0), "Mute"),
    (Action(0x30, 0x6F, 0), "Brighter display"),
    (Action(0x30, 0x70, 0), "Darker display"),
    (Action(0x30, 0x92, 0x01), "Calculator"),
    (Action(0x30, 0x8A, 0x01), "Mail"),
    (Action(0x30, 0x94, 0x01), "My files"),
    (Action(0x30, 0x23, 0x02), "Browser"),
    (Action(0x30, 0x21, 0x02), "Search the web"),
    (Action(0x30, 0x24, 0x02), "Browser back"),
    (Action(0x30, 0x25, 0x02), "Browser forward"),
    (Action(0x30, 0x27, 0x02), "Browser refresh"),
];

const OWN: &[(Action, &str)] = &[
    (NOTHING, "Nothing"),
    (Action(0xF0, 0xFA, 0), "Next profile"),
    (Action(0xF0, 0x02, 0), "Windows key lock"),
    (Action(0xF0, 0x3F, 0), "Next light effect"),
    (Action(0xF0, 0x2F, 0), "Light effect forward"),
    (Action(0xF0, 0x2E, 0), "Light effect back"),
    (Action(0xF0, 0x32, 0), "Brighter lights"),
    (Action(0xF0, 0x33, 0), "Darker lights"),
    (Action(0xF0, 0x34, 0), "Light brightness"),
    (Action(0xF0, 0x36, 0), "Faster lights"),
    (Action(0xF0, 0x37, 0), "Slower lights"),
    (Action(0xF0, 0x38, 0), "Light speed"),
    (Action(0xF0, 0x3C, 0), "Light color back"),
    (Action(0xF0, 0x3D, 0), "Light color forward"),
    (Action(0xF0, 0x35, 0), "Lights on or off"),
    (Action(0xF0, 0xA0, 0), "Logo effect"),
    (Action(0xF0, 0x15, 0), "Brighter logo"),
    (Action(0xF0, 0x16, 0), "Darker logo"),
    (Action(0xF0, 0x17, 0), "Slower logo"),
    (Action(0xF0, 0x18, 0), "Faster logo"),
    (Action(0xF0, 0x1A, 0), "Logo color"),
    (Action(0xF0, 0x1C, 0), "Logo on or off"),
    (Action(0xF0, 0x1E, 0), "Show the desktop"),
    (Action(0xF0, 0x45, 0), "Show the desktop"),
    (Action(0xF0, 0x04, 0), "For Windows"),
    (Action(0xF0, 0x05, 0), "For a Mac"),
    (Action(0xF0, 0x3E, 0), "Light color"),
    // Known, but not offered: one press too many undoes all settings.
    (Action(0xF0, 0x08, 0), "Factory settings"),
];

/// Actions that only mean something on the keyboard they were found on, or undo everything.
const NOT_OFFERED: &[Action] = &[
    Action(0xF0, 0x08, 0),
    Action(0xF0, 0x3E, 0),
    Action(0xF0, 0x45, 0),
];

fn found(list: &'static [(Action, &'static str)], a: Action) -> Option<&'static str> {
    list.iter().find(|(x, _)| *x == a).map(|(_, n)| *n)
}

fn usage_name(u: u8) -> Option<&'static str> {
    USAGES.iter().find(|(x, _)| *x == u).map(|(_, n)| *n)
}

impl Action {
    pub const fn key(usage: u8) -> Self {
        Self(0x10, 0, usage)
    }

    pub fn of(b: &[u8]) -> Self {
        Self(b[0], b[1], b[2])
    }

    pub fn bytes(self) -> [u8; 3] {
        [self.0, self.1, self.2]
    }

    /// What it does, in words.
    pub fn name(self) -> String {
        match self {
            NOTHING | Action(0, 0, 0) => return "Nothing".into(),
            Action(0xF0, 0xFF, _) => return "Fn".into(),
            Action(0x70, n, _) => return format!("Macro {}", u32::from(n) + 1),
            Action(0x90, ..) => return "Dynamic key".into(),
            Action(0x91, ..) => return "Toggle".into(),
            Action(0x92, ..) => return "Tap or hold".into(),
            Action(0x93, ..) => return "Rappy snappy".into(),
            Action(0x94, ..) => return "Snap tap".into(),
            Action(0x10, mods, usage) => {
                let mut names: Vec<&str> = MODIFIERS
                    .iter()
                    .filter(|(bit, _)| mods & bit != 0)
                    .map(|(_, n)| *n)
                    .collect();
                match usage {
                    0 => {}
                    u => match usage_name(u) {
                        Some(n) => names.push(n),
                        None => return format!("Key {u:02X}"),
                    },
                }
                return names.join("+");
            }
            _ => {}
        }
        [MOUSE, MEDIA, OWN]
            .into_iter()
            .find_map(|l| found(l, self))
            .map_or_else(
                || format!("{:02X} {:02X} {:02X}", self.0, self.1, self.2),
                str::to_string,
            )
    }

    /// What is written on a drawn key: short.
    pub fn short(self) -> String {
        let n = self.name();
        let s = match n.as_str() {
            "Nothing" => "\u{2014}",
            "Backspace" => "Back",
            "Caps Lock" => "Caps",
            "Print Screen" => "PrtSc",
            "Scroll Lock" => "ScrLk",
            "Insert" => "Ins",
            "Page Up" => "PgUp",
            "Page Down" => "PgDn",
            "Delete" => "Del",
            "Up" => "\u{2191}",
            "Down" => "\u{2193}",
            "Left" => "\u{2190}",
            "Right" => "\u{2192}",
            "Windows" | "Right Windows" => "Win",
            "Right Ctrl" => "Ctrl",
            "Right Shift" => "Shift",
            "Right Alt" => "Alt",
            "Play or pause" => "Play",
            "Next song" => "Next",
            "Previous song" => "Prev",
            "Volume up" => "Vol+",
            "Volume down" => "Vol\u{2212}",
            "Brighter display" => "Disp+",
            "Darker display" => "Disp\u{2212}",
            "Calculator" => "Calc",
            "Next profile" => "Profile",
            "Windows key lock" => "WinLk",
            "Show the desktop" => "Desk",
            "Left click" => "LMB",
            "Right click" => "RMB",
            "Middle click" => "MMB",
            "Rappy snappy" => "Rappy",
            "Snap tap" => "Snap",
            "Dynamic key" => "Dyn.",
            "Tap or hold" => "Tap/Hold",
            "Factory settings" => "Reset",
            "For Windows" => "PC",
            "For a Mac" => "Mac",
            _ => match self {
                Action(0xF0, 0x2E..=0x3F, _) => "Light",
                Action(0xF0, 0x15..=0x1C | 0xA0, _) => "Logo",
                _ => return n,
            },
        };
        s.to_string()
    }

    /// Finds what was typed: "a", "volume up", "ctrl+shift+esc".
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim().to_lowercase();
        if let Some((_, a)) = all().find(|(n, _)| n.to_lowercase() == t) {
            return Some(a);
        }
        // A combination: modifiers, then one key.
        let mut mods = 0;
        let mut usage = 0;
        for part in t.split('+').map(str::trim) {
            let part = match part {
                "win" | "super" => "windows",
                "control" => "ctrl",
                "escape" => "esc",
                "del" => "delete",
                "ins" => "insert",
                "pgup" => "page up",
                "pgdn" => "page down",
                "altgr" => "right alt",
                p => p,
            };
            if let Some((bit, _)) = MODIFIERS.iter().find(|(_, n)| n.to_lowercase() == part) {
                mods |= bit;
            } else if usage == 0 {
                usage = USAGES.iter().find(|(_, n)| n.to_lowercase() == part)?.0;
            } else {
                return None;
            }
        }
        (mods != 0 || usage != 0).then_some(Self(0x10, mods, usage))
    }

    /// Whether it presses a key that can be let go again: what toggles, pairs and dynamic keys
    /// can be made of.
    pub fn plain(self) -> bool {
        matches!(self.0, 0x10 | 0x20) && self != NOTHING
    }
}

/// Everything a key can be made to do, by its name.
pub fn all() -> impl Iterator<Item = (String, Action)> {
    let keys = USAGES.iter().map(|(u, n)| (n.to_string(), Action::key(*u)));
    let mods = MODIFIERS
        .iter()
        .map(|(b, n)| (n.to_string(), Action(0x10, *b, 0)));
    let rest = [OWN, MEDIA, MOUSE]
        .into_iter()
        .flatten()
        .filter(|(a, _)| !NOT_OFFERED.contains(a))
        .map(|(a, n)| (n.to_string(), *a));
    keys.chain(mods).chain(rest)
}

/// Groups of actions to choose from.
pub fn groups() -> Vec<(&'static str, Vec<Action>)> {
    let only = |l: &[(Action, &str)]| {
        l.iter()
            .map(|(a, _)| *a)
            .filter(|a| !NOT_OFFERED.contains(a))
            .collect::<Vec<_>>()
    };
    let mut keys: Vec<Action> = USAGES.iter().map(|(u, _)| Action::key(*u)).collect();
    keys.extend(MODIFIERS.iter().map(|(b, _)| Action(0x10, *b, 0)));
    let (pad, keys): (Vec<_>, Vec<_>) = keys
        .into_iter()
        .partition(|a| matches!(a.2, 0x53..=0x63 | 0x64 | 0x68..=0x73));
    vec![
        ("Keys", keys),
        ("Number pad, F13\u{2013}F24", pad),
        ("Media", only(MEDIA)),
        ("Mouse", only(MOUSE)),
        ("Keyboard", only(OWN)),
    ]
}

/// A key as it is drawn: where, in widths of a normal key, and what it did when it left the
/// factory, which is how it is found among the keyboard's keys.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub factory: Action,
    /// One of the small buttons above the keys, which have no magnets.
    pub button: bool,
}

/// How wide and high the keys of [`tenkeyless`] lie together.
pub const SIZE: (f32, f32) = (18.25, 7.25);

/// The 87 keys of the usual American tenkeyless keyboard, and three buttons above them.
pub fn tenkeyless() -> Vec<Place> {
    const F: Action = Action(0xF0, 0xFF, 1);
    const fn m(bits: u8) -> Action {
        Action(0x10, bits, 0)
    }
    let mut v = Vec::new();
    let mut row = |mut x: f32, y: f32, keys: &[(f32, Action)]| {
        for (w, factory) in keys {
            v.push(Place {
                x,
                y,
                w: *w,
                h: 1.0,
                factory: *factory,
                button: false,
            });
            x += w;
        }
    };
    let run = |usages: &[u8]| -> Vec<(f32, Action)> {
        usages.iter().map(|u| (1.0, Action::key(*u))).collect()
    };
    let wide = |w: f32, usage: u8| (w, Action::key(usage));
    let top = 1.0;
    row(0.0, top, &run(&[0x29]));
    row(2.0, top, &run(&[0x3A, 0x3B, 0x3C, 0x3D]));
    row(6.5, top, &run(&[0x3E, 0x3F, 0x40, 0x41]));
    row(11.0, top, &run(&[0x42, 0x43, 0x44, 0x45]));
    row(15.25, top, &run(&[0x46, 0x47, 0x48]));
    let y = top + 1.25;
    let mut keys = run(&[
        0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E,
    ]);
    keys.push(wide(2.0, 0x2A));
    row(0.0, y, &keys);
    row(15.25, y, &run(&[0x49, 0x4A, 0x4B]));
    let mut keys = vec![wide(1.5, 0x2B)];
    keys.extend(run(&[
        0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30,
    ]));
    keys.push(wide(1.5, 0x31));
    row(0.0, y + 1.0, &keys);
    row(15.25, y + 1.0, &run(&[0x4C, 0x4D, 0x4E]));
    let mut keys = vec![wide(1.75, 0x39)];
    keys.extend(run(&[
        0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34,
    ]));
    keys.push(wide(2.25, 0x28));
    row(0.0, y + 2.0, &keys);
    let mut keys = vec![(2.25, m(0x02))];
    keys.extend(run(&[
        0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38,
    ]));
    keys.push((2.75, m(0x20)));
    row(0.0, y + 3.0, &keys);
    row(16.25, y + 3.0, &run(&[0x52]));
    let keys = [
        (1.25, m(0x01)),
        (1.25, m(0x08)),
        (1.25, m(0x04)),
        (6.25, Action::key(0x2C)),
        (1.25, m(0x40)),
        (1.25, F),
        (1.25, Action::key(0x65)),
        (1.25, m(0x10)),
    ];
    row(0.0, y + 4.0, &keys);
    row(15.25, y + 4.0, &run(&[0x50, 0x51, 0x4F]));
    for (i, what) in [0x1E, 0xFA, 0x34].into_iter().enumerate() {
        v.push(Place {
            x: 12.25 + i as f32,
            y: 0.0,
            w: 1.0,
            h: 0.75,
            factory: Action(0xF0, what, 0),
            button: true,
        });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_keys_do() {
        assert_eq!(Action(0x10, 0, 0x29).name(), "Esc");
        assert_eq!(Action(0x10, 0x20, 0).name(), "Right Shift");
        assert_eq!(Action(0x10, 3, 0x29).name(), "Ctrl+Shift+Esc");
        assert_eq!(Action(0x30, 0xE9, 0).name(), "Volume up");
        assert_eq!(Action(0xF0, 0xFF, 1).name(), "Fn");
        assert_eq!(Action(0x10, 0, 0).name(), "Nothing");
        assert_eq!(Action(0xF0, 0x77, 0).name(), "F0 77 00");
        assert_eq!(Action(0x10, 0, 0x2A).short(), "Back");
    }

    #[test]
    fn finds_what_was_typed() {
        assert_eq!(Action::parse("a"), Some(Action::key(4)));
        assert_eq!(Action::parse("+"), None);
        assert_eq!(Action::parse("ctrl+C"), Some(Action(0x10, 1, 6)));
        assert_eq!(
            Action::parse("Win + shift + s"),
            Some(Action(0x10, 10, 0x16))
        );
        assert_eq!(Action::parse("volume up"), Some(Action(0x30, 0xE9, 0)));
        assert_eq!(Action::parse("shift"), Some(Action(0x10, 2, 0)));
        assert_eq!(Action::parse("a+b"), None);
        assert_eq!(Action::parse("bogus"), None);
        // Nothing that undoes everything.
        assert_eq!(Action::parse("factory settings"), None);
        // Every offer has a name of its own that finds it again.
        for (name, a) in all() {
            assert_eq!(a.name(), name);
            assert_eq!(Action::parse(&name), Some(a), "{name}");
        }
    }

    #[test]
    fn the_keyboard_has_87_keys() {
        let keys = tenkeyless();
        assert_eq!(keys.iter().filter(|k| !k.button).count(), 87);
        for (i, a) in keys.iter().enumerate() {
            assert!(a.x + a.w <= SIZE.0 && a.y + a.h <= SIZE.1, "{a:?}");
            for b in &keys[i + 1..] {
                let apart =
                    a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(apart && a.factory != b.factory, "{a:?} {b:?}");
            }
        }
    }
}
