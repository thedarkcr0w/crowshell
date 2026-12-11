//! Settings > Startup apps: what starts when the user signs in, and a switch for each, which
//! does what Task Manager's does. Those for everyone on this PC need an administrator: this
//! program runs itself elevated for the one change (`--startup`). What each costs while it
//! runs stands under it; how long they wait when CrowShell starts them is chosen here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crow_config::Settings;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::startup::{self, Entry, Location, StoreTask};
use crow_win32::{Win, elevated, packages, process, procs, session};

use crate::page::{Group, Note, Row, Source, Worker, button, choice};
use crate::storage_page::size_text;

const TASKS: usize = 1;
const ADD: usize = 2;
const SCHEDULED: usize = 3;
const DELAY: usize = 10;
/// Store app `i`'s switch.
const STORE: usize = 10_000;
/// How long the apps wait, seconds.
const DELAYS: [(u32, &str); 4] = [(0, "At once"), (10, "10 s"), (30, "30 s"), (60, "1 min")];
/// Entry `i`'s switch is `SWITCH + i`.
const SWITCH: usize = 100;

const LOCATIONS: [Location; 5] = [
    Location::UserRun,
    Location::UserFolder,
    Location::MachineRun,
    Location::MachineRun32,
    Location::CommonFolder,
];

/// What programs use now: private memory, and processor time since they started (100 ns).
type Costs = HashMap<String, (u64, u64)>;

enum Msg {
    List(Entries),
    Costs(Costs),
    Store(Vec<(StoreTask, String)>),
    Added(Option<PathBuf>),
    Done(Note),
}

/// One of them: its program (what a shortcut points to), who made that, and the file whose
/// icon it shows, if it is there.
struct Started {
    entry: Entry,
    program: String,
    about: String,
    icon: Option<String>,
}

type Entries = Vec<Started>;

pub struct StartupPage {
    /// `None`: not read yet.
    list: Option<Entries>,
    store: Vec<(StoreTask, String)>,
    costs: Costs,
    worker: Worker<Msg>,
}

/// What every program that runs costs, by its path in lowercase.
fn costs() -> Costs {
    let mut out = Costs::new();
    for pid in procs::ids().unwrap_or_default() {
        let Some(p) = procs::Proc::open(pid) else {
            continue;
        };
        if let (Some(path), Some(m), Some(t)) = (p.image_path(), p.memory(), p.times()) {
            let c = out.entry(path.to_lowercase()).or_default();
            c.0 += m.0;
            c.1 += t.1;
        }
    }
    out
}

/// The Store apps that may start, with their names.
fn store() -> Vec<(StoreTask, String)> {
    let tasks = startup::store_tasks();
    if tasks.is_empty() {
        return Vec::new();
    }
    let apps = packages::list().unwrap_or_default();
    let name = |t: &StoreTask| Some(apps.iter().find(|a| a.family == t.family)?.name.clone());
    tasks
        .into_iter()
        .filter_map(|t| name(&t).map(|n| (t, n)))
        .collect()
}

fn cost_text((memory, time): (u64, u64)) -> String {
    let s = time as f64 / 1e7;
    let took = match s {
        s if s < 10.0 => format!("{s:.1} s"),
        s if s < 600.0 => format!("{s:.0} s"),
        s => format!("{:.0} min", s / 60.0),
    };
    format!(
        "Running: {} of memory, {took} of processor time so far",
        size_text(memory)
    )
}

/// Its program, and who made it and where it is.
fn about(e: &Entry) -> (String, String) {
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
    let text = match process::file_company(&program) {
        Some(c) => format!("{c} \u{B7} {program}"),
        None => program.clone(),
    };
    (program, text)
}

/// Worker threads only: programs may be on another PC, which may not answer.
fn entries() -> Entries {
    let mut list: Entries = startup::list()
        .into_iter()
        .map(|entry| {
            let (program, about) = about(&entry);
            Started {
                icon: entry.program.clone().filter(|p| Path::new(p).is_file()),
                entry,
                program,
                about,
            }
        })
        .collect();
    list.sort_by_key(|s| (s.entry.location.all_users(), s.entry.name.to_lowercase()));
    list
}

