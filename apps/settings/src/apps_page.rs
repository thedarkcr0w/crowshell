//! Settings > Apps: the programs (Uninstall registry keys) and Store apps (packages) of this
//! PC, searchable and sortable, and removing one behind a second click: with the publisher's
//! uninstaller, or by Windows itself for a Store app.

use std::path::Path;
use std::time::{Duration, Instant};

use crow_render::Renderer;
use crow_ui::table::{Col, Key, Pane, Row, Table};
use crow_win32::Win;
use crow_win32::installed::{self, Program};
use crow_win32::packages::{self, App};

use crate::page::{Note, Worker};

/// A second click on Uninstall within this time starts the uninstaller.
const CONFIRM: Duration = Duration::from_secs(4);

pub enum Action {
    Uninstall(Program),
    OpenLocation(String),
    /// Windows' own window of features to turn on and off.
    Features,
    /// The first Uninstall click: asks for a second one.
    Armed,
    /// A Store app is being removed.
    Removing(String),
}

enum Msg {
    Read(Vec<App>),
    Removed(String, Result<(), String>),
}

#[derive(Clone)]
enum Item {
    Program(Program),
    Store(App),
}

pub struct AppsPage {
    pub table: Table,
    list: Vec<Program>,
    store: Vec<App>,
    worker: Worker<Msg>,
    armed: Option<(String, Instant)>,
}

fn row_key(p: &Program) -> String {
    format!("{:?}:{}", p.scope, p.key)
}

fn store_key(a: &App) -> String {
    format!("store:{}", a.full_name)
}

fn date(d: &str) -> String {
    // YYYYMMDD -> YYYY-MM-DD
    format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8])
}

fn size(b: u64) -> String {
    let mb = b as f64 / 1_048_576.0;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else if mb >= 1.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{:.0} KB", b as f64 / 1024.0)
    }
}

/// Reads the Store apps.
fn read() -> Msg {
    Msg::Read(packages::list().unwrap_or_default())
}

impl AppsPage {
    pub fn open(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        let col = |title, width, right, desc_first| Col {
            title,
            width,
            right,
            desc_first,
        };
        let mut table = Table::new(
            r,
            vec![
                col("Name", 0.0, false, false),
                col("Publisher", 200.0, false, false),
                col("Version", 120.0, false, false),
                col("Size", 90.0, true, true),
                col("Installed", 110.0, false, true),
            ],
            0,
            false,
        )?;
        table.icon_column = true;
        let mut p = Self {
            table,
            list: Vec::new(),
            store: Vec::new(),
            worker: Worker::new(win),
            armed: None,
        };
        p.refresh();
        p.woke(); // without a window it is there already
        Ok(p)
    }

    pub fn refresh(&mut self) {
        self.list = installed::list();
        self.worker.run(|r| r.send(read()));
        self.show();
    }

