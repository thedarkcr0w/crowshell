//! Settings > Accessibility: text size (of apps, and of title bars, menus, message boxes and
//! tooltips: Windows 10's "Change only the text size"), contrast themes, color filters, the
//! text cursor and
//! the focus border, CrowShell's magnifier and on-screen keyboard, Narrator, signs for
//! sounds, Sticky, Filter, Toggle and Mouse Keys with all their options and shortcuts (the
//! "press Shift five times" box players turn off), and what Print Screen does
//! (`crow_win32::access`, `crow_config::magnifier`).

use crow_config::Settings;
use crow_config::magnifier::{Filter as Colors, Magnifier};
use crow_win32::access::{
    self, CONTRAST, Filter, Flash, Keys, MouseSpeed, Part, PartText, Prefs, bit,
};
use crow_win32::magnify::{self, Command};
use crow_win32::ownpage::{self, Own};
use crow_win32::{Win, elevated};

use crate::owned::{self, Switch as OwnSwitch, switch};
use crate::page::{Button, Group, Note, Row, Source, Worker, button, choice, spot};

/// Percent.
const SIZES: [(u32, &str); 7] = [
    (100, "100%"),
    (110, "110%"),
    (125, "125%"),
    (150, "150%"),
    (175, "175%"),
    (200, "200%"),
    (225, "225%"),
];
/// Pixels.
const THICK: [(u32, &str); 6] = [
    (1, "1"),
    (2, "2"),
    (3, "3"),
    (5, "5"),
    (10, "10"),
    (20, "20"),
];
/// Milliseconds.
const BLINK: [(Option<u32>, &str); 4] = [
    (None, "Doesn't"),
    (Some(900), "Slowly"),
    (Some(530), "Normal"),
    (Some(250), "Fast"),
];
/// Seconds.
const TIMES: [(u32, &str); 6] = [
    (5, "5 s"),
    (7, "7 s"),
    (15, "15 s"),
    (30, "30 s"),
    (60, "1 min"),
    (300, "5 min"),
];
const FLASHES: [(Flash, &str); 4] = [
    (Flash::Nothing, "Nothing"),
    (Flash::TitleBar, "Title bar"),
    (Flash::Window, "Window"),
    (Flash::Screen, "Screen"),
];
const STRENGTHS: [(u32, &str); 4] = [(25, "25%"), (50, "50%"), (75, "75%"), (100, "100%")];
/// Milliseconds.
const WAITS: [(u32, &str); 6] = [
    (0, "At once"),
    (300, "0.3 s"),
    (500, "0.5 s"),
    (700, "0.7 s"),
    (1000, "1 s"),
    (2000, "2 s"),
];
const BOUNCES: [(u32, &str); 5] = [
    (0, "Never"),
    (500, "0.5 s"),
    (700, "0.7 s"),
    (1000, "1 s"),
    (2000, "2 s"),
];
const DELAYS: [(u32, &str); 5] = [
    (0, "Never"),
    (300, "0.3 s"),
    (700, "0.7 s"),
    (1000, "1 s"),
    (2000, "2 s"),
];
const RATES: [(u32, &str); 4] = [(300, "0.3 s"), (500, "0.5 s"), (1000, "1 s"), (2000, "2 s")];
/// Pixels a second.
const SPEEDS: [(u32, &str); 4] = [
    (40, "Slow"),
    (80, "Normal"),
    (160, "Fast"),
    (360, "Fastest"),
];
const RISES: [(u32, &str); 4] = [(1000, "1 s"), (2000, "2 s"), (3000, "3 s"), (5000, "5 s")];

/// What is one thing, on or off.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Switch {
    Colors,
    Animations,
    Backgrounds,
    Underline,
    Narrator,
    ShowSounds,
    Descriptions,
    PrintScreen,
    ShotCard,
    Hover,
    Indicator,
}

const ALL: [Switch; 11] = [
    Switch::Colors,
    Switch::Animations,
    Switch::Backgrounds,
    Switch::Underline,
    Switch::Narrator,
    Switch::ShowSounds,
    Switch::Descriptions,
    Switch::PrintScreen,
    Switch::ShotCard,
    Switch::Hover,
    Switch::Indicator,
];

/// Narrator's name in Ease of Access.
const NARRATOR: &str = "Narrator";
/// The text cursor indicator's.
const INDICATOR: &str = "cursorindicator";

const NARRATOR_SWITCHES: [OwnSwitch; 7] = [
    switch(
        ownpage::NARRATOR_KEYS,
        '\u{E765}',
        "Ctrl+Windows+Enter starts Narrator",
        "And stops it",
    ),
    switch(
        ownpage::NARRATOR_LETTERS,
        '\u{E8D2}',
        "Say letters as you type",
        "Also numbers and signs",
    ),
    switch(
        ownpage::NARRATOR_WORDS,
        '\u{E8D2}',
        "Say words as you type",
        "",
    ),
    switch(
        ownpage::NARRATOR_HINTS,
        '\u{E82F}',
        "Say how things are used",
        "Buttons, lists and so on",
    ),
    switch(
        ownpage::NARRATOR_QUIETER,
        '\u{E767}',
        "Other apps are quieter while it speaks",
        "",
    ),
    switch(
        ownpage::NARRATOR_FRAME,
        '\u{E739}',
        "A frame around what it reads",
        "Narrator's cursor",
    ),
    switch(
        ownpage::NARRATOR_MOUSE,
        '\u{E962}',
        "It follows the mouse",
        "And reads what is under the pointer",
    ),
];
/// How fast it speaks, and how much it says.
const NARRATOR_SPEEDS: [(u32, &str); 4] =
    [(5, "Slowly"), (10, "Normal"), (14, "Fast"), (18, "Faster")];
