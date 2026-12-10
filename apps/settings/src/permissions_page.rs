//! Settings > App permissions: which apps may use the camera, the microphone, the location
//! and the user's things, and which did last. Each has a switch for all apps, and, when it is
//! open, one for each app that asked. Giving apps more takes a second click.

use std::collections::HashMap;

use crow_win32::consent::{self, App, Last, Thing, Who};
use crow_win32::{Win, packages, process};

use crate::page::{Armed, Group, Note, Row, Source, Tone, Worker, button};
use crate::when;

/// Thing `i`: its switch, its apps, the switch of its programs.
const ALL: usize = 100;
const SHOW: usize = 200;
const PROGRAMS: usize = 300;
const EVERY: usize = 400;
/// App `i` of the open thing.
const APP: usize = 1000;

/// Programs shown before "Show all".
const MOST: usize = 10;

struct About {
    /// What Windows calls it.
    id: &'static str,
    glyph: char,
    title: &'static str,
    /// What an app can do with it.
    can: &'static str,
    group: usize,
}

const GROUPS: [&str; 3] = [
    "What apps may see and hear",
    "What apps may know about you",
    "Your files and devices",
];

const fn about(
    group: usize,
    id: &'static str,
    glyph: char,
    title: &'static str,
    can: &'static str,
) -> About {
    About {
        id,
        glyph,
        title,
        can,
        group,
    }
}

#[rustfmt::skip]
const THINGS: [About; 28] = [
    about(0, "webcam", '\u{E722}', "Camera", "see you"),
    about(0, "microphone", '\u{E720}', "Microphone", "hear you"),
    about(0, "location", '\u{E81D}', "Location", "know where you are"),
    about(0, "graphicsCaptureProgrammatic", '\u{E7F4}', "Pictures of the screen", "see everything on the screen"),
    about(0, "graphicsCaptureWithoutBorder", '\u{E7F4}', "Recording without a border", "record windows without the yellow border that shows it"),
    about(0, "humanPresence", '\u{E77B}', "Whether you are there", "know when you sit at the PC"),
    about(0, "gazeInput", '\u{E7B3}', "Eye tracker", "know what you look at"),
    about(0, "activity", '\u{E805}', "Motion", "know how you move"),
    about(1, "userAccountInformation", '\u{E77B}', "Your name and picture", "know who you are"),
    about(1, "userNotificationListener", '\u{EA8F}', "Notifications", "read the notifications of other apps"),
    about(1, "contacts", '\u{E779}', "Contacts", "read whom you know"),
    about(1, "appointments", '\u{E787}', "Calendar", "read and change your appointments"),
    about(1, "email", '\u{E715}', "Email", "read and send your email"),
    about(1, "chat", '\u{E8BD}', "Messages", "read and send your messages"),
    about(1, "phoneCall", '\u{E717}', "Phone calls", "make calls for you"),
    about(1, "phoneCallHistory", '\u{E81C}', "Call history", "read whom you called"),
    about(1, "userDataTasks", '\u{E9D5}', "Tasks", "read and change your tasks"),
    about(1, "passkeys", '\u{E8D7}', "Passkeys", "make and use passkeys"),
    about(1, "passkeysEnumeration", '\u{E8D7}', "Which passkeys you have", "know which websites you have passkeys for"),
    about(1, "systemAIModels", '\u{E99A}', "Windows' AI models", "make text and pictures with them"),
    about(1, "appDiagnostics", '\u{E9D9}', "Other apps", "know which other apps run"),
    about(2, "documentsLibrary", '\u{E8A5}', "Documents", "open all your documents"),
    about(2, "picturesLibrary", '\u{E8B9}', "Pictures", "open all your pictures"),
    about(2, "downloadsFolder", '\u{E896}', "Downloads", "open all you downloaded"),
    about(2, "musicLibrary", '\u{E8D6}', "Music", "open all your music"),
    about(2, "videosLibrary", '\u{E8B2}', "Videos", "open all your videos"),
    about(2, "broadFileSystemAccess", '\u{EDA2}', "All files", "open every file you can open"),
    about(2, "radios", '\u{E701}', "Bluetooth and Wi-Fi", "turn them on and off"),
];