    /// The worker has something.
    pub fn woke(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(v) => self.store = v,
                Msg::Removed(name, Ok(())) => note = Some((format!("{name} was removed"), false)),
                Msg::Removed(name, Err(e)) => {
                    note = Some((format!("{name} was not removed: {e}"), true));
                }
            }
        }
        self.show();
        note
    }

    fn show(&mut self) {
        let programs = self.list.iter().map(|p| Row {
            key: row_key(p),
            cells: vec![
                p.name.clone(),
                p.publisher.clone(),
                p.version.clone(),
                p.size.map(size).unwrap_or_default(),
                p.install_date.as_deref().map(date).unwrap_or_default(),
            ],
            sort: vec![
                Key::Text(p.name.to_lowercase()),
                Key::Text(p.publisher.to_lowercase()),
                Key::Text(p.version.clone()),
                Key::Num(p.size.unwrap_or(0) as i64),
                Key::Text(p.install_date.clone().unwrap_or_default()),
            ],
            dot: None,
            search: format!("{} {}", p.name.to_lowercase(), p.publisher.to_lowercase()),
            icon: p.icon.clone().filter(|i| Path::new(i).exists()),
        });
        let store = self.store.iter().map(|a| Row {
            key: store_key(a),
            cells: vec![
                a.name.clone(),
                a.publisher.clone(),
                a.version.clone(),
                String::new(),
                a.installed.as_deref().map(date).unwrap_or_default(),
            ],
            sort: vec![
                Key::Text(a.name.to_lowercase()),
                Key::Text(a.publisher.to_lowercase()),
                Key::Text(a.version.clone()),
                Key::Num(0),
                Key::Text(a.installed.clone().unwrap_or_default()),
            ],
            dot: None,
            search: format!(
                "{} {} store",
                a.name.to_lowercase(),
                a.publisher.to_lowercase()
            ),
            icon: a.logo.clone(),
        });
        self.table.set_rows(programs.chain(store).collect());
    }

    fn selected(&self) -> Option<Item> {
        let k = self.table.selected.as_ref()?;
        let program = self.list.iter().find(|p| &row_key(p) == k);
        let store = self.store.iter().find(|a| &store_key(a) == k);
        match (program, store) {
            (Some(p), _) => Some(Item::Program(p.clone())),
            (_, Some(a)) => Some(Item::Store(a.clone())),
            _ => None,
        }
    }

    fn armed_for(&self, key: &str) -> bool {
        self.armed
            .as_ref()
            .is_some_and(|(k, t)| k == key && t.elapsed() < CONFIRM)
    }

    /// Whether this is the second click on the app's Uninstall.
    fn arm(&mut self, key: String) -> bool {
        if self.armed_for(&key) {
            self.armed = None;
            return true;
        }
        self.armed = Some((key, Instant::now()));
        false
    }

    fn uninstall_label(&self, key: &str) -> String {
        match self.armed_for(key) {
            true => "Click again to uninstall".to_string(),
            false => "Uninstall".to_string(),
        }
    }

    pub fn pane(&self) -> Option<Pane> {
        match self.selected()? {
            Item::Program(p) => Some(self.program_pane(&p)),
            Item::Store(a) => Some(self.store_pane(&a)),
        }
    }

    fn store_pane(&self, a: &App) -> Pane {
        let mut facts = vec![("Version", a.version.clone())];
        if let Some(d) = &a.installed {
            facts.push(("Installed", date(d)));
        }
        facts.push(("Installed for", "This user".into()));
        if let Some(l) = &a.location {
            facts.push(("Location", l.clone()));
        }
        Pane {
            title: a.name.clone(),
            subtitle: a.publisher.clone(),
            facts,
            body: Some("An app from the Store. Windows removes it, and what it saved.".into()),
            actions: vec![self.uninstall_label(&store_key(a))],
        }
    }

    fn program_pane(&self, p: &Program) -> Pane {
        let mut facts = Vec::new();
        if !p.publisher.is_empty() {
            facts.push(("Publisher", p.publisher.clone()));
        }
        if !p.version.is_empty() {
            facts.push(("Version", p.version.clone()));
        }
        if let Some(d) = &p.install_date {
            facts.push(("Installed", date(d)));
        }
        facts.push((
            "Size",
            p.size
                .map(size)
                .unwrap_or_else(|| "Not recorded by the installer".into()),
        ));
        facts.push(("Installed for", p.scope.label().into()));
        if let Some(l) = p.location.as_ref().filter(|l| !l.is_empty()) {
            facts.push(("Location", l.clone()));
        }
        let mut actions = Vec::new();
        if p.uninstall.is_some() && !p.no_remove {
            actions.push(self.uninstall_label(&row_key(p)));
        }
        if p.location.as_ref().is_some_and(|l| Path::new(l).is_dir()) {
            actions.push("Open install folder".to_string());
        }
        actions.push("Windows features".to_string());
        let body = if p.no_remove {
            Some("The publisher does not allow removing this program from here.".into())
        } else if p.uninstall.is_none() {
            Some("This program did not register an uninstaller.".into())
        } else {
            Some(
                "Uninstall starts the program's own uninstaller, which may ask for permission."
                    .into(),
            )
        };
        Pane {
            title: p.name.clone(),
            subtitle: p.publisher.clone(),
            facts,
            body,
            actions,
        }
    }

    /// The pane's button `i`. Uninstall needs a second click within [`CONFIRM`].
    pub fn action(&mut self, i: usize) -> Option<Action> {
        let p = match self.selected()? {
            Item::Program(p) => p,
            Item::Store(a) => {
                if !self.arm(store_key(&a)) {
                    return Some(Action::Armed);
                }
                let name = a.name.clone();
                self.worker.then(move |r| {
                    let done = packages::remove(&a.full_name);
                    r.send(read());
                    r.send(Msg::Removed(a.name, done));
                });
                return Some(Action::Removing(name));
            }
        };
        let mut labels = Vec::new();
        if p.uninstall.is_some() && !p.no_remove {
            labels.push(0);
        }
        if p.location.as_ref().is_some_and(|l| Path::new(l).is_dir()) {
            labels.push(1);
        }
        labels.push(2);
        match labels.get(i)? {
            0 if self.arm(row_key(&p)) => Some(Action::Uninstall(p)),
            0 => Some(Action::Armed),
            1 => p.location.map(Action::OpenLocation),
            _ => Some(Action::Features),
        }
    }

    pub fn footer(&self) -> String {
        let total: u64 = self.list.iter().filter_map(|p| p.size).sum();
        format!(
            "{} programs, {} of them from the Store · {} recorded by their installers · type to search",
            self.table.total(),
            self.store.len(),
            size(total)
        )
    }
}
