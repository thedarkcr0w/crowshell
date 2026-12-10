//! Settings > Startup apps: what starts when the user signs in, and a switch for each, which
//! does what Task Manager's does. Those for everyone on this PC need an administrator: this
//! program runs itself elevated for the one change (`--startup`).

use std::path::Path;

use crow_win32::startup::{self, Entry, Location};
use crow_win32::{Win, elevated, process};

use crate::page::{Group, Note, Row, Source, Worker, button};

const TASKS: usize = 1;
/// Entry `i`'s switch is `SWITCH + i`.
const SWITCH: usize = 100;

const LOCATIONS: [Location; 5] = [
    Location::UserRun,
    Location::UserFolder,
    Location::MachineRun,
    Location::MachineRun32,
    Location::CommonFolder,
];

pub struct StartupPage {
    list: Vec<(Entry, String)>,
    worker: Worker<Note>,
}

/// Who made it and where it is.
fn about(e: &Entry) -> String {
    let program = e.program.as_deref().unwrap_or(&e.command);
    let target = match Path::new(program).extension() {
        Some(x) if x.eq_ignore_ascii_case("lnk") => {
            crow_win32::files::link_target(Path::new(program))
        }
        _ => None,
    };
    let program = match &target {
        Some(t) => t.to_string_lossy().into_owned(),
        None => program.to_string(),
    };
    match process::file_company(&program) {
        Some(c) => format!("{c} \u{B7} {program}"),
        None => program,
    }
}

impl StartupPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            list: Vec::new(),
            worker: Worker::new(win),
        };
        p.refresh();
        p
    }
}

impl Source for StartupPage {
    fn refresh(&mut self) {
        self.list = startup::list()
            .into_iter()
            .map(|e| {
                let a = about(&e);
                (e, a)
            })
            .collect();
        self.list
            .sort_by_key(|(e, _)| (e.location.all_users(), e.name.to_lowercase()));
    }

    fn woke(&mut self) -> Note {
        let note = self.worker.take().pop()?;
        self.refresh();
        note
    }

    fn groups(&mut self) -> Vec<Group> {
        let rows = |everyone: bool| -> Vec<Row> {
            let all = self.list.iter().enumerate();
            all.filter(|(_, (e, _))| e.location.all_users() == everyone)
                .map(|(i, (e, about))| {
                    let glyph = match e.location {
                        Location::UserFolder | Location::CommonFolder => '\u{E8B7}',
                        _ => '\u{ECAA}',
                    };
                    Row::new(glyph, &e.name, about.clone())
                        .icon(e.program.clone().filter(|p| Path::new(p).is_file()))
                        .switched(e.enabled, SWITCH + i)
                })
                .collect()
        };
        let on = self.list.iter().filter(|e| e.0.enabled).count();
        let mut groups = vec![Group::default().about(format!(
            "{on} of {} start when you sign in. Turning one off leaves the app as it is: it \
             just doesn't start by itself.",
            self.list.len()
        ))];
        for (title, rows) in [
            ("For you", rows(false)),
            ("For everyone on this PC", rows(true)),
        ] {
            if !rows.is_empty() {
                groups.push(Group::new(title, rows));
            }
        }
        let tasks = Row::new(
            '\u{E9D9}',
            "What runs now",
            "Tasks shows it, with what each uses",
        );
        groups.push(Group::new(
            "More",
            vec![tasks.with(vec![button("Open Tasks", TASKS)])],
        ));
        groups
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        if id == TASKS {
            return crate::open_ours("crowshell-tasks.exe");
        }
        let e = self.list.get(id.checked_sub(SWITCH)?)?.0.clone();
        let on = !e.enabled;
        if e.location.all_users() && !elevated::already() {
            self.worker.then(move |r| {
                let args = format!(
                    "--startup {} {} {}",
                    e.location as usize,
                    hex(&e.name),
                    if on { "on" } else { "off" }
                );
                let done = elevated::this()
                    .and_then(|p| elevated::run(&p, &args))
                    .and_then(elevated::error_of);
                r.send(match done {
                    Ok(()) => None,
                    Err(e) if elevated::cancelled(&e) => {
                        Some(("Nothing was changed".into(), false))
                    }
                    Err(e) => Some((format!("Not changed: {}", e.message()), true)),
                });
            });
            return None;
        }
        let r = startup::set_enabled(&e, on);
        self.refresh();
        r.err()
            .map(|x| (format!("{} was not changed: {}", e.name, x.message()), true))
    }
}

/// A name as a word for the command line.
fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

/// `--startup LOCATION NAME on|off`, run elevated: the exit code. Only entries there are.
pub fn command(location: &str, name: &str, to: &str) -> u32 {
    let location = location.parse::<usize>().ok();
    let location = location.and_then(|n| LOCATIONS.into_iter().find(|l| *l as usize == n));
    let (Some(location), Some(name)) = (location, unhex(name)) else {
        return 87; // ERROR_INVALID_PARAMETER
    };
    let mut all = startup::list().into_iter();
    match all.find(|e| e.location == location && e.name == name) {
        Some(e) => elevated::code_of(&startup::set_enabled(&e, to == "on")),
        None => 2, // ERROR_FILE_NOT_FOUND
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_travel_as_words() {
        let name = "Crow's \"App\" \u{E9}";
        assert_eq!(unhex(&hex(name)).as_deref(), Some(name));
        assert_eq!(unhex("zz"), None);
        for (i, l) in LOCATIONS.iter().enumerate() {
            assert!(LOCATIONS[..i].iter().all(|o| *o as usize != *l as usize));
        }
        assert_eq!(command("77", "61", "off"), 87);
    }
}