const NARRATOR_MUCH: [(u32, &str); 5] = [
    (1, "Text only"),
    (2, "Less"),
    (3, "Normal"),
    (4, "More"),
    (5, "All"),
];

/// The colors of captions: the numbers of `ClosedCaptionColor`.
/// <https://learn.microsoft.com/en-us/uwp/api/windows.media.closedcaptioning.closedcaptioncolor>
const CAPTION_COLORS: [(u32, (u8, u8, u8)); 8] = [
    (1, (255, 255, 255)),
    (2, (0, 0, 0)),
    (3, (255, 0, 0)),
    (4, (0, 255, 0)),
    (5, (0, 0, 255)),
    (6, (255, 255, 0)),
    (7, (255, 0, 255)),
    (8, (0, 255, 255)),
];
type Look = (Own, char, &'static str, &'static [(u32, &'static str)]);

/// The other looks of captions, with the numbers of the enumerations there.
const CAPTION_LOOKS: [Look; 5] = [
    (
        ownpage::CAPTION_SIZE,
        '\u{E8E9}',
        "Size",
        &[
            (0, "The film's"),
            (1, "50%"),
            (2, "100%"),
            (3, "150%"),
            (4, "200%"),
        ],
    ),
    (
        ownpage::CAPTION_STYLE,
        '\u{E8D2}',
        "Letters",
        &[
            (0, "The film's"),
            (2, "Serifs"),
            (4, "Plain"),
            (3, "Typewriter"),
            (5, "Casual"),
            (6, "Script"),
        ],
    ),
    (
        ownpage::CAPTION_EDGE,
        '\u{E739}',
        "Edges",
        &[
            (0, "The film's"),
            (1, "None"),
            (2, "Raised"),
            (4, "Outline"),
            (5, "Shadow"),
        ],
    ),
    (
        ownpage::CAPTION_CLEAR,
        '\u{E793}',
        "How solid the letters are",
        &[(0, "The film's"), (1, "Solid"), (2, "75%"), (3, "25%")],
    ),
    (
        ownpage::CAPTION_BACK_CLEAR,
        '\u{E793}',
        "How solid what is behind them is",
        &[
            (0, "The film's"),
            (1, "Solid"),
            (2, "75%"),
            (3, "25%"),
            (4, "Not at all"),
        ],
    ),
];

const HELPERS: [Keys; 4] = [Keys::Sticky, Keys::Filter, Keys::Toggle, Keys::Mouse];

fn helper_title(k: Keys) -> (char, &'static str, &'static str) {
    match k {
        Keys::Sticky => (
            '\u{E765}',
            "Sticky keys",
            "Press Shift, Ctrl, Alt or the Windows key one at a time for shortcuts",
        ),
        Keys::Filter => (
            '\u{E765}',
            "Filter keys",
            "Ignore brief or repeated keystrokes",
        ),
        Keys::Toggle => (
            '\u{E765}',
            "Toggle keys",
            "A tone when Caps Lock, Num Lock or Scroll Lock is pressed",
        ),
        Keys::Mouse => (
            '\u{E962}',
            "Mouse keys",
            "The number pad moves the pointer; 5 clicks",
        ),
    }
}

/// The options of a helper that are on or off.
fn options(k: Keys) -> &'static [(u32, &'static str, &'static str)] {
    const ASK: (u32, &str, &str) = (
        bit::ASK,
        "Ask first",
        "The shortcut asks before it turns it on",
    );
    const SOUND: (u32, &str, &str) = (
        bit::SOUND,
        "Sound of the shortcut",
        "When it turns it on or off",
    );
    match k {
        Keys::Sticky => &[
            (
                bit::SHORTCUT,
                "Shortcut",
                "Pressing Shift five times (the box that pops up in games)",
            ),
            ASK,
            SOUND,
            (
                bit::CLICK,
                "Sound of the keys",
                "When Shift, Ctrl, Alt or the Windows key is pressed",
            ),
            (bit::LOCK, "Lock", "Pressing one twice locks it"),
            (
                bit::TWO_KEYS_OFF,
                "Two keys end it",
                "Pressing one together with another key turns it off",
            ),
        ],
        Keys::Filter => &[
            (
                bit::SHORTCUT,
                "Shortcut",
                "Holding the right Shift key for eight seconds",
            ),
            ASK,
            SOUND,
            (bit::CLICK, "Sound of the keys", "When a key is pressed"),
        ],
        Keys::Toggle => &[
            (
                bit::SHORTCUT,
                "Shortcut",
                "Holding Num Lock for five seconds",
            ),
            ASK,
            SOUND,
        ],
        Keys::Mouse => &[
            (
                bit::SHORTCUT,
                "Shortcut",
                "Left Alt, left Shift and Num Lock together",
            ),
            ASK,
            SOUND,
            (
                bit::NUM_LOCK,
                "While Num Lock is on",
                "Off: while it is off",
            ),
            (
                bit::MODIFIERS,
                "Ctrl and Shift",
                "Ctrl makes the pointer faster, Shift slower",
            ),
        ],
    }
}

const POINTERS: usize = 1;
const VOICES: usize = 2;
const NARRATE: usize = 3;
const MAGNIFIER: usize = 4;
const KEYBOARD: usize = 5;
const CHARACTERS: usize = 6;
const LIVE_CAPTIONS: usize = 7;
const VOICE_ACCESS: usize = 8;

const SIZE: usize = 10;
const THEME: usize = 20;
const KIND: usize = 30;
const STRENGTH: usize = 40;
const CARET: usize = 50;
const BLINKS: usize = 60;
const FOCUS: usize = 70;
const TIME: usize = 80;
const FLASH: usize = 90;
const WAIT: usize = 100;
const BOUNCE: usize = 110;
const DELAY: usize = 120;
const RATE: usize = 130;
const SPEED: usize = 140;
const RISE: usize = 150;
const OPTIONS: usize = 160;
const SWITCH: usize = 200;
/// Twenty for each helper: its own switch, then its options.
const FLAG: usize = 300;
const EACH: usize = 20;
/// Narrator's switches, then its choices.
const READER: usize = 1000;
const READER_SPEED: usize = 1020;
const READER_MUCH: usize = 1030;
/// Captions' colors, ten for each, then twenty for each other look.
const COLOR: usize = 1100;
const LOOK: usize = 1200;
/// Part `i`'s smaller is `PART + 10 * i`, its bigger `+ 1`, bold `+ 2`.
const PART: usize = 2000;
/// All parts as Windows has them.
const PARTS_USUAL: usize = 2100;

/// The parts of windows whose text has a size of its own, and what they are called here.
const PARTS: [(Part, char, &str); 6] = [
    (Part::TitleBars, '\u{E737}', "Title bars"),
    (Part::Menus, '\u{E700}', "Menus"),
    (Part::MessageBoxes, '\u{E8BD}', "Message boxes"),
    (Part::PaletteTitles, '\u{E737}', "Small title bars"),
    (Part::Icons, '\u{E8A9}', "Icons' names"),
    (Part::Tooltips, '\u{E946}', "Tooltips"),
];

/// "9 points, bold". (Pure; unit tested.)
fn part_size(t: Option<PartText>) -> String {
    match t {
        None => "Windows doesn't say".into(),
        Some(t) if t.bold => format!("{} points, bold", t.points),
        Some(t) => format!("{} points", t.points),
    }
}

/// What a click on part `i`'s buttons (`b`: 0 smaller, 1 bigger, 2 bold) makes of its text;
/// `None`: nothing changes. (Pure; unit tested.)
fn part_change(now: PartText, b: usize) -> Option<PartText> {
    let (lo, hi) = access::POINTS;
    let next = match b {
        0 => PartText {
            points: now.points.saturating_sub(1).clamp(lo, hi),
            ..now
        },
        1 => PartText {
            points: (now.points + 1).clamp(lo, hi),
            ..now
        },
        2 => PartText {
            bold: !now.bold,
            ..now
        },
        _ => return None,
    };
    (next != now).then_some(next)
}

pub struct AccessPage {
    prefs: Prefs,
    contrast: Option<(bool, Option<usize>)>,
    /// The helper whose options are shown.
    open: Option<Keys>,
    /// Turns contrast themes on and off.
    worker: Worker<Result<(), String>>,
}

fn choices<T: PartialEq>(all: &[(T, &str)], now: Option<&T>, id: usize) -> Vec<Button> {
    all.iter()
        .enumerate()
        .map(|(i, (v, label))| choice(*label, now == Some(v), id + i))
        .collect()
}

/// The choice nearest to a value Windows has, which may be any.
fn nearest(all: &[(u32, &str)], now: Option<u32>) -> Option<u32> {
    let now = now?;
    all.iter().map(|a| a.0).min_by_key(|v| v.abs_diff(now))
}

fn seconds(ms: u32) -> String {
    let s = f64::from(ms) / 1000.0;
    format!("{s} s")
}

impl AccessPage {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            prefs: access::read(),
            contrast: access::contrast(),
            open: None,
            worker: Worker::new(win),
        }
    }

    fn state(&self, s: Switch) -> Option<bool> {
        match s {
            Switch::Colors => Some(Magnifier::load().filter_on),
            Switch::Animations => self.prefs.animations,
            Switch::Backgrounds => self.prefs.backgrounds,
            Switch::Underline => self.prefs.underline_keys,
            Switch::Narrator => Some(access::starts_at_sign_in(NARRATOR)),
            Switch::ShowSounds => self.prefs.show_sounds,
            Switch::Descriptions => self.prefs.audio_description,
            Switch::PrintScreen => Some(Settings::load().print_screen),
            Switch::ShotCard => Some(Settings::load().shot_card),
            Switch::Hover => self.prefs.hover_activates,
            Switch::Indicator => Some(access::starts_at_sign_in(INDICATOR)),
        }
    }

    fn flip(&self, s: Switch) -> Option<Note> {
        let on = !self.state(s)?;
        let r = match s {
            Switch::Colors => {
                return Some(change_colors(|m| m.filter_on = on));
            }
            Switch::PrintScreen | Switch::ShotCard => {
                let card = s == Switch::ShotCard;
                let mut s = Settings::load();
                if card {
                    s.shot_card = on;
                } else {
                    s.print_screen = on;
                }
                let saved = s.save();
                crate::tell_dock();
                return Some(saved.err().map(|e| (format!("Can't save: {e}"), true)));
            }
            Switch::Animations => access::set_animations(on),
            Switch::Backgrounds => access::set_backgrounds(on),
            Switch::Underline => access::set_underline_keys(on),
            Switch::Narrator => access::set_starts_at_sign_in(NARRATOR, on),
            Switch::ShowSounds => access::set_show_sounds(on),
            Switch::Descriptions => access::set_audio_description(on),
            Switch::Hover => access::set_hover_activates(on),
            Switch::Indicator => access::set_starts_at_sign_in(INDICATOR, on),
        };
        Some(said(r))
    }

    fn switch(&self, s: Switch, glyph: char, title: &str, sub: &str) -> Row {
        let id = SWITCH + ALL.iter().position(|a| *a == s).unwrap_or_default();
        match self.state(s) {
            Some(on) => Row::new(glyph, title, sub).switched(on, id),
            None => Row::new(glyph, title, "Windows doesn't say whether it is on"),
        }
    }

    // --- The groups ---

    fn seeing(&self) -> Group {
        let p = &self.prefs;
        let size = access::text_scale();
        let mut rows = vec![
            Row::new(
                '\u{E8E9}',
                "Text size",
                "Apps follow it when they start again",
            )
            .with(choices(&SIZES, Some(&size), SIZE)),
        ];
        let themes = Row::new(
            '\u{E793}',
            "Contrast theme",
            match self.worker.busy() {
                true => "Windows is changing it\u{2026}",
                false => "Few colors, easy to tell apart",
            },
        );
        rows.push(match self.contrast {
            Some((on, which)) => {
                let mut b = vec![choice("Off", !on, THEME)];
                b.extend(
                    CONTRAST
                        .iter()
                        .enumerate()
                        .map(|(i, (name, _))| choice(*name, on && which == Some(i), THEME + 1 + i)),
                );
                themes.with(b)
            }
            None => Row::new(
                '\u{E793}',
                "Contrast theme",
                "Windows doesn't say whether one is on",
            ),
        });
        rows.push(self.switch(
            Switch::Colors,
            '\u{E790}',
            "Color filter",
            "For the whole screen; Win+Ctrl+C or Ctrl+Alt+Shift+C turns it off",
        ));
        let m = Magnifier::load();
        if m.filter_on {
            rows.extend(
                Colors::ALL
                    .iter()
                    .enumerate()
                    .map(|(i, (f, _, name))| Row::pick(*name, *f == m.filter, KIND + i)),
            );
            if m.filter.graded() {
                rows.push(
                    Row::new('\u{E790}', "Strength", "Of the color filter").with(choices(
                        &STRENGTHS,
                        Some(&m.strength),
                        STRENGTH,
                    )),
                );
            }
        }
        rows.push(
            Row::new(
                '\u{E8AC}',
                "Text cursor",
                "How thick it is, in pixels, where Windows draws it",
            )
            .with(choices(&THICK, p.caret_width.as_ref(), CARET)),
        );
        let blink = access::caret_blink().map(|ms| match ms {
            0..=390 => 250,
            391..=700 => 530,
            _ => 900,
        });
        rows.push(
            Row::new('\u{E8AC}', "The text cursor blinks", "").with(choices(
                &BLINK,
                Some(&blink),
                BLINKS,
            )),
        );
        rows.push(self.switch(
            Switch::Indicator,
            '\u{E8AC}',
            "A mark at the text cursor",
            "Windows' colored one, from the next sign-in on",
        ));
        rows.push(
            Row::new(
                '\u{E739}',
                "Focus border",
                "Around what has the keyboard, in pixels",
            )
            .with(choices(&THICK, p.focus_width.as_ref(), FOCUS)),
        );
        rows.push(self.switch(
            Switch::Animations,
            '\u{E768}',
            "Animation effects",
            "Windows and controls animate as they open, close and change",
        ));
        rows.push(self.switch(
            Switch::Backgrounds,
            '\u{E91B}',
            "Pictures behind text",
            "Off: windows leave out the ones that make text hard to read",
        ));
        rows.push(
            Row::new(
                '\u{E823}',
                "A notification stays for",
                "CrowShell's banners and Windows'",
            )
            .with(choices(&TIMES, p.message_seconds.as_ref(), TIME)),
        );
        rows.push(
            Row::new(
                '\u{E962}',
                "Mouse pointer",
                "Larger or inverted ones, and where it is",
            )
            .with(vec![button("Open", POINTERS)]),
        );
        Group::new("Seeing", rows)
    }

    /// The text of other programs' title bars, menus, message boxes and the like.
    fn parts(&self) -> Group {
        let mut rows: Vec<Row> = PARTS
            .iter()
            .enumerate()
            .map(|(i, (part, glyph, title))| {
                let now = access::part_text(*part);
                let row = Row::new(*glyph, *title, part_size(now));
                let Some(now) = now else { return row };
                let (lo, hi) = access::POINTS;
                let mut b = Vec::new();
                if now.points > lo {
                    b.push(button("Smaller", PART + 10 * i));
                }
                if now.points < hi {
                    b.push(button("Bigger", PART + 10 * i + 1));
                }
                b.push(choice("Bold", now.bold, PART + 10 * i + 2));
                row.with(b)
            })
            .collect();
        rows.push(
            Row::new(
                '\u{E777}',
                "As Windows has them",
                "9 points, not bold, everywhere",
            )
            .with(vec![button("Put back", PARTS_USUAL)]),
        );
        Group::new("Text of title bars and menus", rows)
            .about("In other programs' windows; open ones follow when they draw again.")
    }

    fn helpers(&self) -> Group {
        let now = if magnify::running() {
            "It is on; Windows and Esc end it"
        } else {
            "A larger screen or a lens; Windows and + anywhere"
        };
        let tool = |glyph, title, sub, label, id| {
            Row::new(glyph, title, sub).with(vec![button(label, id)])
        };
        Group::new(
            "Helpers",
            vec![
                tool('\u{E71E}', "Magnifier", now, "Open", MAGNIFIER),
                tool(
                    '\u{E765}',
                    "On-screen keyboard",
                    "Typed on with the mouse or a finger",
                    "Open",
                    KEYBOARD,
                ),
                tool(
                    '\u{E8C1}',
                    "Character map",
                    "Every character of every font",
                    "Open",
                    CHARACTERS,
                ),
                tool(
                    '\u{E7F3}',
                    "Narrator",
                    "Reads out what is on the screen; Ctrl+Windows+Enter stops it",
                    "Start",
                    NARRATE,
                ),
                self.switch(
                    Switch::Narrator,
                    '\u{E7F3}',
                    "Narrator from the start",
                    "When you sign in, and on the sign-in screen",
                ),
                tool(
                    '\u{E7F0}',
                    "Live captions",
                    "Writes what is spoken, in any app. Windows' own; it may fetch a language",
                    "Start",
                    LIVE_CAPTIONS,
                ),
                tool(
                    '\u{E720}',
                    "Voice access",
                    "Use the PC by speaking. Windows' own; it may fetch a language",
                    "Start",
                    VOICE_ACCESS,
                ),
                tool(
                    '\u{E720}',
                    "Voices",
                    "Who reads, and how fast",
                    "Open",
                    VOICES,
                ),
            ],
        )
    }

    fn hearing(&self) -> Group {
        let flash = access::flash();
        let rows = vec![
            Row::new(
                '\u{E7E7}',
                "Flash instead of a sound",
                "What flashes when Windows warns with a sound",
            )
            .with(choices(&FLASHES, flash.as_ref(), FLASH)),
            self.switch(
                Switch::ShowSounds,
                '\u{E7F0}',
                "Sounds in writing",
                "Programs that can, show what they say with a sound only",
            ),
            self.switch(
                Switch::Descriptions,
                '\u{E8B2}',
                "Descriptions in films",
                "A voice says what is seen, where a film has it",
            ),
        ];
        Group::new("Hearing", rows).about(
            "Mono sound is set in Windows' own Settings only: Windows has no way for other \
             programs.",
        )
    }

    fn captions(&self) -> Group {
        let colors = |own: Own, id: usize| {
            let now = own.get();
            let mut v = vec![choice("The film's", now == 0, id)];
            v.extend(
                CAPTION_COLORS
                    .iter()
                    .enumerate()
                    .map(|(i, (n, (r, g, b)))| {
                        spot(
                            crow_render::Color::rgba(*r, *g, *b, 1.0),
                            now == *n,
                            id + 1 + i,
                        )
                    }),
            );
            v
        };
        let mut rows = vec![
            Row::new('\u{E790}', "Color", "Of the letters")
                .with(colors(ownpage::CAPTION_COLOR, COLOR)),
            Row::new('\u{E790}', "Behind them", "The color of the box")
                .with(colors(ownpage::CAPTION_BACK, COLOR + 10)),
        ];
        for (i, (own, glyph, title, all)) in CAPTION_LOOKS.iter().enumerate() {
            let buttons = choices(all, Some(&own.get()), LOOK + i * EACH);
            rows.push(Row::new(*glyph, *title, "").with(buttons));
        }
        Group::new("Captions in films", rows)
            .about("In Windows' apps and those that go by it, from the next film on.")
    }

    fn reader(&self) -> Group {
        let speed = nearest(&NARRATOR_SPEEDS, Some(ownpage::NARRATOR_SPEED.get()));
        let much = ownpage::NARRATOR_SAYS.get();
        let mut rows = vec![
            Row::new('\u{E7F3}', "It speaks", "").with(choices(
                &NARRATOR_SPEEDS,
                speed.as_ref(),
                READER_SPEED,
            )),
            Row::new('\u{E7F3}', "It says", "Of what is on the screen").with(choices(
                &NARRATOR_MUCH,
                Some(&much),
                READER_MUCH,
            )),
        ];
        rows.extend(owned::rows(&NARRATOR_SWITCHES, READER));
        Group::new("Narrator", rows).about("It looks at these when it starts.")
    }

    /// A helper, and its options when they are open.
    fn helper(&self, k: Keys) -> Vec<Row> {
        let n = HELPERS.iter().position(|h| *h == k).unwrap_or_default();
        let (glyph, title, sub) = helper_title(k);
        let Some(flags) = access::flags(k) else {
            return vec![Row::new(
                glyph,
                title,
                "Windows doesn't say whether it is on",
            )];
        };
        let id = FLAG + n * EACH;
        let open = self.open == Some(k);
        let more = if open { "Fewer options" } else { "Options" };
        let mut rows = vec![
            Row::new(glyph, title, sub)
                .with(vec![button(more, OPTIONS + n)])
                .switched(flags & bit::ON != 0, id),
        ];
        // The box that pops up in games, always in sight.
        for (i, (b, name, sub)) in options(k).iter().enumerate() {
            let shortcut = k == Keys::Sticky && *b == bit::SHORTCUT;
            if open || shortcut {
                let name = if shortcut {
                    "Sticky keys shortcut"
                } else {
                    *name
                };
                let row = Row::new('\u{E712}', name, *sub);
                rows.push(row.switched(flags & b != 0, id + 1 + i));
            }
        }
        if open {
            rows.extend(self.helper_choices(k));
        }
        rows
    }

    fn helper_choices(&self, k: Keys) -> Vec<Row> {
        let row = |title, sub: &str, b| Row::new('\u{E712}', title, sub).with(b);
        match k {
            Keys::Filter => {
                let Some(f) = access::filter() else {
                    return Vec::new();
                };
                let wait = nearest(&WAITS, Some(f.wait));
                let bounce = nearest(&BOUNCES, Some(f.bounce));
                let delay = nearest(&DELAYS, Some(if f.repeat == 0 { 0 } else { f.delay }));
                let rate = nearest(&RATES, Some(f.repeat));
                let mut rows = vec![
                    row(
                        "A key counts after",
                        "It has to be held this long",
                        choices(&WAITS, wait.as_ref(), WAIT),
                    ),
                    row(
                        "The same key again",
                        "Ignored within this time, where keys count at once",
                        choices(&BOUNCES, bounce.as_ref(), BOUNCE),
                    ),
                    row(
                        "A held key repeats after",
                        "",
                        choices(&DELAYS, delay.as_ref(), DELAY),
                    ),
                ];
                if f.repeat > 0 {
                    rows.push(row(
                        "And again every",
                        &format!("Now {}", seconds(f.repeat)),
                        choices(&RATES, rate.as_ref(), RATE),
                    ));
                }
                rows
            }
            Keys::Mouse => {
                let m = access::mouse_speed();
                let top = nearest(&SPEEDS, m.map(|m| m.top));
                let rise = nearest(&RISES, m.map(|m| m.rise));
                vec![
                    row(
                        "Speed",
                        "Of the pointer, at most",
                        choices(&SPEEDS, top.as_ref(), SPEED),
                    ),
                    row(
                        "Up to speed in",
                        "While a key is held",
                        choices(&RISES, rise.as_ref(), RISE),
                    ),
                ]
            }
            Keys::Sticky | Keys::Toggle => Vec::new(),
        }
    }

    fn keyboard(&self) -> Group {
        let mut rows: Vec<Row> = [Keys::Sticky, Keys::Filter, Keys::Toggle]
            .into_iter()
            .flat_map(|k| self.helper(k))
            .collect();
        rows.push(self.switch(
            Switch::Underline,
            '\u{E8DC}',
            "Always underline access keys",
            "Show the underlined letter of menu items and buttons without pressing Alt",
        ));
        rows.push(self.switch(
            Switch::PrintScreen,
            '\u{E722}',
            "Print Screen takes a screenshot",
            "Opens the screenshot tool. Off: Windows copies the whole screen",
        ));
        rows.push(self.switch(
            Switch::ShotCard,
            '\u{E70F}',
            "Show the screenshot afterwards",
            "A card in the corner: click it to crop it, draw and write on it",
        ));
        Group::new("Keyboard", rows)
    }

    fn mouse(&self) -> Group {
        let mut rows = self.helper(Keys::Mouse);
        rows.push(self.switch(
            Switch::Hover,
            '\u{E962}',
            "Point at a window to type in it",
            "It gets the keyboard without a click",
        ));
        Group::new("Mouse", rows)
    }

    /// Changes what Filter Keys do.
    fn change_filter(&self, f: impl FnOnce(&mut Filter)) -> Option<Note> {
        let mut now = access::filter()?;
        f(&mut now);
        Some(said(access::set_filter(now)))
    }

    fn change_speed(&self, f: impl FnOnce(&mut MouseSpeed)) -> Option<Note> {
        let mut now = access::mouse_speed()?;
        f(&mut now);
        Some(said(access::set_mouse_speed(now)))
    }

    fn pick(&mut self, id: usize) -> Option<Note> {
        /// Choice `id` of the ones that start at `base`.
        fn at<T: Copy>(all: &[(T, &str)], id: usize, base: usize) -> Option<T> {
            Some(all.get(id - base)?.0)
        }
        match id {
            SIZE..THEME => Some(said(access::set_text_scale(at(&SIZES, id, SIZE)?))),
            THEME..KIND => {
                let theme = (id - THEME).checked_sub(1);
                self.worker.then(move |r| {
                    let set = access::set_contrast(theme);
                    r.send(set.map_err(|e| e.message()));
                });
                Some(None)
            }
            KIND..STRENGTH => {
                let kind = Colors::ALL.get(id - KIND)?.0;
                Some(change_colors(|m| m.filter = kind))
            }
            STRENGTH..CARET => {
                let v = at(&STRENGTHS, id, STRENGTH)?;
                Some(change_colors(|m| m.strength = v))
            }
            CARET..BLINKS => Some(said(access::set_caret_width(at(&THICK, id, CARET)?))),
            BLINKS..FOCUS => Some(said(access::set_caret_blink(at(&BLINK, id, BLINKS)?))),
            FOCUS..TIME => Some(said(access::set_focus_width(at(&THICK, id, FOCUS)?))),
            TIME..FLASH => Some(said(access::set_message_seconds(at(&TIMES, id, TIME)?))),
            FLASH..WAIT => Some(said(access::set_flash(at(&FLASHES, id, FLASH)?))),
            WAIT..BOUNCE => {
                let v = at(&WAITS, id, WAIT)?;
                self.change_filter(|f| {
                    f.wait = v;
                    if v > 0 {
                        f.bounce = 0;
                    }
                })
            }
            BOUNCE..DELAY => {
                let v = at(&BOUNCES, id, BOUNCE)?;
                self.change_filter(|f| {
                    f.bounce = v;
                    if v > 0 {
                        f.wait = 0;
                    }
                })
            }
            DELAY..RATE => {
                let v = at(&DELAYS, id, DELAY)?;
                self.change_filter(|f| {
                    f.delay = v;
                    f.repeat = if v == 0 { 0 } else { f.repeat.max(300) };
                })
            }
            RATE..SPEED => {
                let v = at(&RATES, id, RATE)?;
                self.change_filter(|f| f.repeat = v)
            }
            SPEED..RISE => {
                let v = at(&SPEEDS, id, SPEED)?;
                self.change_speed(|m| m.top = v)
            }
            RISE..OPTIONS => {
                let v = at(&RISES, id, RISE)?;
                self.change_speed(|m| m.rise = v)
            }
            OPTIONS..SWITCH => {
                let k = *HELPERS.get(id - OPTIONS)?;
                self.open = if self.open == Some(k) { None } else { Some(k) };
                Some(None)
            }
            SWITCH..FLAG => self.flip(*ALL.get(id - SWITCH)?),
            PARTS_USUAL => {
                let usual = PartText {
                    points: access::USUAL_POINTS,
                    bold: false,
                };
                let r = PARTS
                    .iter()
                    .filter(|(p, _, _)| access::part_text(*p) != Some(usual))
                    .try_for_each(|(p, _, _)| access::set_part_text(*p, usual));
                Some(said(r))
            }
            PART..PARTS_USUAL => {
                let (part, _, _) = PARTS.get((id - PART) / 10)?;
                let to = part_change(access::part_text(*part)?, (id - PART) % 10)?;
                Some(said(access::set_part_text(*part, to)))
            }
            READER..READER_SPEED => owned::click(&NARRATOR_SWITCHES, id - READER),
            READER_SPEED..READER_MUCH => {
                let v = at(&NARRATOR_SPEEDS, id, READER_SPEED)?;
                Some(said(ownpage::NARRATOR_SPEED.set(v)))
            }
            READER_MUCH..COLOR => {
                let v = at(&NARRATOR_MUCH, id, READER_MUCH)?;
                Some(said(ownpage::NARRATOR_SAYS.set(v)))
            }
            COLOR..LOOK => {
                let own = match id {
                    _ if id < COLOR + 10 => ownpage::CAPTION_COLOR,
                    _ => ownpage::CAPTION_BACK,
                };
                let v = match (id - COLOR) % 10 {
                    0 => 0,
                    i => CAPTION_COLORS.get(i - 1)?.0,
                };
                Some(said(own.set(v)))
            }
            LOOK.. => {
                let (own, _, _, all) = CAPTION_LOOKS.get((id - LOOK) / EACH)?;
                Some(said(own.set(all.get((id - LOOK) % EACH)?.0)))
            }
            FLAG.. => {
                let (n, i) = ((id - FLAG) / EACH, (id - FLAG) % EACH);
                let k = *HELPERS.get(n)?;
                let b = match i {
                    0 => bit::ON,
                    i => options(k).get(i - 1)?.0,
                };
                let on = access::flags(k)? & b == 0;
                Some(said(access::set_flag(k, b, on)))
            }
            _ => None,
        }
    }
}

