//! The Services and Startup views: rows and detail panes on top of [`Table`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crow_render::{Color, Renderer};
use crow_theme::{AMBER, FAINT, GREEN, PURPLE, RED};
use crow_win32::inputprefs::rest_of_double_click;
use crow_win32::services::{self, StartType, State};
use crow_win32::{Win, elevated, elevation, startup};

use crate::away;
use crow_ui::doing::Doing;
use crow_ui::table::{Col, Key, Pane, Row, Table};

fn col(title: &'static str, width: f32, right: bool, desc_first: bool) -> Col {
    Col {
        title,
        width,
        right,
        desc_first,
    }
}

// --- Services --------------------------------------------------------------------------------

pub enum ServiceAction {
    GoToProcess(u32),
    /// Something is being done, or asked: what to say, if anything.
    Said(Option<String>),
}

/// A button of a service's pane.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Do {
    Go,
    Start,
    Stop,
    Restart,
    /// Shows the ways it can start instead of the other buttons.
    Types,
    Type(StartType),
    Back,
}

/// The ways a service can start.
const TYPES: [StartType; 4] = [
    StartType::Automatic,
    StartType::AutomaticDelayed,
    StartType::Manual,
    StartType::Disabled,
];

/// What the PC does not run without: these stay as they are.
const NEEDED: [&str; 14] = [
    "rpcss",
    "dcomlaunch",
    "rpceptmapper",
    "lsm",
    "samss",
    "plugplay",
    "power",
    "brokerinfrastructure",
    "coremessagingregistrar",
    "systemeventsbroker",
    "profsvc",
    "gpsvc",
    "schedule",
    "eventlog",
];

/// A second click within this time does it.
const CONFIRM: Duration = Duration::from_secs(4);

/// Words for what [`command`] can do.
fn word(d: Do) -> Option<&'static str> {
    Some(match d {
        Do::Start => "start",
        Do::Stop => "stop",
        Do::Restart => "restart",
        Do::Type(StartType::Automatic) => "automatic",
        Do::Type(StartType::AutomaticDelayed) => "delayed",
        Do::Type(StartType::Manual) => "manual",
        Do::Type(StartType::Disabled) => "disabled",
        _ => return None,
    })
}

/// Does `what` to the service `name`: blocks until it has stopped or begun to start.
fn change(name: &str, what: &str) -> crow_win32::Result<()> {
    if NEEDED.contains(&name.to_lowercase().as_str()) && what != "start" {
        return Err(crow_win32::Error::empty());
    }
    match what {
        "start" => services::start(name),
        "stop" => services::stop(name),
        "restart" => {
            // Those that stopped with it come back with it.
            let others = services::needed_by(name);
            let done = services::stop(name).and_then(|()| services::start(name));
            // Also those that had stopped already when another would not.
            for o in others.iter().rev() {
                let _ = services::start(o);
            }
            done
        }
        "automatic" => services::set_start(name, StartType::Automatic),
        "delayed" => services::set_start(name, StartType::AutomaticDelayed),
        "manual" => services::set_start(name, StartType::Manual),
        "disabled" => services::set_start(name, StartType::Disabled),
        _ => Err(crow_win32::Error::empty()),
    }
}

/// `--service NAME WHAT`, run elevated: the exit code. Only services there are.
pub fn command(name: &str, what: &str) -> u32 {
    let there = services::list().is_ok_and(|l| l.iter().any(|s| s.name == name));
    if !there || name.contains('"') {
        return 1060; // ERROR_SERVICE_DOES_NOT_EXIST
    }
    elevated::code_of(&change(name, what))
}

/// Does it from a worker, with administrator rights when it needs them.
fn change_as_needed(name: &str, what: &str) -> crow_win32::Result<()> {
    match change(name, what) {
        Err(e) if elevation::denied(&e) && !elevation::elevated() => {
            let args = format!("--service \"{name}\" {what}");
            elevated::this()
                .and_then(|p| elevated::run(&p, &args))
                .and_then(elevated::error_of)
        }
        r => r,
    }
}

pub struct ServicesView {
    pub table: Table,
    list: Vec<services::Service>,
    /// Configuration by service name; `None` when it could not be read.
    configs: HashMap<String, Option<services::Config>>,
    /// The running services that need the one that is selected.
    needed_by: RefCell<(String, Vec<String>)>,
    /// The ways to start are shown for this one.
    types: Option<String>,
    armed: Option<(Do, String, Instant)>,
    /// The service being changed, and how that went.
    changing: Option<(String, Receiver<String>)>,
    pub error: Option<String>,
    /// Time to read the list (and configurations the first time), for the footer.
    pub cost_ms: f32,
}

