//! Settings > Typing & clipboard: what Windows corrects and suggests, Num Lock, the keys that
//! change the keyboard, the touch keyboard, and what is remembered of what was copied.

use std::path::PathBuf;

use crow_config::Settings;
use crow_win32::inputprefs;
use crow_win32::ownpage::{self, ChangeKeys, Own};
use crow_win32::{Hwnd, Win, msg};

use crate::page::{Armed, Group, Note, Row, Source, button, choice};

const WORDS: usize = 1;
const NUM_LOCK: usize = 2;
const PER_WINDOW: usize = 3;
const KEYBOARDS: usize = 4;
const HISTORY: usize = 5;
const FORGET: usize = 6;
const SPEECH: usize = 7;
const CHARACTERS: usize = 8;
const KEYS: usize = 10;
const MOST: usize = 20;
const SWITCH: usize = 100;

/// How many copies are remembered.
const MANY: [u32; 4] = [15, 30, 60, 120];

/// What Windows keeps as a switch, and how it reads.
struct Switch {
    own: Own,
    glyph: char,
    title: &'static str,
    sub: &'static str,
}

const fn switch(own: Own, glyph: char, title: &'static str, sub: &'static str) -> Switch {
    Switch {
        own,
        glyph,
        title,
        sub,
    }
}

const TYPING: [Switch; 5] = [
    switch(
        ownpage::SPELLING,
        '\u{F87B}',
        "Underline misspelled words",
        "In apps that use Windows' spelling",
    ),
    switch(
        ownpage::KEYBOARD_CORRECT,
        '\u{E8D2}',
        "Correct misspelled words",
        "While you type on the keyboard",
    ),
    switch(
        ownpage::SUGGEST,
        '\u{E8F2}',
        "Suggest words",
        "Above the text while you type on the keyboard",
    ),
    switch(
        ownpage::MANY_LANGUAGES,
        '\u{F2B7}',
        "Suggest in several languages",
        "The ones you type in",
    ),
    switch(
        ownpage::TYPING_COUNTS,
        '\u{E9D9}',
        "Count what was corrected and suggested",
        "Windows' typing insights; only on this PC",
    ),
];

const TOUCH: [Switch; 7] = [
    switch(
        ownpage::TOUCH_BY_ITSELF,
        '\u{E765}',
        "Show it when you touch text",
        "While no keyboard is connected",
    ),
    switch(
        ownpage::AUTOCORRECT,
        '\u{E8D2}',
        "Correct misspelled words",
        "On the touch keyboard",
    ),
    switch(ownpage::TOUCH_SUGGEST, '\u{E8F2}', "Suggest words", ""),
    switch(
        ownpage::TOUCH_SPACE,
        '\u{E75D}',
        "A space after a suggestion",
        "When one is chosen",
    ),
    switch(
        ownpage::TOUCH_PERIOD,
        '\u{E75D}',
        "A period after two spaces",
        "When the space bar is tapped twice",
    ),
    switch(
        ownpage::TOUCH_CAPITAL,
        '\u{E84A}',
        "A capital letter starts a sentence",
        "",
    ),
    switch(ownpage::TOUCH_SOUND, '\u{E767}', "Sounds of the keys", ""),
];

/// What Windows really does with one, where it looks at an older one too.
fn set(own: Own) -> crow_win32::Result<()> {
    own.flip()
}

/// The lists of words the user taught Windows' spelling, one for each language.
/// <https://learn.microsoft.com/en-us/windows/win32/intl/about-the-spell-checker-api>
fn taught() -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let all = std::fs::read_dir(PathBuf::from(dir).join(r"Microsoft\Spelling"));
    let files = all.into_iter().flatten().flatten();
    files
        .map(|e| e.path().join("default.dic"))
        // Two bytes say that it is Unicode: an empty list has only those.
        .filter(|p| p.metadata().is_ok_and(|m| m.len() > 2))
        .collect()
}

#[derive(Default)]
pub struct TypingPage {
    armed: Armed,
}

impl TypingPage {
    pub fn new() -> Self {
        Self::default()
    }

    fn switches(all: &[Switch], from: usize) -> Vec<Row> {
        all.iter()
            .enumerate()
            .map(|(i, s)| {
                Row::new(s.glyph, s.title, s.sub).switched(s.own.on(), SWITCH + from + i)
            })
            .collect()
    }

    fn typing(&self) -> Group {
        let mut rows = Self::switches(&TYPING, 0);
        let words = taught();
        rows.push(match words.is_empty() {
            true => Row::new('\u{E82D}', "Words you taught it", "None yet"),
            false => Row::new(
                '\u{E82D}',
                "Words you taught it",
                "One on each line; take out what is wrong",
            )
            .with(vec![button("Open", WORDS)]),
        });
        Group::new("While you type", rows).about(
            "For apps that use Windows' own spelling and suggestions. Browsers and Office have \
             their own.",
        )
    }

