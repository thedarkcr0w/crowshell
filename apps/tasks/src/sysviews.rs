//! The Services and Startup views: rows and detail panes on top of [`Table`].

use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use crow_render::{Color, Renderer};
use crow_theme::{AMBER, FAINT, GREEN, PURPLE, RED};
use crow_win32::services::{self, StartType, State};
use crow_win32::startup;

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
    OpenConsole,
}

pub struct ServicesView {
    pub table: Table,
    list: Vec<services::Service>,
    /// Configuration by service name; `None` when it could not be read.
    configs: HashMap<String, Option<services::Config>>,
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
            error: None,
            cost_ms: 0.0,
        };
        v.refresh();
        Ok(v)
    }

    /// Re-reads states (cheap: one call); configurations are read once per service.
    pub fn refresh(&mut self) {
        let t0 = Instant::now();
        match services::list() {
            Ok(l) => {
                self.list = l;
                self.error = None;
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
        let mut actions = Vec::new();
        if s.pid != 0 {
            actions.push("Go to process".to_string());
        }
        actions.push("Open Services console".to_string());
        Some(Pane {
            title: s.display.clone(),
            subtitle: s.name.clone(),
            facts,
            body: cfg.and_then(|c| c.description.clone()),
            actions,
        })
    }

    pub fn action(&self, i: usize) -> Option<ServiceAction> {
        let s = self.selected()?;
        match (s.pid != 0, i) {
            (true, 0) => Some(ServiceAction::GoToProcess(s.pid)),
            (true, 1) | (false, 0) => Some(ServiceAction::OpenConsole),
            _ => None,
        }
    }

    pub fn footer(&self) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        format!(
            "{} services · {} running · read in {:.1} ms · read-only: start and stop services in the Services console",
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
    descriptions: HashMap<String, Option<String>>,
    publishers: HashMap<String, Option<String>>,
    pub cost_ms: f32,
}

/// Whether the program exists: `Some(true/false)` for a full path, `None` when the command
/// names a program found through PATH (cannot be told without searching).
fn exists(program: Option<&str>) -> Option<bool> {
    let p = Path::new(program?);
    p.is_absolute().then(|| p.exists())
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
            descriptions: HashMap::new(),
            publishers: HashMap::new(),
            cost_ms: 0.0,
        };
        v.refresh();
        Ok(v)
    }

    pub fn refresh(&mut self) {
        let t0 = Instant::now();
        self.list = startup::list();
        let rows = self
            .list
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let desc = e
                    .program
                    .as_ref()
                    .filter(|p| Path::new(p).is_file())
                    .and_then(|p| {
                        self.descriptions
                            .entry(p.to_lowercase())
                            .or_insert_with(|| crow_win32::process::file_description(p))
                            .clone()
                    })
                    .unwrap_or_default();
                let publisher = e
                    .program
                    .as_ref()
                    .filter(|p| Path::new(p).is_file())
                    .and_then(|p| {
                        self.publishers
                            .entry(p.to_lowercase())
                            .or_insert_with(|| crow_win32::process::file_company(p))
                            .clone()
                    })
                    .unwrap_or_default();
                let ok = exists(e.program.as_deref());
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
        self.cost_ms = t0.elapsed().as_secs_f32() * 1000.0;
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
        if let Some(Some(d)) = e
            .program
            .as_ref()
            .map(|p| self.descriptions.get(&p.to_lowercase()).cloned().flatten())
        {
            facts.push(("Description", d));
        }
        if let Some(Some(p)) = e
            .program
            .as_ref()
            .map(|p| self.publishers.get(&p.to_lowercase()).cloned().flatten())
        {
            facts.push(("Publisher", p));
        }
        facts.push((
            "Status",
            match exists(e.program.as_deref()) {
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
        if exists(e.program.as_deref()) == Some(true) {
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
        let has_file = exists(e.program.as_deref()) == Some(true);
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
            .filter(|e| exists(e.program.as_deref()) == Some(false))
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