fn state_rank(s: State) -> i64 {
    match s {
        State::Running => 0,
        State::Starting | State::Stopping | State::Resuming | State::Pausing => 1,
        State::Paused => 2,
        State::Stopped => 3,
        State::Other(_) => 4,
    }
}

fn start_rank(s: Option<StartType>) -> i64 {
    match s {
        Some(StartType::Boot | StartType::System) => 0,
        Some(StartType::Automatic) => 1,
        Some(StartType::AutomaticDelayed) => 2,
        Some(StartType::Manual) => 3,
        Some(StartType::Disabled) => 4,
        Some(StartType::Other(_)) | None => 5,
    }
}

fn state_color(s: State) -> Color {
    match s {
        State::Running => GREEN,
        State::Paused => PURPLE,
        State::Stopped | State::Other(_) => FAINT,
        _ => AMBER,
    }
}

impl ServicesView {
    pub fn open(r: &Renderer) -> crow_render::Result<Self> {
        let table = Table::new(
            r,
            vec![
                col("Name", 0.0, false, false),
                col("Status", 110.0, false, false),
                col("Startup type", 170.0, false, false),
                col("PID", 80.0, true, true),
                col("Service", 180.0, false, false),
            ],
            1,
            false,
        )?;
        let mut v = Self {
            table,
            list: Vec::new(),
            configs: HashMap::new(),
            needed_by: Default::default(),
            types: None,
            armed: None,
            changing: None,
            error: None,
            cost_ms: 0.0,
        };
        v.refresh();
        Ok(v)
    }

    /// What was asked for is done: what to say.
    pub fn done(&mut self) -> Option<String> {
        let (name, rx) = self.changing.as_ref()?;
        let said = rx.try_recv().ok()?;
        // Its configuration is read again, with everything else.
        self.configs.remove(name);
        self.changing = None;
        self.needed_by.replace(Default::default());
        self.list.clear();
        self.refresh();
        Some(said)
    }

    /// Re-reads states (cheap: one call); configurations are read once per service.
    pub fn refresh(&mut self) {
        let t0 = Instant::now();
        match services::list() {
            Ok(l) => {
                self.error = None;
                if l == self.list {
                    self.cost_ms = t0.elapsed().as_secs_f32() * 1000.0;
                    return; // the rows are as they were
                }
                self.list = l;
            }
            Err(e) => {
                self.error = Some(format!("Can't list services: {}", e.message()));
            }
        }
        for s in &self.list {
            if !self.configs.contains_key(&s.name) {
                self.configs
                    .insert(s.name.clone(), services::config(&s.name).ok());
            }
        }
        let rows = self
            .list
            .iter()
            .map(|s| {
                let cfg = self.configs.get(&s.name).and_then(|c| c.as_ref());
                let start = cfg.and_then(|c| c.start);
                Row {
                    key: s.name.clone(),
                    cells: vec![
                        s.display.clone(),
                        s.state.label().into(),
                        start.map_or("Not readable", |t| t.label()).into(),
                        if s.pid == 0 {
                            String::new()
                        } else {
                            s.pid.to_string()
                        },
                        s.name.clone(),
                    ],
                    sort: vec![
                        Key::Text(s.display.to_lowercase()),
                        Key::Num(state_rank(s.state)),
                        Key::Num(start_rank(start)),
                        Key::Num(s.pid as i64),
                        Key::Text(s.name.to_lowercase()),
                    ],
                    dot: Some(state_color(s.state)),
                    search: format!(
                        "{} {} {} {}",
                        s.display.to_lowercase(),
                        s.name.to_lowercase(),
                        s.pid,
                        cfg.and_then(|c| c.description.as_deref())
                            .unwrap_or("")
                            .to_lowercase()
                    ),
                    icon: None,
                }
            })
            .collect();
        self.table.set_rows(rows);
        self.cost_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }

    fn selected(&self) -> Option<&services::Service> {
        let k = self.table.selected.as_ref()?;
        self.list.iter().find(|s| &s.name == k)
    }

    pub fn running(&self) -> usize {
        self.list
            .iter()
            .filter(|s| s.state == State::Running)
            .count()
    }

