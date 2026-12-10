//! Settings > Older programs: how Windows runs a program made for an older Windows (the
//! "Compatibility" page of a file's properties, "Run programs made for previous versions").

use crow_win32::Win;
use crow_win32::compat::{self, ADMINISTRATOR, Choice, OWN_FULLSCREEN, Program, SMALL};
use crow_win32::filesapp::{self, Pick, Picker};

use crate::page::{Armed, Group, Note, Row, Source, Worker, button, choice};

const ADD: usize = 1;
const FULLSCREEN: usize = 2;
const SMALL_PICTURE: usize = 3;
const ADMIN: usize = 4;
/// Ten for each of [`CHOICES`].
const CHOOSE: usize = 100;
/// Two for each program: its options, forget it.
const PROGRAM: usize = 1000;

const CHOICES: [(char, &str, &str, Choice); 3] = [
    (
        '\u{E81C}',
        "Windows",
        "Which one it is told that this is",
        compat::WINDOWS,
    ),
    (
        '\u{E8E9}',
        "Larger letters",
        "Who makes it bigger on a sharp display",
        compat::SCALING,
    ),
    (
        '\u{E790}',
        "Colors",
        "Very old games want few",
        compat::COLORS,
    ),
];

pub struct CompatPage {
    all: Vec<Program>,
    /// The one whose options are shown, by its file.
    open: Option<String>,
    worker: Worker<String>,
    armed: Armed,
}

impl CompatPage {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            all: compat::programs(),
            open: None,
            worker: Worker::new(win),
            armed: Armed::default(),
        }
    }

    fn read(&mut self) {
        self.all = compat::programs();
        // One that was just chosen, and nothing was said of yet.
        if let Some(path) = &self.open
            && !self.all.iter().any(|p| p.path.eq_ignore_ascii_case(path))
        {
            self.all.insert(0, compat::program(path));
        }
    }

    /// Changes the one that is open.
    fn change(&mut self, f: impl FnOnce(&mut Program)) -> Note {
        let path = self.open.clone()?;
        let mut p = compat::program(&path);
        f(&mut p);
        let r = p.save();
        self.read();
        let e = r.err()?;
        Some((format!("Not changed: {}", e.message()), true))
    }

    fn options(p: &Program) -> Vec<Row> {
        let mut rows: Vec<Row> = CHOICES
            .iter()
            .enumerate()
            .map(|(n, (glyph, title, sub, all))| {
                let now = p.chosen(all);
                let buttons = all
                    .iter()
                    .enumerate()
                    .map(|(i, (_, label))| choice(*label, i == now, CHOOSE + n * 10 + i))
                    .collect();
                Row::new(*glyph, *title, *sub).with(buttons)
            })
            .collect();
        rows.extend([
            Row::new(
                '\u{E7EF}',
                "As an administrator",
                "Windows asks each time it starts",
            )
            .switched(p.has(ADMINISTRATOR), ADMIN),
            Row::new(
                '\u{E740}',
                "Own fullscreen",
                "Windows doesn't run it as a window without a border",
            )
            .switched(p.has(OWN_FULLSCREEN), FULLSCREEN),
            Row::new('\u{E7F4}', "640 \u{D7} 480", "A very small picture")
                .switched(p.has(SMALL), SMALL_PICTURE),
        ]);
        rows
    }
}

fn name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

impl Source for CompatPage {
    fn refresh(&mut self) {
        self.read();
    }

    fn woke(&mut self) -> Note {
        if let Some(path) = self.worker.take().pop() {
            self.open = Some(path);
            self.read();
        }
        None
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut rows = vec![
            Row::new(
                '\u{E710}',
                "A program that doesn't run well",
                "Or looks blurred, or wants an administrator each time",
            )
            .with(vec![button("Choose\u{2026}", ADD)]),
        ];
        for (i, p) in self.all.iter().enumerate() {
            let open = self.open.as_deref() == Some(p.path.as_str());
            let label = if open { "Close" } else { "Options" };
            rows.push(
                Row::new('\u{E71D}', name(&p.path), &p.path)
                    .icon(Some(p.path.clone()))
                    .with(vec![
                        button(label, PROGRAM + i * 2),
                        self.armed.button("As usual", PROGRAM + i * 2 + 1),
                    ]),
            );
            if open {
                rows.extend(Self::options(p));
            }
        }
        vec![Group::new("", rows).about(
            "How Windows runs programs that were made for an older Windows, for you. It \
             counts from a program's next start on.",
        )]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            ADD => {
                self.worker.then(|r| {
                    let picker = Picker {
                        what: Pick::File,
                        title: "Choose a program".into(),
                        filters: vec![("Programs".into(), "*.exe".into())],
                        ..Default::default()
                    };
                    let chosen = filesapp::pick(&picker).unwrap_or_default();
                    if let Some(p) = chosen.first() {
                        r.send(p.to_string_lossy().into_owned());
                    }
                });
                None
            }
            ADMIN => self.change(|p| p.set(ADMINISTRATOR, !p.has(ADMINISTRATOR))),
            FULLSCREEN => self.change(|p| p.set(OWN_FULLSCREEN, !p.has(OWN_FULLSCREEN))),
            SMALL_PICTURE => self.change(|p| p.set(SMALL, !p.has(SMALL))),
            CHOOSE..PROGRAM => {
                let all = CHOICES.get((id - CHOOSE) / 10)?.3;
                let i = (id - CHOOSE) % 10;
                self.change(|p| p.choose(all, i))
            }
            _ => {
                let n = id.checked_sub(PROGRAM)?;
                let path = self.all.get(n / 2)?.path.clone();
                let open = self.open.as_deref() == Some(path.as_str());
                if n.is_multiple_of(2) {
                    self.open = (!open).then_some(path);
                    self.read();
                    return None;
                }
                if !self.armed.click(id, win) {
                    return None;
                }
                let mut p = compat::program(&path);
                p.forget();
                let r = p.save();
                if open {
                    self.open = None;
                }
                self.read();
                let e = r.err()?;
                Some((format!("Not changed: {}", e.message()), true))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_fit() {
        assert!(CHOICES.iter().all(|c| c.3.len() <= 10));
        assert!(CHOOSE + CHOICES.len() * 10 <= PROGRAM);
        assert_eq!(name(r"C:\Games\Old Game.exe"), "Old Game.exe");
    }
}