/// What is shown of an app.
struct Shown {
    app: App,
    name: String,
    icon: Option<String>,
}

struct Read {
    /// As [`THINGS`]; `None` where Windows knows no such thing.
    things: Vec<Option<(Thing, Vec<Shown>)>>,
}

enum Msg {
    Read(Read),
    Note(Note),
}

pub struct PermissionsPage {
    read: Option<Read>,
    worker: Worker<Msg>,
    armed: Armed,
    /// The thing whose apps show.
    open: Option<usize>,
    every: bool,
}

fn read() -> Msg {
    let stores: HashMap<String, packages::Named> = packages::names()
        .unwrap_or_default()
        .into_iter()
        .map(|n| (n.family.to_lowercase(), n))
        .collect();
    let mut programs: HashMap<String, String> = HashMap::new();
    let mut show = |app: App| -> Option<Shown> {
        let (name, icon) = if app.store {
            // Those that were removed are no news.
            let n = stores.get(&app.name.to_lowercase())?;
            (n.name.clone(), n.logo.clone())
        } else {
            let path = std::path::Path::new(&app.name);
            let file = path.file_stem().unwrap_or_default().to_string_lossy();
            let name = programs.entry(app.name.clone()).or_insert_with(|| {
                process::file_description(&app.name).unwrap_or_else(|| file.into_owned())
            });
            let icon = std::path::Path::new(&app.name).is_file();
            (name.clone(), icon.then(|| app.name.clone()))
        };
        Some(Shown { name, icon, app })
    };
    let things = THINGS.iter().map(|a| {
        let mut t = consent::read(a.id)?;
        let apps = std::mem::take(&mut t.apps);
        Some((t, apps.into_iter().filter_map(&mut show).collect()))
    });
    Msg::Read(Read {
        things: things.collect(),
    })
}

fn last(l: Last) -> (String, Tone) {
    match l {
        Last::Never => ("Never used it".into(), Tone::Plain),
        Last::At(t) => (format!("Used it last {}", when::when(t)), Tone::Plain),
        Last::Now => ("Uses it now".into(), Tone::Warning),
    }
}

/// What a thing's row says.
fn state(t: &Thing, apps: &[Shown]) -> (String, Tone) {
    let mut now: Vec<&str> = apps
        .iter()
        .filter(|a| a.app.last == Last::Now)
        .map(|a| a.name.as_str())
        .collect();
    now.dedup();
    if !now.is_empty() {
        return (format!("In use now: {}", now.join(", ")), Tone::Warning);
    }
    if t.off_for_all {
        return ("Off for everybody on this PC".into(), Tone::Plain);
    }
    match (t.may, apps.first()) {
        (Some(false), _) => ("No app may".into(), Tone::Plain),
        (None, _) => ("Not decided: Windows asks".into(), Tone::Plain),
        (Some(true), Some(a)) if matches!(a.app.last, Last::At(_)) => (
            format!("{}: {}", a.name, {
                let (text, _) = last(a.app.last);
                // "used it last today at 2:42 PM"
                let mut c = text.chars();
                let first = c.next().into_iter().flat_map(char::to_lowercase);
                first.chain(c).collect::<String>()
            }),
            Tone::Plain,
        ),
        (Some(true), _) => ("Apps may, and none did".into(), Tone::Plain),
    }
}