    /// The pane of the selected service. `process` names a PID's executable.
    pub fn pane(&self, process: &dyn Fn(u32) -> Option<String>) -> Option<Pane> {
        let s = self.selected()?;
        let cfg = self.configs.get(&s.name).and_then(|c| c.as_ref());
        let not_readable = || "Not readable (access denied)".to_string();
        let mut facts = vec![
            ("Status", s.state.label().to_string()),
            (
                "Startup type",
                cfg.and_then(|c| c.start)
                    .map_or_else(not_readable, |t| t.label().to_string()),
            ),
        ];
        if s.pid != 0 {
            let others = self
                .list
                .iter()
                .filter(|o| o.pid == s.pid && o.name != s.name)
                .count();
            let exe = process(s.pid).unwrap_or_else(|| "process".into());
            let mut p = format!("{exe} · PID {}", s.pid);
            if others > 0 {
                p.push_str(&format!(
                    " · shared with {others} other service{}",
                    if others == 1 { "" } else { "s" }
                ));
            }
            facts.push(("Process", p));
        }
        facts.push((
            "Log on as",
            cfg.and_then(|c| c.account.clone())
                .unwrap_or_else(not_readable),
        ));
        facts.push((
            "Path",
            cfg.and_then(|c| c.binary.clone())
                .unwrap_or_else(not_readable),
        ));
        if let Some(c) = cfg
            && !c.dependencies.is_empty()
        {
            facts.push(("Depends on", c.dependencies.join(", ")));
        }
        let needed = self.needed_by(&s.name);
        if !needed.is_empty() {
            facts.push(("Needed by", needed.join(", ")));
        }
        let start = cfg.and_then(|c| c.start);
        let actions = self
            .buttons(s)
            .iter()
            .map(|d| self.label(*d, s, start))
            .collect();
        Some(Pane {
            title: s.display.clone(),
            subtitle: s.name.clone(),
            facts,
            body: cfg.and_then(|c| c.description.clone()),
            actions,
        })
    }

    /// The running services that would stop with this one.
    fn needed_by(&self, name: &str) -> Vec<String> {
        let mut known = self.needed_by.borrow_mut();
        if known.0 != name {
            let mut by = services::needed_by(name);
            for b in &mut by {
                if let Some(s) = self.list.iter().find(|s| s.name == *b) {
                    b.clone_from(&s.display);
                }
            }
            *known = (name.to_string(), by);
        }
        known.1.clone()
    }

    fn buttons(&self, s: &services::Service) -> Vec<Do> {
        let mut v = Vec::new();
        if self.changing.is_some() {
            return v;
        }
        if self.types.as_ref() == Some(&s.name) {
            v.extend(TYPES.map(Do::Type));
            v.push(Do::Back);
            return v;
        }
        let needed = NEEDED.contains(&s.name.to_lowercase().as_str());
        match s.state {
            State::Stopped => v.push(Do::Start),
            State::Running | State::Paused if !needed => v.extend([Do::Stop, Do::Restart]),
            _ => {}
        }
        if !needed {
            v.push(Do::Types);
        }
        if s.pid != 0 {
            v.push(Do::Go);
        }
        v
    }

    fn label(&self, d: Do, s: &services::Service, start: Option<StartType>) -> String {
        let armed = self
            .armed
            .as_ref()
            .is_some_and(|(a, n, t)| *a == d && *n == s.name && t.elapsed() < CONFIRM);
        let others = match d {
            Do::Stop | Do::Restart => self.needed_by(&s.name).len(),
            _ => 0,
        };
        match d {
            _ if armed && others > 0 => format!("Click again: {others} others stop too"),
            _ if armed => "Click again".into(),
            Do::Go => "Go to process".into(),
            Do::Start => "Start".into(),
            Do::Stop => "Stop".into(),
            Do::Restart => "Restart".into(),
            Do::Types => "Change the startup type".into(),
            Do::Type(t) if start == Some(t) => format!("\u{2713}  {}", t.label()),
            Do::Type(t) => t.label().into(),
            Do::Back => "Back".into(),
        }
    }