impl StartupPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            list: None,
            store: Vec::new(),
            costs: Costs::new(),
            worker: Worker::new(win),
        };
        p.refresh();
        p.take();
        p
    }

    fn read_list(&mut self) {
        self.worker.then(|r| r.send(Msg::List(entries())));
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::List(l) => self.list = Some(l),
                Msg::Costs(c) => self.costs = c,
                Msg::Store(s) => self.store = s,
                Msg::Added(None) => {}
                Msg::Added(Some(p)) => {
                    note = add(&p);
                    self.read_list();
                }
                Msg::Done(n) => {
                    note = n;
                    self.read_list();
                }
            }
        }
        note
    }
}

/// Makes a program start when this user signs in.
fn add(p: &Path) -> Note {
    let name = p.file_stem()?.to_string_lossy().into_owned();
    if startup::user_run(&name).is_some() {
        return Some((format!("{name} starts already"), false));
    }
    let command = format!("\"{}\"", p.to_string_lossy());
    Some(match startup::set_user_run(&name, Some(&command)) {
        Ok(()) => (format!("{name} starts when you sign in"), false),
        Err(e) => (format!("Not added: {}", e.message()), true),
    })
}

impl Source for StartupPage {
    fn refresh(&mut self) {
        self.worker.run(|r| {
            r.send(Msg::List(entries()));
            r.send(Msg::Costs(costs()));
            r.send(Msg::Store(store()));
        });
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    // Choosing a program to add.
    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        let Some(list) = &self.list else {
            return Vec::new(); // in a moment
        };
        let rows = |everyone: bool| -> Vec<Row> {
            let all = list.iter().enumerate();
            all.filter(|(_, s)| s.entry.location.all_users() == everyone)
                .map(|(i, s)| {
                    let e = &s.entry;
                    let glyph = match e.location {
                        Location::UserFolder | Location::CommonFolder => '\u{E8B7}',
                        _ => '\u{ECAA}',
                    };
                    let cost = self.costs.get(&s.program.to_lowercase());
                    Row::new(glyph, &e.name, s.about.clone())
                        .detail(cost.map(|c| cost_text(*c)).unwrap_or_default())
                        .icon(s.icon.clone())
                        .switched(e.enabled, SWITCH + i)
                })
                .collect()
        };
        let on = list.iter().filter(|s| s.entry.enabled).count();
        let mut groups = vec![Group::default().about(format!(
            "{on} of {} start when you sign in. Turning one off leaves the app as it is: it \
             just doesn't start by itself.",
            list.len()
        ))];
        let (own, all) = (rows(false), rows(true));
        if !own.is_empty() {
            groups.push(Group::new("For you", own));
        }
        if !all.is_empty() {
            groups.push(Group::new("For everyone on this PC", all).asks());
        }
        if !self.store.is_empty() {
            let rows = self.store.iter().enumerate().map(|(i, (t, name))| {
                let sub = match t.fixed {
                    true => "An administrator's policy decides",
                    false => "A Store app",
                };
                let row = Row::new('\u{E719}', name, sub);
                match t.fixed {
                    true => row,
                    false => row.switched(t.enabled, STORE + i),
                }
            });
            groups.push(Group::new("From the Store", rows.collect()));
        }
        let mut more = Vec::new();
        // Windows starts them where Explorer runs.
        if !session::explorer_running() {
            let now = Settings::load().startup_delay;
            let choices = DELAYS.iter().enumerate();
            more.push(
                Row::new(
                    '\u{E823}',
                    "Start them",
                    "After signing in; when they wait, the desktop is there sooner",
                )
                .with(
                    choices
                        .map(|(i, (s, l))| choice(*l, now == *s, DELAY + i))
                        .collect(),
                ),
            );
        }
        for (glyph, title, sub, label, id) in [
            (
                '\u{E710}',
                "Add a program",
                "It starts when you sign in",
                "Choose\u{2026}",
                ADD,
            ),
            (
                '\u{E823}',
                "Scheduled tasks",
                "Some programs start by them instead; Manage shows them",
                "Open Manage",
                SCHEDULED,
            ),
            (
                '\u{E9D9}',
                "What runs now",
                "Tasks shows it, with what each uses",
                "Open Tasks",
                TASKS,
            ),
        ] {
            more.push(Row::new(glyph, title, sub).with(vec![button(label, id)]));
        }
        groups.push(Group::new("More", more));
        groups
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        match id {
            TASKS => return crate::open_ours("crowshell-tasks.exe"),
            SCHEDULED => {
                let exe = std::env::current_exe().ok()?;
                let exe = exe.parent()?.join("crowshell-manage.exe");
                let r = crow_win32::shell::run(&exe.to_string_lossy(), "schedule");
                return r
                    .err()
                    .map(|e| (format!("Can't start it: {}", e.message()), true));
            }
            ADD => {
                let picker = Picker {
                    what: Pick::File,
                    title: "Choose a program".into(),
                    filters: vec![("Programs".into(), "*.exe".into())],
                    ..Default::default()
                };
                self.worker.then(move |r| {
                    let v = filesapp::pick(&picker).unwrap_or_default();
                    r.send(Msg::Added(v.into_iter().next()));
                });
                return None;
            }
            id if id >= STORE => {
                let (t, _) = self.store.get_mut(id - STORE)?;
                let r = startup::set_store_task(t, !t.enabled);
                if r.is_ok() {
                    t.enabled = !t.enabled;
                }
                return r
                    .err()
                    .map(|e| (format!("Not changed: {}", e.message()), true));
            }
            id if (DELAY..DELAY + DELAYS.len()).contains(&id) => {
                let mut s = Settings::load();
                s.startup_delay = DELAYS[id - DELAY].0;
                return s.save().err().map(|e| (format!("Not saved: {e}"), true));
            }
            _ => {}
        }
        let at = id.checked_sub(SWITCH)?;
        let e = self.list.as_ref()?.get(at)?.entry.clone();
        let on = !e.enabled;
        if e.location.all_users() && !elevated::already() {
            self.worker.then(move |r| {
                let args = format!(
                    "--startup {} {} {}",
                    e.location as usize,
                    elevated::word(&e.name),
                    if on { "on" } else { "off" }
                );
                let done = elevated::this()
                    .and_then(|p| elevated::run(&p, &args))
                    .and_then(elevated::error_of);
                r.send(Msg::Done(match done {
                    Ok(()) => None,
                    Err(e) if elevated::cancelled(&e) => {
                        Some(("Nothing was changed".into(), false))
                    }
                    Err(e) => Some((format!("Not changed: {}", e.message()), true)),
                }));
            });
            return None;
        }
        let r = startup::set_enabled(&e, on);
        if r.is_ok()
            && let Some(s) = self.list.as_mut().and_then(|l| l.get_mut(at))
        {
            s.entry.enabled = on;
        }
        self.read_list();
        r.err()
            .map(|x| (format!("{} was not changed: {}", e.name, x.message()), true))
    }
}

/// `--startup LOCATION NAME on|off`, run elevated: the exit code. Only entries there are.
pub fn command(location: &str, name: &str, to: &str) -> u32 {
    let location = location.parse::<usize>().ok();
    let location = location.and_then(|n| LOCATIONS.into_iter().find(|l| *l as usize == n));
    let (Some(location), Some(name)) = (location, elevated::unword(name)) else {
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
    fn only_entries_there_are() {
        for (i, l) in LOCATIONS.iter().enumerate() {
            assert!(LOCATIONS[..i].iter().all(|o| *o as usize != *l as usize));
        }
        assert_eq!(command("77", "61", "off"), 87);
        assert_eq!(command("0", "zz", "off"), 87);
    }

    #[test]
    fn costs_in_words() {
        let t = cost_text((200 << 20, 32_000_000));
        assert_eq!(
            t,
            "Running: 200 MB of memory, 3.2 s of processor time so far"
        );
    }
}
