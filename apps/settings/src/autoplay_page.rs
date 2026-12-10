//! Settings > AutoPlay: what the dock does when a drive, a memory card, a disc or a phone is
//! put in (`autoplay.*` in the settings file), and taking drives out safely.

use crow_config::{PlugIn, Settings};
use crow_win32::Win;
use crow_win32::eject::{self, Drive};

use crate::page::{Group, Note, Row, Source, Worker, choice};
use crate::printers_page::{drive_row, ejected, open_drive};

const ON: usize = 1;
/// Kind `k`'s choice `c`: `KIND + 10 * k + c`.
const KIND: usize = 100;
const OPEN: usize = 300;
const EJECT: usize = 340;

/// Every choice, and what it is called.
const CHOICES: [(PlugIn, &str); 4] = [
    (PlugIn::Nothing, "Nothing"),
    (PlugIn::Ask, "Show a banner"),
    (PlugIn::Open, "Open in Files"),
    (PlugIn::Import, "Copy the pictures"),
];

struct Kind {
    glyph: char,
    title: &'static str,
    sub: &'static str,
    /// How many of [`CHOICES`] make sense.
    choices: usize,
    get: fn(&mut Settings) -> &mut PlugIn,
}

const KINDS: [Kind; 4] = [
    Kind {
        glyph: '\u{E88E}',
        title: "USB drive",
        sub: "A stick, or a disk with a cable",
        choices: 4,
        get: |s| &mut s.autoplay_usb,
    },
    Kind {
        glyph: '\u{E7F1}',
        title: "Memory card",
        sub: "From a camera, for one",
        choices: 4,
        get: |s| &mut s.autoplay_card,
    },
    Kind {
        glyph: '\u{E958}',
        title: "Disc",
        sub: "CD, DVD or Blu-ray",
        choices: 3,
        get: |s| &mut s.autoplay_disc,
    },
    Kind {
        glyph: '\u{E8EA}',
        title: "Phone or camera",
        sub: "One with a cable, that is not a drive",
        choices: 4,
        get: |s| &mut s.autoplay_phone,
    },
];

enum Msg {
    Drives(Vec<Drive>),
    Note(Note),
}

pub struct AutoplayPage {
    drives: Option<Vec<Drive>>,
    worker: Worker<Msg>,
}

impl AutoplayPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            drives: None,
            worker: Worker::new(win),
        };
        p.refresh();
        p
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Drives(d) => self.drives = Some(d),
                Msg::Note(n) => note = n,
            }
        }
        note
    }
}

fn save(s: &Settings) -> Note {
    match s.save() {
        Ok(()) => {
            crate::tell_dock();
            None
        }
        Err(e) => Some((format!("Not saved: {e}"), true)),
    }
}

impl Source for AutoplayPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(Msg::Drives(eject::drives())));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let mut s = Settings::load();
        let on = Row::new(
            '\u{E88E}',
            "AutoPlay",
            "Say or do something when a drive, a card, a disc or a phone is put in",
        )
        .switched(s.autoplay, ON);
        let mut rows = vec![on];
        if s.autoplay {
            rows.extend(KINDS.iter().enumerate().map(|(k, kind)| {
                let now = *(kind.get)(&mut s);
                let buttons = CHOICES[..kind.choices]
                    .iter()
                    .enumerate()
                    .map(|(c, (what, label))| choice(*label, now == *what, KIND + 10 * k + c))
                    .collect();
                Row::new(kind.glyph, kind.title, kind.sub).with(buttons)
            }));
        }
        let drives: Vec<Row> = match &self.drives {
            None => vec![Row::new('\u{E88E}', "Looking\u{2026}", "")],
            Some(d) if d.is_empty() => vec![Row::new(
                '\u{E88E}',
                "Nothing to take out",
                "USB drives, memory cards and discs that are in show up here",
            )],
            Some(d) => d.iter().map(|d| drive_row(d, OPEN, EJECT)).collect(),
        };
        vec![
            Group::new("", rows).about(
                "The dock does this while Explorer does not run; Explorer has its own. \
                 Copied pictures go to Pictures\\Imported, in a folder with the day's date.",
            ),
            Group::new("Take out safely", drives)
                .about("Writes what is not written yet and lets go of it. The dock's menu (Win+X) has it too."),
        ]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        let mut s = Settings::load();
        match id {
            ON => {
                s.autoplay = !s.autoplay;
                save(&s)
            }
            n if (OPEN..OPEN + 26).contains(&n) => open_drive(n - OPEN),
            n if (EJECT..EJECT + 26).contains(&n) => {
                let letter = (b'A' + (n - EJECT) as u8) as char;
                self.worker.then(move |r| {
                    let note = ejected(letter);
                    r.send(Msg::Drives(eject::drives()));
                    r.send(Msg::Note(Some(note)));
                });
                Some((format!("Taking out {letter}:\u{2026}"), false))
            }
            n => {
                let n = n.checked_sub(KIND)?;
                let (kind, (what, _)) = (KINDS.get(n / 10)?, CHOICES.get(n % 10)?);
                *(kind.get)(&mut s) = *what;
                save(&s)
            }
        }
    }
}