    /// Button `i` of the pane was clicked. Changes happen on a thread, which posts `message`
    /// to the window when [`Self::done`] has something.
    pub fn action(&mut self, i: usize, win: Win, message: u32) -> Option<ServiceAction> {
        let s = self.selected()?.clone();
        let d = *self.buttons(&s).get(i)?;
        match d {
            Do::Go => return Some(ServiceAction::GoToProcess(s.pid)),
            Do::Types => {
                self.types = Some(s.name);
                return Some(ServiceAction::Said(None));
            }
            Do::Back => {
                self.types = None;
                return Some(ServiceAction::Said(None));
            }
            // What other things may miss is asked for twice.
            Do::Stop | Do::Restart | Do::Type(StartType::Disabled) => {
                let again = self.armed.take().is_some_and(|(a, n, t)| {
                    let second = !rest_of_double_click(t);
                    a == d && n == s.name && t.elapsed() < CONFIRM && second
                });
                if !again {
                    self.armed = Some((d, s.name, Instant::now()));
                    return Some(ServiceAction::Said(None));
                }
            }
            _ => {}
        }
        let what = word(d)?;
        let (tx, rx) = channel();
        let (name, display) = (s.name.clone(), s.display.clone());
        let doing = Doing::begin();
        let thread = std::thread::Builder::new()
            .name("tasks-service".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                let said = match change_as_needed(&name, what) {
                    Ok(()) => match d {
                        Do::Type(t) => format!("{display} starts: {}", t.label()),
                        Do::Stop => format!("{display} was stopped"),
                        _ => format!("{display} was started"),
                    },
                    Err(e) if elevated::cancelled(&e) => "Nothing was changed".into(),
                    Err(e) => format!("{display}: it didn't work: {}", e.message().trim_end()),
                };
                let _ = tx.send(said);
                win.post(message, 0, 0);
                drop(doing);
            });
        if thread.is_err() {
            return None;
        }
        self.types = None;
        self.changing = Some((s.name, rx));
        Some(ServiceAction::Said(Some(format!(
            "Changing {}\u{2026}",
            s.display
        ))))
    }

    pub fn footer(&self) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        format!(
            "{} services · {} running · read in {:.1} ms",
            self.table.total(),
            self.running(),
            self.cost_ms
        )
    }
}

// --- Startup ---------------------------------------------------------------------------------

pub enum StartupAction {
    OpenLocation(String),
    OpenSettings,
}

pub struct StartupView {
    pub table: Table,
    list: Vec<startup::Entry>,
    /// What is known of the programs, by lowercase path.
    known: HashMap<String, About>,
    pub cost_ms: f32,
}

/// What there is to know of a program's file.
#[derive(Clone, Default)]
pub struct About {
    there: bool,
    description: Option<String>,
    publisher: Option<String>,
}

impl About {
    /// Reads it; may take long on another PC's drive.
    pub fn of(path: &str) -> Self {
        let p = Path::new(path);
        let (description, publisher) = match p.is_file() {
            true => crow_win32::process::file_names(path),
            false => (None, None),
        };
        Self {
            there: p.exists(),
            description,
            publisher,
        }
    }
}

impl StartupView {
    pub fn open(r: &Renderer) -> crow_render::Result<Self> {
        let table = Table::new(
            r,
            vec![
                col("Name", 0.0, false, false),
                col("Publisher", 200.0, false, false),
                col("Status", 110.0, false, false),
                col("Location", 200.0, false, false),
                col("Scope", 100.0, false, false),
            ],
            0,
            false,
        )?;
        let mut table = table;
        table.icon_column = true;
        let mut v = Self {
            table,
            list: Vec::new(),
            known: HashMap::new(),
            cost_ms: 0.0,
        };
        v.refresh();
        Ok(v)
    }

    pub fn refresh(&mut self) {
        let t0 = Instant::now();
        self.list = startup::list();
        for p in self.list.iter().filter_map(|e| e.program.as_ref()) {
            let key = p.to_lowercase();
            if Path::new(p).is_absolute() && !away::slow(p) && !self.known.contains_key(&key) {
                self.known.insert(key, About::of(p));
            }
        }
        self.show();
        self.cost_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }

    /// The programs that have to be looked at elsewhere, on other drives.
    pub fn wanted(&self) -> Vec<String> {
        let all = self.list.iter().filter_map(|e| e.program.clone());
        all.filter(|p| Path::new(p).is_absolute() && !self.known.contains_key(&p.to_lowercase()))
            .collect()
    }

    /// What was found out of one of them.
    pub fn learn(&mut self, path: String, about: About) {
        self.known.insert(path.to_lowercase(), about);
        self.show();
    }

    fn about(&self, e: &startup::Entry) -> Option<&About> {
        self.known.get(&e.program.as_ref()?.to_lowercase())
    }

    /// Whether the program exists: `Some(true/false)` for a full path (as long as it isn't
    /// known, it does), `None` when the command names a program found through PATH (cannot be
    /// told without searching).
    fn exists(&self, e: &startup::Entry) -> Option<bool> {
        let p = Path::new(e.program.as_ref()?);
        p.is_absolute()
            .then(|| self.about(e).is_none_or(|a| a.there))
    }

