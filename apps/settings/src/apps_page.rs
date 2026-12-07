//! Settings > Apps: installed programs (Uninstall registry keys), searchable and sortable,
//! with the publisher's uninstaller behind a second click.

use std::path::Path;
use std::time::{Duration, Instant};

use crow_render::Renderer;
use crow_ui::table::{Col, Key, Pane, Row, Table};
use crow_win32::installed::{self, Program};

/// A second click on Uninstall within this time starts the uninstaller.
const CONFIRM: Duration = Duration::from_secs(4);

pub enum Action {
    Uninstall(Program),
    OpenLocation(String),
    OpenSettings,
    /// The first Uninstall click: asks for a second one.
    Armed,
}

pub struct AppsPage {
    pub table: Table,
    list: Vec<Program>,
    armed: Option<(String, Instant)>,
}

fn row_key(p: &Program) -> String {
    format!("{:?}:{}", p.scope, p.key)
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
    pub fn open(r: &Renderer) -> crow_render::Result<Self> {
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
            armed: None,
        };
        p.refresh();
        Ok(p)
    }

    pub fn refresh(&mut self) {
        self.list = installed::list();
        let rows = self
            .list
            .iter()
            .map(|p| Row {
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
            })
            .collect();
        self.table.set_rows(rows);
    }

    fn selected(&self) -> Option<&Program> {
        let k = self.table.selected.as_ref()?;
        self.list.iter().find(|p| &row_key(p) == k)
    }

    fn armed_for(&self, key: &str) -> bool {
        self.armed
            .as_ref()
            .is_some_and(|(k, t)| k == key && t.elapsed() < CONFIRM)
    }

    pub fn pane(&self) -> Option<Pane> {
        let p = self.selected()?;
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
            actions.push(if self.armed_for(&row_key(p)) {
                "Click again to uninstall".to_string()
            } else {
                "Uninstall".to_string()
            });
        }
        if p.location.as_ref().is_some_and(|l| Path::new(l).is_dir()) {
            actions.push("Open install folder".to_string());
        }
        actions.push("Apps in Windows Settings".to_string());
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
        Some(Pane {
            title: p.name.clone(),
            subtitle: p.publisher.clone(),
            facts,
            body,
            actions,
        })
    }

    /// The pane's button `i`. Uninstall needs a second click within [`CONFIRM`].
    pub fn action(&mut self, i: usize) -> Option<Action> {
        let p = self.selected()?.clone();
        let mut labels = Vec::new();
        if p.uninstall.is_some() && !p.no_remove {
            labels.push(0);
        }
        if p.location.as_ref().is_some_and(|l| Path::new(l).is_dir()) {
            labels.push(1);
        }
        labels.push(2);
        match labels.get(i)? {
            0 => {
                let key = row_key(&p);
                if self.armed_for(&key) {
                    self.armed = None;
                    Some(Action::Uninstall(p))
                } else {
                    self.armed = Some((key, Instant::now()));
                    Some(Action::Armed)
                }
            }
            1 => p.location.map(Action::OpenLocation),
            _ => Some(Action::OpenSettings),
        }
    }

    pub fn footer(&self) -> String {
        let total: u64 = self.list.iter().filter_map(|p| p.size).sum();
        format!(
            "{} programs · {} recorded by their installers · type to search",
            self.table.total(),
            size(total)
        )
    }
}