fn said(r: crow_win32::Result<()>) -> Note {
    r.err()
        .map(|e| (format!("It didn't work: {}", e.message()), true))
}

/// Changes the color filter, and tells what filters, which is started when it is to.
fn change_colors(f: impl FnOnce(&mut Magnifier)) -> Note {
    let mut m = Magnifier::load();
    f(&mut m);
    if let Err(e) = m.save() {
        return Some((format!("Can't save: {e}"), true));
    }
    if magnify::tell(Command::Reload) || !m.filter_on {
        return None;
    }
    crate::open_ours_with("crowshell-magnifier.exe", "--colors")
}

impl Source for AccessPage {
    fn refresh(&mut self) {
        self.prefs = access::read();
        self.contrast = access::contrast();
    }

    fn woke(&mut self) -> Note {
        let r = self.worker.take().pop();
        self.refresh();
        let e = r?.err()?;
        Some((format!("It didn't work: {e}"), true))
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        vec![
            self.seeing(),
            self.parts(),
            self.helpers(),
            self.hearing(),
            self.captions(),
            self.reader(),
            self.keyboard(),
            self.mouse(),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let note = match id {
            POINTERS => {
                crate::go(win, crate::SEC_POINTERS);
                None
            }
            VOICES => {
                crate::go(win, crate::SEC_SPEECH);
                None
            }
            NARRATE => {
                let exe = elevated::system32("narrator.exe");
                said(crow_win32::shell::run(&exe, ""))
            }
            MAGNIFIER => crate::open_ours("crowshell-magnifier.exe"),
            KEYBOARD => crate::open_ours("crowshell-osk.exe"),
            CHARACTERS => crate::open_ours("crowshell-charmap.exe"),
            LIVE_CAPTIONS => {
                let exe = elevated::system32("LiveCaptions.exe");
                said(crow_win32::shell::run(&exe, ""))
            }
            VOICE_ACCESS => {
                let exe = elevated::system32("VoiceAccess.exe");
                said(crow_win32::shell::run(&exe, ""))
            }
            id => self.pick(id).flatten(),
        };
        self.refresh();
        note
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_do_not_run_into_each_other() {
        assert!(SIZE + SIZES.len() <= THEME);
        assert!(THEME + 1 + CONTRAST.len() <= KIND);
        assert!(KIND + Colors::ALL.len() <= STRENGTH);
        assert!(SWITCH + ALL.len() <= FLAG);
        assert!(FLAG + HELPERS.len() * EACH <= READER);
        assert!(READER + NARRATOR_SWITCHES.len() <= READER_SPEED);
        assert!(CAPTION_COLORS.len() < 10);
        assert!(LOOK + CAPTION_LOOKS.len() * EACH <= PART);
        assert!(PART + 10 * PARTS.len() <= PARTS_USUAL);
        for k in HELPERS {
            assert!(options(k).len() < EACH);
            // Each option is listed once.
            let mut bits: Vec<u32> = options(k).iter().map(|o| o.0).collect();
            bits.sort();
            bits.dedup();
            assert_eq!(bits.len(), options(k).len());
            assert!(!bits.contains(&bit::ON));
        }
    }

    #[test]
    fn text_of_window_parts_changes_a_point_at_a_time() {
        let t = |points, bold| PartText { points, bold };
        assert_eq!(part_change(t(9, false), 0), Some(t(8, false)));
        assert_eq!(part_change(t(9, false), 1), Some(t(10, false)));
        assert_eq!(part_change(t(9, false), 2), Some(t(9, true)));
        assert_eq!(part_change(t(9, true), 2), Some(t(9, false)));
        assert_eq!(part_change(t(6, false), 0), None);
        assert_eq!(part_change(t(24, false), 1), None);
        assert_eq!(part_change(t(9, false), 3), None);
        // A size beyond Windows' own is brought back into it.
        assert_eq!(part_change(t(40, false), 0), Some(t(24, false)));
        assert_eq!(part_change(t(2, false), 0), Some(t(6, false)));
        assert_eq!(part_size(Some(t(9, true))), "9 points, bold");
        assert_eq!(part_size(Some(t(11, false))), "11 points");
        assert_eq!(part_size(None), "Windows doesn't say");
    }

    #[test]
    fn the_nearest_choice_is_marked() {
        assert_eq!(nearest(&SPEEDS, Some(90)), Some(80));
        assert_eq!(nearest(&WAITS, Some(1000)), Some(1000));
        assert_eq!(nearest(&WAITS, None), None);
        assert_eq!(seconds(500), "0.5 s");
        assert_eq!(seconds(2000), "2 s");
    }

    #[test]
    fn the_page_shows_without_a_window() {
        let mut p = AccessPage::new(None);
        for open in [None, Some(Keys::Filter), Some(Keys::Mouse)] {
            p.open = open;
            let groups = p.groups();
            assert_eq!(groups.len(), 8);
            assert!(groups.iter().all(|g| !g.rows.is_empty()));
        }
    }
}