    fn show(&mut self) {
        let rows = self
            .list
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let about = self.about(e).cloned().unwrap_or_default();
                let desc = about.description.unwrap_or_default();
                let publisher = about.publisher.unwrap_or_default();
                let ok = self.exists(e);
                let (status, dot, rank) = match ok {
                    _ if !e.enabled => ("Off", crow_theme::FAINT, 3),
                    Some(true) => ("On", GREEN, 0),
                    Some(false) => ("File missing", RED, 1),
                    None => ("Uses PATH", AMBER, 2),
                };
                Row {
                    key: format!("{i}:{}", e.name),
                    cells: vec![
                        e.name.clone(),
                        publisher.clone(),
                        status.into(),
                        e.location.label().into(),
                        if e.location.all_users() {
                            "All users"
                        } else {
                            "This user"
                        }
                        .into(),
                    ],
                    sort: vec![
                        Key::Text(e.name.to_lowercase()),
                        Key::Text(publisher.to_lowercase()),
                        Key::Num(rank),
                        Key::Text(e.location.label().into()),
                        Key::Num(e.location.all_users() as i64),
                    ],
                    dot: Some(dot),
                    search: format!(
                        "{} {} {} {}",
                        e.name.to_lowercase(),
                        desc.to_lowercase(),
                        publisher.to_lowercase(),
                        e.command.to_lowercase()
                    ),
                    icon: e.program.clone().filter(|_| ok == Some(true)),
                }
            })
            .collect();
        self.table.set_rows(rows);
    }

    fn selected(&self) -> Option<&startup::Entry> {
        let k = self.table.selected.as_ref()?;
        let i: usize = k.split(':').next()?.parse().ok()?;
        self.list.get(i)
    }

    pub fn pane(&self) -> Option<Pane> {
        let e = self.selected()?;
        let mut facts = vec![("Command", e.command.clone())];
        if let Some(p) = &e.program
            && p != &e.command
        {
            facts.push(("Program", p.clone()));
        }
        let about = self.about(e).cloned().unwrap_or_default();
        if let Some(d) = about.description {
            facts.push(("Description", d));
        }
        if let Some(p) = about.publisher {
            facts.push(("Publisher", p));
        }
        facts.push((
            "Status",
            match self.exists(e) {
                Some(true) => "The program exists".into(),
                Some(false) => "The program is missing: this entry does nothing".into(),
                None => "Runs a program found through PATH".into(),
            },
        ));
        let place = match e.location {
            startup::Location::UserFolder | startup::Location::CommonFolder => {
                Path::new(&e.command)
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            }
            l => l.where_text().into(),
        };
        facts.push(("Registered in", place));
        let mut actions = Vec::new();
        if self.exists(e) == Some(true) {
            actions.push("Open file location".to_string());
        }
        actions.push("Startup apps in Windows Settings".to_string());
        Some(Pane {
            title: e.name.clone(),
            subtitle: format!(
                "{} · {}",
                e.location.label(),
                if e.location.all_users() {
                    "all users"
                } else {
                    "this user"
                }
            ),
            facts,
            body: Some("Turn startup apps on or off in Windows Settings > Apps > Startup.".into()),
            actions,
        })
    }

    pub fn action(&self, i: usize) -> Option<StartupAction> {
        let e = self.selected()?;
        let has_file = self.exists(e) == Some(true);
        match (has_file, i) {
            (true, 0) => {
                let dir = Path::new(e.program.as_deref()?).parent()?;
                Some(StartupAction::OpenLocation(dir.display().to_string()))
            }
            (true, 1) | (false, 0) => Some(StartupAction::OpenSettings),
            _ => None,
        }
    }

    pub fn footer(&self) -> String {
        let missing = self
            .list
            .iter()
            .filter(|e| self.exists(e) == Some(false))
            .count();
        let mut s = format!(
            "{} startup entries from the Run keys and Startup folders · read in {:.1} ms",
            self.table.total(),
            self.cost_ms
        );
        if missing > 0 {
            s.push_str(&format!(" · {missing} point to a missing program"));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_pc_needs_stays() {
        // Refused before Windows is asked.
        for name in ["RpcSs", "rpcss", "PlugPlay"] {
            for what in ["stop", "disabled", "restart"] {
                assert!(change(name, what).is_err());
            }
        }
        assert!(change("NoSuchServiceOfOurs", "nonsense").is_err());
        assert_eq!(command("NoSuchServiceOfOurs", "start"), 1060);
        assert!(TYPES.iter().all(|t| word(Do::Type(*t)).is_some()));
    }
}