    fn keyboard(&self) -> Group {
        let now = ChangeKeys::now();
        let keys = ChangeKeys::ALL
            .iter()
            .enumerate()
            .map(|(i, (k, label))| choice(*label, *k == now, KEYS + i))
            .collect();
        let mut rows = vec![
            Row::new(
                '\u{E765}',
                "Num Lock is on from the start",
                "The number pad types numbers when you sign in",
            )
            .switched(ownpage::num_lock_at_start(), NUM_LOCK),
            Row::new(
                '\u{E775}',
                "Change the keyboard with",
                "Where more than one is set up",
            )
            .with(keys),
        ];
        rows.push(match ownpage::keyboard_per_window() {
            Some(on) => Row::new(
                '\u{E775}',
                "Each window keeps its keyboard",
                "Off: a change is for all of them",
            )
            .switched(on, PER_WINDOW),
            None => Row::new(
                '\u{E775}',
                "Each window keeps its keyboard",
                "Windows doesn't say whether it does",
            ),
        });
        rows.push(
            Row::new('\u{E775}', "Keyboards", "Add one, or take one away")
                .with(vec![button("Language & region", KEYBOARDS)]),
        );
        Group::new("Keyboard", rows)
    }

    fn more(&self) -> Group {
        Group::new(
            "More ways to write",
            vec![
                Row::new(
                    '\u{E76E}',
                    "Emoji",
                    "Windows and . (the full stop) anywhere",
                ),
                Row::new('\u{E8C1}', "Special characters", "All of them, of every font")
                    .with(vec![button("Character map", CHARACTERS)]),
                Row::new('\u{E720}', "By voice", "Languages Windows understands")
                    .with(vec![button("Speech", SPEECH)]),
            ],
        )
    }

    fn clipboard(&self) -> Group {
        let s = Settings::load();
        let many = MANY
            .iter()
            .enumerate()
            .map(|(i, n)| choice(n.to_string(), s.clip_most == *n, MOST + i))
            .collect();
        let mut rows = vec![
            Row::new(
                '\u{E77F}',
                "Remember what was copied",
                "Windows and V shows it. Never sent, and gone when the dock ends",
            )
            .switched(s.clip_history, HISTORY),
        ];
        if s.clip_history {
            rows.push(
                Row::new('\u{E81C}', "How many", "Besides the pinned ones").with(many),
            );
        }
        rows.push(
            Row::new(
                '\u{E74D}',
                "Forget what was copied",
                "All but the pinned ones",
            )
            .with(vec![self.armed.button("Forget", FORGET)]),
        );
        let at = SWITCH + TYPING.len() + TOUCH.len();
        rows.push(
            Row::new(
                '\u{E77F}',
                "Windows' own history",
                "Nothing here shows it: CrowShell has its own",
            )
            .switched(ownpage::CLIPBOARD_HISTORY.on(), at),
        );
        rows.push(
            Row::new(
                '\u{E753}',
                "To your other devices",
                "Microsoft sends what is copied to them, with a Microsoft account",
            )
            .switched(ownpage::CLIPBOARD_SENT.on(), at + 1),
        );
        Group::new("Clipboard", rows)
    }
}

impl Source for TypingPage {
    fn groups(&mut self) -> Vec<Group> {
        let touch = match inputprefs::others().touch {
            true => Group::new("Touch keyboard", Self::switches(&TOUCH, TYPING.len())),
            false => Group::new(
                "Touch keyboard",
                vec![Row::new(
                    '\u{E765}',
                    "No touch screen is connected",
                    "How its keyboard types is set here then",
                )],
            ),
        };
        vec![
            self.typing(),
            self.keyboard(),
            self.clipboard(),
            touch,
            self.more(),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let note = |r: crow_win32::Result<()>| {
            let e = r.err()?;
            Some((format!("Not changed: {}", e.message()), true))
        };
        let save = |f: &dyn Fn(&mut Settings)| -> Note {
            let mut s = Settings::load();
            f(&mut s);
            let e = s.save().err();
            crate::tell_dock();
            Some((format!("Not saved: {}", e?), true))
        };
        match id {
            WORDS => {
                let first = taught().into_iter().next()?;
                let path = format!("\"{}\"", first.to_string_lossy());
                crate::open_ours_with("crowshell-notepad.exe", &path)
            }
            NUM_LOCK => note(ownpage::set_num_lock_at_start(!ownpage::num_lock_at_start())),
            PER_WINDOW => {
                let on = ownpage::keyboard_per_window()?;
                note(ownpage::set_keyboard_per_window(!on))
            }
            KEYBOARDS => {
                crate::go(win, crate::SEC_REGION);
                None
            }
            SPEECH => {
                crate::go(win, crate::SEC_SPEECH);
                None
            }
            CHARACTERS => crate::open_ours("crowshell-charmap.exe"),
            HISTORY => save(&|s| s.clip_history = !s.clip_history),
            FORGET => {
                if !self.armed.click(id, win) {
                    return None;
                }
                Some(match Hwnd::find_by_class(crate::DOCK_CLASS) {
                    Some(dock) => {
                        dock.post(msg::register(crow_config::FORGET_COPIES_MESSAGE), 0, 0);
                        ("It is forgotten".into(), false)
                    }
                    None => ("The dock doesn't run: nothing is remembered".into(), false),
                })
            }
            KEYS..MOST => note(ChangeKeys::ALL.get(id - KEYS)?.0.set()),
            MOST..SWITCH => {
                let n = *MANY.get(id - MOST)?;
                save(&|s| s.clip_most = n)
            }
            _ => {
                let i = id.checked_sub(SWITCH)?;
                let own = TYPING.iter().chain(&TOUCH).map(|s| s.own).nth(i);
                let more = [ownpage::CLIPBOARD_HISTORY, ownpage::CLIPBOARD_SENT];
                let at = TYPING.len() + TOUCH.len();
                note(set(own.or_else(|| more.get(i - at).copied())?))
            }
        }
    }
}
