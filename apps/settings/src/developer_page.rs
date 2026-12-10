//! Settings > For developers: developer mode, long paths, `sudo`, the terminal of console
//! programs, PowerShell's scripts, what other programs' file windows show, and ending apps
//! from the dock. What is of the whole PC is done by this program run elevated
//! (`--elevated developer ...`).

use crow_config::Settings;
use crow_win32::developer::{self, Console, Scripts, Sudo};
use crow_win32::{Win, elevated, ownpage};

use crate::elevate;
use crate::page::{Armed, Group, Note, Row, Source, Tone, Worker, button, choice};

const MODE: usize = 1;
const LONG: usize = 2;
const SCRIPTS: usize = 3;
const ENDINGS: usize = 4;
const HIDDEN: usize = 5;
const END_TASK: usize = 6;
const REMOTE: usize = 7;
const FEATURES: usize = 8;
const SUDO: usize = 10;
const CONSOLE: usize = 20;

const CONSOLES: [(Console, &str); 3] = [
    (Console::Windows, "Windows decides"),
    (Console::Old, "Console window"),
    (Console::Terminal, "Windows Terminal"),
];

pub struct DeveloperPage {
    worker: Worker<Note>,
    armed: Armed,
}

impl DeveloperPage {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            worker: Worker::new(win),
            armed: Armed::default(),
        }
    }

    /// Has an administrator do it.
    fn ask(&mut self, args: String) -> Note {
        self.worker.then(move |r| {
            r.send(match elevate::ask(&format!("developer {args}"), |_| ()) {
                Ok(()) => Some(("It was changed".into(), false)),
                Err(note) => note,
            });
        });
        None
    }

    fn pc(&self) -> Group {
        let mode = developer::developer_mode();
        let (sub, tone) = match (self.armed.is(MODE), mode) {
            (true, _) => (
                "Apps nobody has checked can then be installed: click again",
                Tone::Danger,
            ),
            (_, true) => ("Apps from anywhere can be installed", Tone::Plain),
            (_, false) => (
                "Installs apps from anywhere; links are made without an administrator",
                Tone::Plain,
            ),
        };
        let mut rows = vec![
            Row::new('\u{E943}', "Developer mode", sub)
                .tone(tone)
                .switched(mode, MODE),
            Row::new(
                '\u{E8B7}',
                "Long paths",
                "More than 260 letters, for programs that know of it",
            )
            .switched(developer::long_paths(), LONG),
        ];
        if let Some(now) = developer::sudo() {
            let ways = Sudo::ALL
                .iter()
                .enumerate()
                .map(|(i, (s, label))| choice(*label, *s == now, SUDO + i))
                .collect();
            let (sub, tone) = match (SUDO..CONSOLE).any(|i| self.armed.is(i)) {
                true => (
                    "What runs in that window could use it too: click again",
                    Tone::Danger,
                ),
                false => (
                    "Runs one command as an administrator, where it is typed",
                    Tone::Plain,
                ),
            };
            rows.push(Row::new('\u{E7EF}', "sudo", sub).tone(tone).with(ways));
        }
        Group::new("This PC", rows).about("Windows asks an administrator.")
    }

    fn terminal(&self) -> Group {
        let now = Console::now();
        let there = Console::has_terminal();
        let consoles = CONSOLES
            .iter()
            .enumerate()
            .filter(|(_, (c, _))| *c != Console::Terminal || there || now == *c)
            .map(|(i, (c, label))| choice(*label, *c == now, CONSOLE + i))
            .collect();
        let sub = match now {
            Console::Other => "Another program's now",
            _ => "Where a console program opens that is not started in a terminal",
        };
        let scripts = developer::scripts();
        let (says, tone) = match (self.armed.is(SCRIPTS), scripts) {
            (true, _) => (
                "Harmful scripts could then run, too: click again",
                Tone::Danger,
            ),
            (_, Scripts::None) => ("None: only what is typed", Tone::Plain),
            (_, Scripts::Own) => ("Your own; those from the internet if signed", Tone::Plain),
            (_, Scripts::All) => ("All, also harmful ones", Tone::Warning),
            (_, Scripts::Other) => ("Set by hand, or by a policy", Tone::Plain),
        };
        Group::new(
            "Terminal",
            vec![
                Row::new('\u{E756}', "Console programs", sub).with(consoles),
                Row::new('\u{E943}', "PowerShell scripts", says)
                    .tone(tone)
                    .switched(
                        matches!(scripts, Scripts::Own | Scripts::All),
                        SCRIPTS,
                    ),
            ],
        )
        .about(
            "CrowShell's Terminal opens its own shells; it can't take the console programs \
             that others start.",
        )
    }

    fn files(&self) -> Group {
        Group::new(
            "Files and apps",
            vec![
                Row::new(
                    '\u{E8A5}',
                    "Endings of files in other programs",
                    "Their Open and Save windows show .txt, .jpg and so on",
                )
                .switched(!ownpage::HIDE_ENDINGS.on(), ENDINGS),
                Row::new(
                    '\u{E8A5}',
                    "Hidden files in other programs",
                    "The same windows show them. Files has its own switch",
                )
                .switched(ownpage::HIDDEN_FILES.get() == 1, HIDDEN),
                Row::new(
                    '\u{EA39}',
                    "End task on the dock",
                    "In the menu of an app, for one that doesn't answer",
                )
                .switched(Settings::load().end_task, END_TASK),
            ],
        )
    }
}

