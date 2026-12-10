//! Settings > Apps: the programs (Uninstall registry keys) and Store apps (packages) of this
//! PC, searchable and sortable, and removing one behind a second click: with the publisher's
//! uninstaller, or by Windows itself for a Store app. A program can be changed or repaired,
//! as far as its publisher allows it; a Store app closed, repaired or reset.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use crow_render::Renderer;
use crow_ui::table::{Col, Key, Pane, Row, Table};
use crow_win32::Win;
use crow_win32::inputprefs::rest_of_double_click;
use crow_win32::installed::{self, Program};
use crow_win32::packages::{self, App};

use crate::page::{Note, Worker};
use crate::storage_page::folder_size;

/// A second click on Uninstall within this time starts the uninstaller.
const CONFIRM: Duration = Duration::from_secs(4);

pub enum Action {
    Uninstall(Box<Program>),
    OpenLocation(String),
    /// The page of Windows' features.
    Features,
    /// The first click on what can't be taken back: asks for a second one.
    Armed,
    /// Something to say.
    Did(Note),
}

enum Msg {
    Programs(Vec<Program>),
    Read(Vec<App>),
    /// How large Store apps are, with what they saved.
    Sizes(Vec<(String, u64)>),
    /// What was done, to say so.
    Done(Note),
}

/// A button of the pane.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Do {
    Uninstall,
    Change,
    Repair,
    Open,
    Features,
    Close,
    RepairApp,
    Reset,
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
    /// Sizes of Store apps, by their full names.
    sizes: HashMap<String, u64>,
    armed: Option<(Do, String, Instant)>,
}

