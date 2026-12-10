//! Settings > Search index: what Windows Search looks into (Control Panel's "Indexing
//! Options"): its folders, how far it is, and building it anew. The service itself is turned
//! on and off on the Background page.

use std::path::PathBuf;

use crow_win32::Win;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::searchindex::{self, Doing, Index, Place};

use crate::page::{Armed, Group, Note, Row, Source, Tone, Worker, button};

const ADD: usize = 1;
const LEAVE_OUT: usize = 2;
const REBUILD: usize = 3;
const SERVICE: usize = 4;
const DAMAGED: usize = 5;
/// Take place `i` off the list.
const FORGET: usize = 100;

enum Msg {
    Read(Result<Index, String>),
    Note(Note),
}

pub struct IndexPage {
    worker: Worker<Msg>,
    read: Option<Result<Index, String>>,
    armed: Armed,
}

fn read() -> Msg {
    Msg::Read(searchindex::read().map_err(|e| e.message()))
}

fn done(r: crow_win32::Result<()>, good: &str) -> Msg {
    Msg::Note(Some(match r {
        Ok(()) => (good.into(), false),
        Err(e) => (format!("Not changed: {}", e.message()), true),
    }))
}

impl IndexPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            worker: Worker::new(win),
            read: None,
            armed: Armed::default(),
        };
        p.refresh();
        p
    }

    /// Shows a page with made-up folders (`CROWSHELL_SNAPSHOT_INDEX_DEMO`).
    fn demo() -> Index {
        let place = |folder: &str, included| Place {
            url: String::new(),
            folder: folder.into(),
            included,
        };
        Index {
            places: vec![
                place(r"C:\Users", true),
                place(r"D:\Music", true),
                place(r"C:\Users\Crow\AppData", false),
            ],
            items: 184_223,
            left: 1_204,
            doing: Doing::Waiting,
        }
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(r) => self.read = Some(r),
                Msg::Note(n) => note = n,
            }
        }
        if std::env::var_os("CROWSHELL_SNAPSHOT_INDEX_DEMO").is_some() {
            self.read = Some(Ok(Self::demo()));
        }
        note
    }

    fn folder(&mut self, yes: bool) {
        let picker = Picker {
            what: Pick::Folder,
            title: match yes {
                true => "Look into this folder",
                false => "Leave this folder out",
            }
            .into(),
            ..Default::default()
        };
        self.worker.then(move |r| {
            let chosen: Vec<PathBuf> = filesapp::pick(&picker).unwrap_or_default();
            if let Some(f) = chosen.first() {
                r.send(done(
                    searchindex::include(f, yes),
                    match yes {
                        true => "Windows Search looks into it from now on",
                        false => "Windows Search leaves it out from now on",
                    },
                ));
                r.send(read());
            }
        });
    }
}

/// "184 223". (Pure; unit tested.)
fn grouped(n: i32) -> String {
    let digits = n.max(0).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{2009}');
        }
        out.push(c);
    }
    out
}

impl Source for IndexPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(read()));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let service = Row::new(
            '\u{E9F5}',
            "The Windows Search service",
            "Turned on and off with Windows' other services",
        )
        .with(vec![button("Background", SERVICE)]);
        let about = "Finds words inside files. CrowShell's launcher and Files find files by \
                     their names without it.";
        let index = match &self.read {
            None => {
                let row = Row::new('\u{E721}', "Reading\u{2026}", "");
                return vec![Group::new("", vec![row]).about(about)];
            }
            Some(Err(e)) => {
                let row = Row::new(
                    '\u{E721}',
                    "Windows Search is off, or doesn't answer",
                    e.clone(),
                );
                return vec![Group::new("", vec![row, service]).about(about)];
            }
            Some(Ok(i)) => i,
        };
        let (says, tone) = match index.doing {
            Doing::Nothing => ("All is in it".to_string(), Tone::Good),
            Doing::Waiting => (
                format!("{} left; it waits until the PC rests", grouped(index.left)),
                Tone::Plain,
            ),
            Doing::Indexing => (format!("{} left", grouped(index.left)), Tone::Plain),
        };
        let mut state = vec![
            Row::new(
                '\u{E721}',
                format!("{} files are in the index", grouped(index.items)),
                says,
            )
            .tone(tone),
        ];
        state.push(service);
        let mut places: Vec<Row> = index
            .places
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let sub = match p.included {
                    true => "It is looked into",
                    false => "It is left out",
                };
                let glyph = if p.included { '\u{E8B7}' } else { '\u{E711}' };
                Row::new(glyph, &p.folder, sub).with(vec![button("Take off the list", FORGET + i)])
            })
            .collect();
        places.push(
            Row::new('\u{E710}', "Another folder", "With all the folders in it").with(vec![
                button("Look into", ADD),
                button("Leave out", LEAVE_OUT),
            ]),
        );
        let again = match self.armed.is(REBUILD) {
            true => "Until it is done, which takes hours, little is found: click again",
            false => "When files that are there aren't found",
        };
        let repair = vec![
            Row::new('\u{E72C}', "Build it again", again)
                .with(vec![self.armed.button("Build again", REBUILD)]),
            Row::new(
                '\u{E90F}',
                "Search finds too little",
                "Looks for what is wrong",
            )
            .with(vec![button("Troubleshooting", DAMAGED)]),
        ];
        vec![
            Group::new("", state).about(about),
            Group::new("Folders", places),
            Group::new("When it goes wrong", repair),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            ADD => self.folder(true),
            LEAVE_OUT => self.folder(false),
            SERVICE => crate::go(win, crate::SEC_BACKGROUND),
            DAMAGED => crate::go(win, crate::SEC_TROUBLE),
            REBUILD => {
                if self.armed.click(id, win) {
                    self.worker.then(|r| {
                        r.send(done(searchindex::rebuild(), "It is built again"));
                        r.send(read());
                    });
                }
            }
            _ => {
                let i = id.checked_sub(FORGET)?;
                let place = match &self.read {
                    Some(Ok(index)) => index.places.get(i)?.clone(),
                    _ => return None,
                };
                self.worker.then(move |r| {
                    r.send(done(searchindex::forget(&place), "It is off the list"));
                    r.send(read());
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_well() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(184_223), "184\u{2009}223");
        assert_eq!(grouped(1_000_000), "1\u{2009}000\u{2009}000");
    }
}