impl Source for DeveloperPage {
    fn woke(&mut self) -> Note {
        self.worker.take().pop()?
    }

    fn groups(&mut self) -> Vec<Group> {
        let more = vec![
            Row::new('\u{E8AF}', "Remote Desktop", "Use this PC from another one")
                .with(vec![button("Open", REMOTE)]),
            Row::new(
                '\u{E74C}',
                "Linux, virtual PCs, OpenSSH",
                "Parts of Windows that can be turned on",
            )
            .with(vec![button("Windows features", FEATURES)]),
        ];
        vec![
            self.pc(),
            self.terminal(),
            self.files(),
            Group::new("More", more),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let note = |r: crow_win32::Result<()>| {
            let e = r.err()?;
            Some((format!("Not changed: {}", e.message()), true))
        };
        let word = |on: bool| if on { "on" } else { "off" };
        match id {
            MODE => {
                let on = !developer::developer_mode();
                // Turning it on lets in what is not checked.
                if on && !self.armed.click(id, win) {
                    return None;
                }
                self.ask(format!("mode {}", word(on)))
            }
            LONG => self.ask(format!("long-paths {}", word(!developer::long_paths()))),
            SCRIPTS => {
                let on = matches!(developer::scripts(), Scripts::Own | Scripts::All);
                if !on && !self.armed.click(id, win) {
                    return None;
                }
                note(developer::allow_scripts(!on))
            }
            ENDINGS => note(ownpage::HIDE_ENDINGS.flip()),
            HIDDEN => {
                let shown = ownpage::HIDDEN_FILES.get() == 1;
                note(ownpage::HIDDEN_FILES.set(if shown { 2 } else { 1 }))
            }
            END_TASK => {
                let mut s = Settings::load();
                s.end_task = !s.end_task;
                let e = s.save().err();
                crate::tell_dock();
                Some((format!("Not saved: {}", e?), true))
            }
            REMOTE => {
                crate::go(win, crate::SEC_REMOTE);
                None
            }
            FEATURES => {
                crate::go(win, crate::SEC_FEATURES);
                None
            }
            SUDO..CONSOLE => {
                let to = Sudo::ALL.get(id - SUDO)?.0;
                if to == Sudo::Inline && !self.armed.click(id, win) {
                    return None;
                }
                self.ask(format!("sudo {}", to.word()))
            }
            _ => note(CONSOLES.get(id.checked_sub(CONSOLE)?)?.0.set()),
        }
    }
}

/// What an administrator does (`--elevated developer ...`).
pub fn command(args: &[&str]) -> Result<(), String> {
    let on = |w: &str| match w {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    };
    let sorry = || "Settings doesn't know how to do that".to_string();
    match *args {
        ["mode", w] => developer::set_developer_mode(on(w).ok_or_else(sorry)?),
        ["long-paths", w] => developer::set_long_paths(on(w).ok_or_else(sorry)?),
        ["sudo", w] if Sudo::ALL.iter().any(|(s, _)| s.word() == w) => {
            let exe = elevated::system32("sudo.exe");
            match elevated::quietly(&exe, &format!("config --enable {w}")) {
                Ok(0) => Ok(()),
                Ok(n) => return Err(format!("sudo says error {n}")),
                Err(e) => Err(e),
            }
        }
        _ => return Err(sorry()),
    }
    .map_err(|e| e.message())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_known() {
        for w in [
            &[][..],
            &["mode"],
            &["mode", "maybe"],
            &["sudo", "x & y"],
            &["format", "C"],
        ] {
            assert!(command(w).is_err(), "{w:?}");
        }
        assert!(Sudo::ALL.len() <= CONSOLE - SUDO);
    }
}