impl PermissionsPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            read: None,
            worker: Worker::new(win),
            armed: Armed::default(),
            open: None,
            every: false,
        };
        p.refresh();
        p
    }

    /// For snapshots: made-up apps.
    pub fn demo(&mut self) {
        self.worker.take();
        let app = |name: &str, store: bool, may, last| Shown {
            name: name.into(),
            icon: None,
            app: App {
                name: name.into(),
                store,
                may,
                last,
            },
        };
        let mut things: Vec<_> = THINGS
            .iter()
            .map(|_| {
                let t = Thing {
                    may: Some(true),
                    programs_may: Some(true),
                    ..Default::default()
                };
                Some((t, Vec::new()))
            })
            .collect();
        if let Some(Some((_, apps))) = things.get_mut(1) {
            *apps = vec![
                app("Crow Chat", false, None, Last::Now),
                app("Old Game", false, None, Last::At(134_000_000_000_000_000)),
                app("Notes", true, Some(true), Last::At(134_100_000_000_000_000)),
                app("Scanner", true, Some(false), Last::Never),
            ];
        }
        if let Some(Some((t, _))) = things.get_mut(2) {
            t.may = Some(false);
        }
        self.read = Some(Read { things });
        self.open = Some(1);
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(r) => self.read = Some(r),
                Msg::Note(n) => note = n,
            }
        }
        note
    }

    fn thing(&self, i: usize) -> Option<(&Thing, &[Shown])> {
        let (t, apps) = self.read.as_ref()?.things.get(i)?.as_ref()?;
        Some((t, apps))
    }

    fn allow(&mut self, thing: usize, who: Option<String>, programs: bool, yes: bool) {
        let Some(a) = THINGS.get(thing) else { return };
        let id = a.id;
        self.worker.then(move |r| {
            let who = match &who {
                _ if programs => Who::Programs,
                Some(app) => Who::App(app),
                None => Who::All,
            };
            let note = consent::allow(id, who, yes)
                .err()
                .map(|e| (format!("Not changed: {}", e.message()), true));
            r.send(read());
            r.send(Msg::Note(note));
        });
    }

    fn app_rows(&self, i: usize, t: &Thing, apps: &[Shown]) -> Vec<Row> {
        let mut rows = Vec::new();
        for (n, a) in apps.iter().enumerate().filter(|(_, a)| a.app.store) {
            let (text, tone) = last(a.app.last);
            let row = Row::new('\u{E71D}', &a.name, text)
                .tone(tone)
                .icon(a.icon.clone());
            rows.push(match a.app.may {
                Some(yes) if t.may != Some(false) => row.switched(yes, APP + n),
                _ => row,
            });
        }
        let programs: Vec<&Shown> = apps.iter().filter(|a| !a.app.store).collect();
        if let Some(yes) = t.programs_may {
            let row = Row::new(
                '\u{E7F8}',
                "All other programs",
                "Those that don't come from the Store are allowed together, or not at all",
            );
            rows.push(match t.may {
                Some(false) => row,
                _ => row.switched(yes, PROGRAMS + i),
            });
        }
        let most = if self.every { programs.len() } else { MOST };
        for a in programs.iter().take(most) {
            let (text, tone) = last(a.app.last);
            rows.push(
                Row::new('\u{ECAA}', &a.name, text)
                    .tone(tone)
                    .detail(&a.app.name)
                    .icon(a.icon.clone()),
            );
        }
        if programs.len() > most {
            let row = Row::new(
                '\u{E712}',
                format!("{} more programs", programs.len() - most),
                "That used it longer ago",
            );
            rows.push(row.with(vec![button("Show all", EVERY)]));
        }
        if rows.is_empty() {
            rows.push(Row::new('\u{E71D}', "No app has asked for it", ""));
        }
        rows
    }

    /// The first click of two.
    fn not_yet(&mut self, id: usize, win: Win, who: &str, thing: usize) -> Note {
        if self.armed.click(id, win) {
            return None;
        }
        let can = THINGS.get(thing).map_or("use it", |a| a.can);
        Some((
            format!("{who} can then {can}. Click again to allow it."),
            true,
        ))
    }
}

