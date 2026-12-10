//! Settings > Notifications: do not disturb (always, at some hours, in games), how long a
//! banner stays, and which apps may show one, make a sound with it, or come through anyway. The banners are CrowShell's own; the settings are in its settings file.

use crow_config::{NightSchedule, Settings};
use crow_win32::{Win, access, notify};

use crate::page::{Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice};

const QUIET: usize = 1;
const ALLOW: usize = 2;
const FULLSCREEN: usize = 3;
const NEVER: usize = 4;
const BOX: usize = 5;
const SET: usize = 6;
const BATTERIES: usize = 7;
const SPACE: usize = 8;
const TIME: usize = 10;
const HOURS_ID: usize = 20;
/// App `i`: whether it shows banners, makes a sound, comes through.
const APP: usize = 1000;
const SOUND: usize = 2000;
const LOUD: usize = 3000;

/// Hours to choose from (minutes after midnight).
const HOURS: [(&str, (u16, u16)); 2] = [
    ("10 PM to 7 AM", (22 * 60, 7 * 60)),
    ("11 PM to 8 AM", (23 * 60, 8 * 60)),
];

fn hours_text((from, to): (u16, u16)) -> String {
    let one = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
    format!("{}-{}", one(from), one(to))
}

/// Puts an app into a list, or takes it out.
fn flip(list: &mut Vec<String>, app: String) {
    match list.contains(&app) {
        true => list.retain(|a| *a != app),
        false => list.push(app),
    }
}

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
    hours: Form<1>,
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
            hours: Form::default(),
        };
        p.refresh();
        p
    }

    /// Uses the hours that were typed.
    fn set_hours(&mut self) -> Note {
        let Some(h) = NightSchedule::parse(self.hours.get(0)) else {
            return Some(("Write the hours as 22:30-06:45".into(), true));
        };
        self.hours.clear();
        let mut s = Settings::load();
        s.quiet_schedule = Some(h);
        if let Err(e) = s.save() {
            return Some((format!("Can't save: {e}"), true));
        }
        crate::tell_dock();
        None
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
        for id in s
            .quiet_apps
            .iter()
            .chain(&s.loud_apps)
            .chain(&s.silent_apps)
        {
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
        let batteries = Row::new(
            '\u{E83F}',
            "When a battery gets empty",
            "Of a mouse, keyboard, headset or controller: at 15 % and at 5 %",
        )
        .switched(s.battery_banners, BATTERIES);
        let space = Row::new(
            '\u{EDA2}',
            "When a drive is almost full",
            "Once a day: less than 3 % free, or 1 GB where Windows is",
        )
        .switched(s.space_banners, SPACE);
        let first = vec![quiet, time.with(times), batteries, space];
        let mut groups = vec![Group::new("", first)];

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
            let mut buttons = Vec::new();
            if on {
                let sound = !s.silent_apps.contains(id);
                buttons.push(choice("Sound", sound && s.sound_notify, SOUND + i));
                buttons.push(choice("Always", s.loud_apps.contains(id), LOUD + i));
            }
            let row = Row::new('\u{EA8F}', name, sub).with(buttons);
            rows.push(row.switched(on, APP + i));
        }
        let about = "Apps are listed here while a notification of theirs waits. An app can also \
                     be told not to notify in its own settings. \u{201C}Always\u{201D}: it comes \
                     through \u{201C}Do not disturb\u{201D}.";
        groups.push(Group::new("Apps", rows).about(about));

        let now = s.quiet_schedule.map(|h| h.0);
        let mut hours = vec![choice("Never", now.is_none(), NEVER)];
        hours.extend(
            HOURS
                .iter()
                .enumerate()
                .map(|(i, (l, h))| choice(*l, now == Some(*h), HOURS_ID + i)),
        );
        hours.push(button("Set", SET));
        let when = now.map_or("Other hours".into(), hours_text);
        let hours = Row::new('\u{E823}', "Every night", "Or at hours of your own")
            .field(self.hours.field(0, &when, BOX, 110.0))
            .with(hours);
        let full = Row::new(
            '\u{E740}',
            "While an app fills the screen",
            "A game, a film, a presentation",
        );
        groups.push(Group::new(
            "Do not disturb by itself",
            vec![hours, full.switched(s.quiet_fullscreen, FULLSCREEN)],
        ));
        groups
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.hours.typed(c) {
            Typed::Nothing => None,
            Typed::Done => Some(self.set_hours()),
            _ => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        self.hours.pasted(text);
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
            FULLSCREEN => s.quiet_fullscreen = !s.quiet_fullscreen,
            SPACE => s.space_banners = !s.space_banners,
            BATTERIES => s.battery_banners = !s.battery_banners,
            NEVER => s.quiet_schedule = None,
            BOX => {
                self.hours.focus = Some(0);
                return None;
            }
            SET => return self.set_hours(),
            id if id >= APP => {
                let app = self.listed(&s).get(id % APP)?.0.clone();
                match id / APP * APP {
                    APP => flip(&mut s.quiet_apps, app),
                    SOUND if !s.sound_notify => {
                        let m = "The sound of notifications is off on the page Sounds";
                        return Some((m.into(), false));
                    }
                    SOUND => flip(&mut s.silent_apps, app),
                    _ => flip(&mut s.loud_apps, app),
                }
            }
            id if id >= HOURS_ID => {
                s.quiet_schedule = HOURS.get(id - HOURS_ID).map(|h| NightSchedule(h.1));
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
    fn hours_can_be_typed() {
        for (_, h) in HOURS {
            assert_eq!(NightSchedule::parse(&hours_text(h)), Some(NightSchedule(h)));
        }
        let mut v = vec!["a".to_string()];
        flip(&mut v, "a".into());
        flip(&mut v, "b".into());
        assert_eq!(v, ["b"]);
    }

    #[test]
    fn names_apps() {
        assert_eq!(
            name_of("Microsoft.WindowsStore_8wekyb3d8bbwe!App"),
            "WindowsStore"
        );
        assert_eq!(name_of("Discord"), "Discord");
    }
}