/// The programs, with the icons that are there.
fn programs() -> Vec<Program> {
    let mut v = installed::list();
    for p in &mut v {
        p.icon = p.icon.take().filter(|i| Path::new(i).exists());
    }
    v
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
            sizes: HashMap::new(),
            armed: None,
        };
        p.refresh();
        p.woke(); // without a window it is there already
        Ok(p)
    }

    pub fn refresh(&mut self) {
        // Measured once: it takes a moment.
        let known: Vec<String> = self.sizes.keys().cloned().collect();
        self.worker.run(move |r| {
            r.send(Msg::Programs(programs()));
            let apps = packages::list().unwrap_or_default();
            r.send(Msg::Read(apps.clone()));
            let new = apps.iter().filter(|a| !known.contains(&a.full_name));
            let sizes: Vec<(String, u64)> = new
                .map(|a| {
                    let own = a.location.as_ref().map(|l| folder_size(Path::new(l)));
                    let data = packages::data_folder(&a.family).map(|d| folder_size(&d));
                    (a.full_name.clone(), own.unwrap_or(0) + data.unwrap_or(0))
                })
                .collect();
            r.send(Msg::Sizes(sizes));
        });
    }

    /// The worker has something.
    pub fn woke(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Programs(v) => self.list = v,
                Msg::Read(v) => self.store = v,
                Msg::Sizes(v) => self.sizes.extend(v),
                Msg::Done(n) => note = n,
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
            icon: p.icon.clone(),
        });
        let store = self.store.iter().map(|a| Row {
            key: store_key(a),
            cells: vec![
                a.name.clone(),
                a.publisher.clone(),
                a.version.clone(),
                self.sizes
                    .get(&a.full_name)
                    .filter(|s| **s > 0)
                    .map(|s| size(*s))
                    .unwrap_or_default(),
                a.installed.as_deref().map(date).unwrap_or_default(),
            ],
            sort: vec![
                Key::Text(a.name.to_lowercase()),
                Key::Text(a.publisher.to_lowercase()),
                Key::Text(a.version.clone()),
                Key::Num(self.sizes.get(&a.full_name).copied().unwrap_or(0) as i64),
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

    fn armed_for(&self, what: Do, key: &str) -> bool {
        self.armed
            .as_ref()
            .is_some_and(|(w, k, t)| *w == what && k == key && t.elapsed() < CONFIRM)
    }

    /// Whether this is the second click on the app's button.
    fn arm(&mut self, what: Do, key: String) -> bool {
        let second = |a: &(Do, String, Instant)| !rest_of_double_click(a.2);
        if self.armed_for(what, &key) && self.armed.as_ref().is_some_and(second) {
            self.armed = None;
            return true;
        }
        self.armed = Some((what, key, Instant::now()));
        false
    }

    /// The buttons of an app's pane.
    fn buttons(item: &Item) -> Vec<Do> {
        let mut v = Vec::new();
        match item {
            Item::Program(p) => {
                if p.uninstall.is_some() && !p.no_remove {
                    v.push(Do::Uninstall);
                }
                if p.modify.is_some() {
                    v.push(Do::Change);
                }
                if p.repair.is_some() {
                    v.push(Do::Repair);
                }
                if p.location.as_ref().is_some_and(|l| Path::new(l).is_dir()) {
                    v.push(Do::Open);
                }
                v.push(Do::Features);
            }
            Item::Store(_) => v.extend([Do::Uninstall, Do::Close, Do::RepairApp, Do::Reset]),
        }
        v
    }

    fn labels(&self, item: &Item) -> Vec<String> {
        let key = match item {
            Item::Program(p) => row_key(p),
            Item::Store(a) => store_key(a),
        };
        let label = |d: &Do| match d {
            Do::Uninstall if self.armed_for(*d, &key) => "Click again to uninstall",
            Do::Uninstall => "Uninstall",
            Do::Change => "Change",
            Do::Repair | Do::RepairApp => "Repair",
            Do::Open => "Open install folder",
            Do::Features => "Windows features",
            Do::Close => "Close it",
            Do::Reset if self.armed_for(*d, &key) => "Click again: all it saved goes",
            Do::Reset => "Reset",
        };
        let all = Self::buttons(item);
        all.iter().map(|d| label(d).to_string()).collect()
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
        if let Some(s) = self.sizes.get(&a.full_name).filter(|s| **s > 0) {
            facts.push(("Size, with what it saved", size(*s)));
        }
        facts.push(("Installed for", "This user".into()));
        let commands = packages::commands(&a.family);
        if !commands.is_empty() {
            facts.push(("In a terminal", commands.join(", ")));
        }
        if let Some(l) = &a.location {
            facts.push(("Location", l.clone()));
        }
        Pane {
            title: a.name.clone(),
            subtitle: a.publisher.clone(),
            facts,
            body: Some(
                "An app from the Store. Windows removes it, and what it saved. Repair sets it \
                 up again and keeps what it saved; Reset doesn't."
                    .into(),
            ),
            actions: self.labels(&Item::Store(a.clone())),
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
        let actions = self.labels(&Item::Program(p.clone()));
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

    /// The pane's button `i`. What can't be taken back needs a second click within
    /// [`CONFIRM`].
    pub fn action(&mut self, i: usize) -> Option<Action> {
        let item = self.selected()?;
        let what = *Self::buttons(&item).get(i)?;
        match item {
            Item::Program(p) => match what {
                Do::Uninstall if self.arm(what, row_key(&p)) => {
                    Some(Action::Uninstall(Box::new(p)))
                }
                Do::Uninstall => Some(Action::Armed),
                Do::Open => p.location.map(Action::OpenLocation),
                Do::Change | Do::Repair => {
                    let r = match what {
                        Do::Change => installed::modify(&p),
                        _ => installed::repair(&p),
                    };
                    let bad =
                        |e: crow_win32::Error| (format!("Can't do it: {}", e.message()), true);
                    Some(Action::Did(r.err().map(bad)))
                }
                _ => Some(Action::Features),
            },
            Item::Store(a) => {
                if matches!(what, Do::Uninstall | Do::Reset) && !self.arm(what, store_key(&a)) {
                    return Some(Action::Armed);
                }
                let (doing, done) = match what {
                    Do::Uninstall => ("Removing", "was removed"),
                    Do::Close => ("Closing", "was closed"),
                    Do::Reset => ("Resetting", "is as if it were new"),
                    _ => ("Repairing", "was repaired"),
                };
                let name = a.name.clone();
                self.sizes.remove(&a.full_name);
                self.worker.then(move |r| {
                    let text = |e: crow_win32::Error| e.message();
                    let end = match what {
                        Do::Uninstall => packages::remove(&a.full_name),
                        Do::Close => packages::close(&a.full_name).map_err(text),
                        Do::Reset => packages::close(&a.full_name)
                            .and_then(|()| packages::reset(&a.family))
                            .map_err(text),
                        _ => packages::repair(&a.full_name),
                    };
                    r.send(Msg::Read(packages::list().unwrap_or_default()));
                    r.send(Msg::Done(Some(match end {
                        Ok(()) => (format!("{} {done}", a.name), false),
                        Err(e) => (format!("{}: it didn't work: {e}", a.name), true),
                    })));
                });
                Some(Action::Did(Some((
                    format!("{doing} {name}\u{2026}"),
                    false,
                ))))
            }
        }
    }

    pub fn footer(&self) -> String {
        if self.table.total() == 0 {
            return String::new(); // they are there in a moment
        }
        let total: u64 = self.list.iter().filter_map(|p| p.size).sum();
        format!(
            "{} programs, {} of them from the Store · {} recorded by their installers · type to search",
            self.table.total(),
            self.store.len(),
            size(total)
        )
    }
}