impl Source for PermissionsPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(read()));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn groups(&mut self) -> Vec<Group> {
        if self.read.is_none() {
            let row = Row::new('\u{E8D7}', "Reading\u{2026}", "");
            return vec![Group::new("", vec![row])];
        }
        let mut groups = vec![Group::default().about(
            "Apps from the Store ask before they use these. Other programs can be told not to, \
             but one that means harm can get around it.",
        )];
        for (g, title) in GROUPS.iter().enumerate() {
            let mut rows = Vec::new();
            for (i, a) in THINGS.iter().enumerate().filter(|(_, a)| a.group == g) {
                let Some((t, apps)) = self.thing(i) else {
                    continue;
                };
                let (text, tone) = match self.armed.is(ALL + i) {
                    true => (
                        format!("Apps can then {}: click again", a.can),
                        Tone::Danger,
                    ),
                    false => state(t, apps),
                };
                let mut row = Row::new(a.glyph, a.title, text)
                    .tone(tone)
                    .detail(format!("Lets apps {}", a.can));
                let open = self.open == Some(i);
                row.buttons = vec![button(if open { "Close" } else { "Apps" }, SHOW + i)];
                rows.push(row.switched(t.may == Some(true) && !t.off_for_all, ALL + i));
                if open {
                    rows.extend(self.app_rows(i, t, apps));
                }
            }
            if !rows.is_empty() {
                groups.push(Group::new(*title, rows));
            }
        }
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            EVERY => self.every = true,
            id if id >= APP => {
                let thing = self.open?;
                let (_, apps) = self.thing(thing)?;
                let a = apps.get(id - APP)?;
                let (app, name, yes) =
                    (a.app.name.clone(), a.name.clone(), a.app.may != Some(true));
                if yes && let Some(n) = self.not_yet(id, win, &name, thing) {
                    return Some(n);
                }
                self.allow(thing, Some(app), false, yes);
            }
            id if id >= PROGRAMS => {
                let i = id - PROGRAMS;
                let yes = self.thing(i)?.0.programs_may != Some(true);
                if yes && let Some(n) = self.not_yet(id, win, "Every program", i) {
                    return Some(n);
                }
                self.allow(i, None, true, yes);
            }
            id if id >= SHOW => {
                let i = id - SHOW;
                self.open = (self.open != Some(i)).then_some(i);
                self.every = false;
            }
            id => {
                let i = id.checked_sub(ALL)?;
                let t = self.thing(i)?.0;
                if t.off_for_all {
                    return Some((
                        "An administrator turned it off for everybody on this PC".into(),
                        true,
                    ));
                }
                let yes = t.may != Some(true);
                if yes && let Some(n) = self.not_yet(id, win, "Apps", i) {
                    return Some(n);
                }
                self.allow(i, None, false, yes);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(name: &str, last: Last) -> Shown {
        Shown {
            name: name.into(),
            icon: None,
            app: App {
                name: name.into(),
                store: false,
                may: None,
                last,
            },
        }
    }

    #[test]
    fn says_who_listens() {
        let mut t = Thing {
            may: Some(true),
            ..Default::default()
        };
        let apps = [shown("Chat", Last::Now), shown("Game", Last::At(5))];
        assert_eq!(state(&t, &apps), ("In use now: Chat".into(), Tone::Warning));
        assert_eq!(state(&t, &[]).0, "Apps may, and none did");
        assert!(state(&t, &apps[1..]).0.starts_with("Game: used it last"));
        t.may = Some(false);
        assert_eq!(state(&t, &apps[1..]).0, "No app may");
        t.off_for_all = true;
        assert!(state(&t, &[]).0.contains("everybody"));
    }

    #[test]
    fn every_thing_once() {
        for (i, a) in THINGS.iter().enumerate() {
            assert!(THINGS[..i].iter().all(|b| b.id != a.id), "{}", a.id);
            assert!(a.group < GROUPS.len());
        }
        assert!(THINGS.len() <= SHOW - ALL);
    }
}
