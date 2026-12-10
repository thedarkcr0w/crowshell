//! Settings > Notifications: do not disturb, how long a banner stays, and which apps may show
//! one. The banners are CrowShell's own; the settings are in its settings file.

use crow_config::Settings;
use crow_win32::{Win, access, notify};

use crate::page::{Group, Note, Row, Source, Tone, Worker, button, choice};

const QUIET: usize = 1;
const ALLOW: usize = 2;
const TIME: usize = 10;
const APP: usize = 100;

/// How long a banner may stay, seconds.
const TIMES: [(u32, &str); 6] = [
    (5, "5 s"),
    (7, "7 s"),
    (15, "15 s"),
    (30, "30 s"),
    (60, "1 min"),
    (300, "5 min"),
];

/// Apps (their id and name) with a notification now; `None` when Windows doesn't let us read.
type Apps = Result<Option<Vec<(String, String)>>, String>;

pub struct NotesPage {
    apps: Option<Apps>,
    worker: Worker<Apps>,
}

fn read() -> Apps {
    let notes = notify::list().map_err(|e| e.message())?;
    Ok(notes.map(|v| {
        let mut apps: Vec<(String, String)> = Vec::new();
        for n in v {
            if !n.app_id.is_empty() && !apps.iter().any(|a| a.0 == n.app_id) {
                apps.push((n.app_id, n.app));
            }
        }
        apps
    }))
}

/// A name for an app of which only the id is known.
fn name_of(id: &str) -> String {
    let start = id.split(['!', '_']).next().unwrap_or(id);
    start.rsplit('.').next().unwrap_or(start).to_string()
}

impl NotesPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            apps: None,
            worker: Worker::new(win),
        };
        p.refresh();
        p
    }

    fn take(&mut self) {
        if let Some(a) = self.worker.take().pop() {
            self.apps = Some(a);
        }
    }

    /// The apps listed: those that notify now, and those that were told not to.
    fn listed(&self, s: &Settings) -> Vec<(String, String)> {
        let mut v = match &self.apps {
            Some(Ok(Some(v))) => v.clone(),
            _ => Vec::new(),
        };
        for id in &s.quiet_apps {
            if !v.iter().any(|a| a.0 == *id) {
                v.push((id.clone(), name_of(id)));
            }
        }
        v.sort_by_key(|a| a.1.to_lowercase());
        v
    }
}

impl Source for NotesPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(read()));
    }

    fn woke(&mut self) -> Note {
        self.take();
        None
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let s = Settings::load();
        let now = access::read().message_seconds;
        let times = TIMES
            .iter()
            .enumerate()
            .map(|(i, (t, l))| choice(*l, now == Some(*t), TIME + i))
            .collect();
        let quiet = Row::new(
            '\u{E708}',
            "Do not disturb",
            "No banners; what arrives waits in the calendar (Win+N)",
        )
        .switched(s.quiet, QUIET);
        let time = Row::new(
            '\u{E823}',
            "A banner stays for",
            "Unless the pointer is on it",
        );
        let mut groups = vec![Group::new("", vec![quiet, time.with(times)])];

        let mut rows = Vec::new();
        match &self.apps {
            None => rows.push(Row::new('\u{EA8F}', "Reading\u{2026}", "")),
            Some(Ok(None)) => rows.push(
                Row::new(
                    '\u{E7BA}',
                    "Windows doesn't let CrowShell read notifications",
                    "It can be asked to",
                )
                .tone(Tone::Warning)
                .with(vec![button("Ask", ALLOW)]),
            ),
            Some(Err(e)) => rows.push(
                Row::new('\u{E783}', "Notifications can't be read", e.clone()).tone(Tone::Danger),
            ),
            Some(Ok(Some(_))) => {}
        }
        for (i, (id, name)) in self.listed(&s).iter().enumerate() {
            let on = !s.quiet_apps.contains(id);
            let sub = if on {
                "Shows banners"
            } else {
                "No banners; what it says waits in the calendar"
            };
            rows.push(Row::new('\u{EA8F}', name, sub).switched(on, APP + i));
        }
        let about = "Apps are listed here while a notification of theirs waits. An app can also \
                     be told not to notify in its own settings.";
        groups.push(Group::new("Apps", rows).about(about));
        groups
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        let mut s = Settings::load();
        match id {
            QUIET => s.quiet = !s.quiet,
            ALLOW => {
                self.worker.then(|r| {
                    let _ = notify::ask();
                    r.send(read());
                });
                return None;
            }
            id if id >= APP => {
                let app = self.listed(&s).get(id - APP)?.0.clone();
                if s.quiet_apps.contains(&app) {
                    s.quiet_apps.retain(|a| *a != app);
                } else {
                    s.quiet_apps.push(app);
                }
            }
            id => {
                let t = TIMES.get(id.checked_sub(TIME)?)?.0;
                let e = access::set_message_seconds(t).err()?;
                return Some((format!("Not changed: {}", e.message()), true));
            }
        }
        if let Err(e) = s.save() {
            return Some((format!("Can't save: {e}"), true));
        }
        crate::tell_dock();
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_apps() {
        assert_eq!(
            name_of("Microsoft.WindowsStore_8wekyb3d8bbwe!App"),
            "WindowsStore"
        );
        assert_eq!(name_of("Discord"), "Discord");
    }
}
