//! Settings > Backup: which folders are copied where, when, and getting things back from a
//! date. How it is done is in `backup.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crow_win32::filehistory;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::{Win, shell};

use crate::backup::{self, Measure, Plan, Step, Store, When, size_text, when_text};
use crate::page::{Group, Note, Reply, Row, Source, Tone, Worker, button, choice, primary};
use crate::{SEC_PASSWORDS, SEC_RECOVERY};

const RUN: usize = 1;
const STOP: usize = 2;
const PLACE: usize = 3;
const ADD: usize = 4;
const OPEN: usize = 5;
const MEASURE: usize = 6;
const BROWSE: usize = 7;
const UP: usize = 8;
const ALL_BACK: usize = 9;
const ALL_INTO: usize = 10;
const CLOSE: usize = 11;
const RECOVERY: usize = 12;
const PASSWORDS: usize = 13;
const WHEN: usize = 20;
const KEEP: usize = 30;
/// Folder `i` is not backed up any more.
const REMOVE: usize = 100;
/// Date `i`.
const DATE: usize = 1000;
/// Item `i` of the folder being looked at: opened, put back, or copied elsewhere;
/// `ITEM + 3 * i + what`.
const ITEM: usize = 10_000;

/// Copies kept of a file that changes.
const KEEPS: [(usize, &str); 4] = [(2, "2"), (5, "5"), (10, "10"), (0, "All")];
/// Lines of a folder that show.
const MOST: usize = 200;

enum Msg {
    /// A folder to back up, or the place for the copies.
    Picked(PathBuf, bool),
    Measured(Measure),
    Doing(String, String),
    Stored(Store),
    History(filehistory::State),
    Done(Note),
    Seen(Seen),
}

/// What is known of the places of a plan, looked at on a thread: the place for the copies is
/// often a network share or a drive that sleeps, which keep whoever asks waiting (of a share
/// that is gone Windows says nothing for 20 s).
#[derive(Default)]
struct Seen {
    /// Of which place and folders.
    to: Option<PathBuf>,
    folders: Vec<PathBuf>,
    /// The place is there; the backup's own folder in it.
    there: bool,
    root: bool,
    /// (free, total) of its drive.
    free: Option<(u64, u64)>,
    /// The folders to back up that are not there.
    missing: Vec<PathBuf>,
    /// When the last backup was, and what it did.
    last: Option<(String, String)>,
}

/// What is looked at in a backup.
struct View {
    date: usize,
    folder: PathBuf,
}

pub struct BackupPage {
    plan: Plan,
    worker: Worker<Msg>,
    /// What can wait behind a backup: choosing folders, measuring.
    side: Worker<Msg>,
    /// Title and text of what runs.
    doing: Option<(String, String)>,
    stop: Arc<AtomicBool>,
    measured: Option<Measure>,
    measuring: bool,
    /// What is known of the places; another worker looks at them.
    seen: Seen,
    looker: Worker<Msg>,
    /// What the backup has, once it is looked at.
    store: Option<Arc<Store>>,
    view: Option<View>,
    history: Option<filehistory::State>,
}

impl BackupPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            plan: Plan::load(),
            worker: Worker::new(win),
            side: Worker::new(win),
            doing: None,
            stop: Arc::default(),
            measured: None,
            measuring: false,
            seen: Seen::default(),
            looker: Worker::new(win),
            store: None,
            view: None,
            history: None,
        };
        // CROWSHELL_SNAPSHOT_BACKUP=folder: a snapshot with the backup in that place.
        if let (None, Some(to)) = (win, std::env::var_os("CROWSHELL_SNAPSHOT_BACKUP")) {
            p.plan.to = Some(to.into());
            let store = Store::read(&p.plan.root().unwrap_or_default());
            let date = store.dates.len().saturating_sub(1);
            let folder = first_fork(&store, date);
            p.view = Some(View { date, folder });
            p.store = Some(Arc::new(store));
        }
        p.look();
        p.side.run(|r| r.send(Msg::History(filehistory::state())));
        p
    }

    /// Looks at the places on a thread.
    fn look(&mut self) {
        let plan = self.plan.clone();
        self.looker.run(move |r| {
            let root = plan.root();
            r.send(Msg::Seen(Seen {
                there: plan.to.as_ref().is_some_and(|t| t.is_dir()),
                root: root.as_ref().is_some_and(|r| r.is_dir()),
                free: (plan.to.as_ref())
                    .and_then(|p| crow_win32::files::free_space(&p.to_string_lossy())),
                missing: plan
                    .folders
                    .iter()
                    .filter(|f| !f.is_dir())
                    .cloned()
                    .collect(),
                last: root.and_then(|r| backup::last(&r)),
                to: plan.to,
                folders: plan.folders,
            }))
        });
    }

    /// Why it can't be backed up, as far as is known.
    fn wrong(&self) -> Option<&'static str> {
        let known = self.seen.to == self.plan.to;
        self.plan.wrong_if(!known || self.seen.there)
    }

    fn save(&mut self) -> Note {
        self.measured = None;
        self.look();
        let e = self.plan.save().err()?;
        Some((format!("Can't keep that: {e}"), true))
    }

    /// Lets the user choose a folder.
    fn pick(&mut self, title: &'static str, place: bool) {
        self.side.then(move |r| {
            let chosen = filesapp::pick(&Picker {
                what: Pick::Folder,
                title: title.into(),
                ..Default::default()
            });
            match chosen {
                Ok(v) => {
                    if let Some(p) = v.into_iter().next() {
                        r.send(Msg::Picked(p, place));
                    }
                }
                Err(e) => {
                    let note = (format!("Files can't be opened to choose: {e}"), true);
                    r.send(Msg::Done(Some(note)));
                }
            }
        });
    }

    fn picked(&mut self, p: PathBuf, place: bool) -> Note {
        if place {
            let inside = self.plan.folders.iter().any(|f| p.starts_with(f));
            self.plan.to = Some(p);
            (self.store, self.view) = (None, None);
            let note = self.save();
            self.look();
            return note.or_else(|| {
                let words = "That is inside a folder being backed up: if its drive breaks, \
                             both are gone";
                inside.then(|| (words.into(), true))
            });
        }
        if !self.plan.folders.contains(&p) {
            self.plan.folders.push(p);
        }
        self.save()
    }

    fn begin(&mut self, title: &str) -> Arc<AtomicBool> {
        self.stop = Arc::default();
        self.doing = Some((title.into(), "Getting ready\u{2026}".into()));
        self.stop.clone()
    }

    fn run(&mut self) -> Note {
        if let Some(why) = self.wrong() {
            return Some((why.into(), true));
        }
        let (plan, root) = (self.plan.clone(), self.plan.root()?);
        let stop = self.begin("Backing up");
        self.worker.then(move |r| {
            let Some(_alone) = backup::alone() else {
                let words = "A backup runs already".to_string();
                return r.send(Msg::Done(Some((words, true))));
            };
            let done = backup::run(&plan, &root, &mut tell(r, &stop, "Copying"));
            let note = match done {
                Ok(s) if s.failures.is_empty() => (s.words(), false),
                Ok(s) => (format!("{} ({})", s.words(), s.failures.join(", ")), true),
                Err(t) => (t.words(), true),
            };
            r.send(Msg::Stored(Store::read(&root)));
            r.send(Msg::Done(Some(note)));
        });
        None
    }

    /// Reads what the backup has.
    fn browse(&mut self) -> Note {
        if let Some(why) = self.wrong() {
            return Some((why.into(), true));
        }
        let root = self.plan.root()?;
        self.doing = Some(("Reading the backup".into(), "\u{2026}".into()));
        self.worker.then(move |r| {
            r.send(Msg::Stored(Store::read(&root)));
            r.send(Msg::Done(None));
        });
        None
    }

    /// Puts something of the date looked at back, or copies it into a folder.
    fn restore(&mut self, what: PathBuf, elsewhere: bool) -> Note {
        let store = self.store.clone()?;
        let date = self.view.as_ref()?.date;
        if self.doing.is_some() {
            return Some(("One thing after the other".into(), true));
        }
        let stop = self.begin("Copying back");
        self.worker.then(move |r| {
            let into = match elsewhere {
                false => None,
                true => {
                    let chosen = filesapp::pick(&Picker {
                        what: Pick::Folder,
                        title: "Copy to which folder?".into(),
                        ..Default::default()
                    });
                    match chosen.ok().and_then(|v| v.into_iter().next()) {
                        Some(p) => Some(p),
                        None => return r.send(Msg::Done(None)),
                    }
                }
            };
            let on = &mut tell(r, &stop, "Copying back");
            let s = backup::restore(&store, date, &what, into.as_deref(), on);
            let note = match (s.copied, s.failed) {
                (0, 0) => ("It is there already, as it was".to_string(), false),
                (_, 0) => (s.words(), false),
                _ => (format!("{} ({})", s.words(), s.failures.join(", ")), true),
            };
            r.send(Msg::Done(Some(note)));
        });
        None
    }

    // --- Groups -----------------------------------------------------------------------------

    fn top(&self) -> Group {
        let mut rows = Vec::new();
        match &self.doing {
            Some((title, sub)) => rows.push(
                Row::new('\u{E895}', title, sub)
                    .tone(Tone::Warning)
                    .with(vec![button("Stop", STOP)]),
            ),
            None => {
                let (sub, tone) = match (&self.seen.last, self.wrong()) {
                    (_, Some(why)) => (why.to_string(), Tone::Warning),
                    (None, None) => ("Not backed up yet".to_string(), Tone::Plain),
                    (Some((d, w)), None) => (format!("{}: {w}", when_text(d)), Tone::Good),
                };
                let mut buttons = Vec::new();
                if self.wrong().is_none() {
                    buttons.push(primary("Back up now", RUN));
                }
                let title = match self.seen.last {
                    Some(_) => "The last backup",
                    None => "Backup",
                };
                rows.push(Row::new('\u{EDA2}', title, sub).tone(tone).with(buttons));
            }
        }
        let place = match &self.plan.to {
            Some(p) => {
                let free = self.seen.free.filter(|_| self.seen.to.as_ref() == Some(p));
                match free {
                    Some((f, _)) => format!("{} \u{B7} {} free", p.display(), size_text(f)),
                    None => p.display().to_string(),
                }
            }
            None => {
                "Another drive is best: when this one breaks, the copies are still there".into()
            }
        };
        let mut buttons = vec![button("Choose", PLACE)];
        if self.seen.root && self.seen.to == self.plan.to {
            buttons.insert(0, button("Open", OPEN));
        }
        rows.push(Row::new('\u{E8DA}', "Where the copies go", place).with(buttons));
        let about = "Copies what is new or changed, as plain files in folders named after the \
                     date. Nothing of yours is deleted or changed.";
        Group::new("", rows).about(about)
    }

    fn folders(&self) -> Group {
        let mut rows: Vec<Row> = self
            .plan
            .folders
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let name = f.file_name().map_or_else(
                    || f.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                let sub = match self.seen.missing.contains(f) {
                    false => f.display().to_string(),
                    true => format!("{} \u{B7} isn't there now", f.display()),
                };
                Row::new('\u{E8B7}', name, sub).with(vec![button("Remove", REMOVE + i)])
            })
            .collect();
        rows.push(Row::new('\u{E710}', "Another folder", "").with(vec![button("Add", ADD)]));
        let sub = match (&self.measured, self.measuring) {
            (_, true) => "Looking\u{2026}".to_string(),
            (Some(m), _) => format!(
                "{} files, {}. New or changed: {}, {}",
                m.files,
                size_text(m.bytes),
                m.new,
                size_text(m.new_bytes)
            ),
            _ => "How much room the copies need".into(),
        };
        rows.push(Row::new('\u{E9D9}', "How much it is", sub).with(vec![button("Look", MEASURE)]));
        Group::new("What is backed up", rows)
    }

    fn times(&self) -> Group {
        let when = |label, w, i| choice(label, self.plan.when == w, WHEN + i);
        let keeps = KEEPS.iter().enumerate();
        let keeps = keeps.map(|(i, (n, t))| choice(*t, self.plan.keep == *n, KEEP + i));
        Group::new(
            "When",
            vec![
                Row::new(
                    '\u{E787}',
                    "Back up",
                    "At noon, or when the PC is on next. Nothing shows while it copies",
                )
                .with(vec![
                    when("When I click", When::Click, 0),
                    when("Daily", When::Daily, 1),
                    when("Sundays", When::Weekly, 2),
                ]),
                Row::new(
                    '\u{E81C}',
                    "Copies of a file that changes",
                    "The oldest go when there are more",
                )
                .with(keeps.collect()),
            ],
        )
    }

    fn back(&self) -> Group {
        let title = "Getting things back";
        let Some(store) = &self.store else {
            let row = Row::new(
                '\u{E81C}',
                "Look into the backup",
                "How the folders were on each date",
            );
            return Group::new(title, vec![row.with(vec![button("Look", BROWSE)])]);
        };
        if store.dates.is_empty() {
            let row = Row::new('\u{E81C}', "There is no backup yet", "");
            return Group::new(title, vec![row]);
        }
        let Some(v) = &self.view else {
            let mut rows: Vec<Row> = store
                .dates
                .iter()
                .enumerate()
                .rev()
                .take(MOST)
                .map(|(i, d)| {
                    Row::new('\u{E787}', when_text(d), "").with(vec![button("Look", DATE + i)])
                })
                .collect();
            rows.truncate(MOST);
            let about = format!("All copies together take {}.", size_text(store.size()));
            return Group::new(title, rows).about(about);
        };
        let date = store
            .dates
            .get(v.date)
            .map_or(String::new(), |d| when_text(d));
        let top = v.folder.as_os_str().is_empty();
        let at = match backup::outside(&v.folder) {
            Some(p) => p.display().to_string(),
            None => "Everything".into(),
        };
        let mut rows = vec![Row::new('\u{E81C}', date, at).with(vec![
            button("All of it back", ALL_BACK),
            button("Copy elsewhere", ALL_INTO),
            match top {
                true => button("Dates", CLOSE),
                false => button("Up", UP),
            },
        ])];
        let items = store.items(v.date, &v.folder);
        if items.is_empty() {
            rows.push(Row::new('\u{E8B7}', "Nothing was here", ""));
        }
        let more = items.len().saturating_sub(MOST);
        for (i, item) in items.into_iter().take(MOST).enumerate() {
            let id = ITEM + 3 * i;
            let mut buttons = vec![button("Put back", id + 1), button("Copy elsewhere", id + 2)];
            let row = match item.folder {
                true => {
                    buttons.insert(0, button("Look", id));
                    let files = match item.files {
                        1 => "1 file".to_string(),
                        n => format!("{n} files"),
                    };
                    let sub = format!("{files}, {}", size_text(item.size));
                    Row::new('\u{E8B7}', item.name, sub)
                }
                false => Row::new('\u{E8A5}', item.name, size_text(item.size)),
            };
            rows.push(row.with(buttons));
        }
        if more > 0 {
            let sub = "Open the backup's folder in Files to see them";
            rows.push(Row::new('\u{E8A5}', format!("{more} more"), sub));
        }
        let about = "A file that is there and differs stays; the old one gets the date in its \
                     name.";
        Group::new(title, rows).about(about)
    }

    fn others(&self) -> Group {
        use filehistory::State;
        let history = match &self.history {
            None => "Reading\u{2026}".to_string(),
            Some(State::Never) => "Off. Windows' own copies of files, never set up here".into(),
            Some(State::Off) => "Off".into(),
            Some(State::On(to)) if to.is_empty() => "On".into(),
            Some(State::On(to)) => format!("On, to {to}"),
            Some(State::Unknown) => "Windows doesn't say".into(),
        };
        Group::new(
            "More",
            vec![
                Row::new('\u{E81C}', "Windows' File History", history),
                Row::new(
                    '\u{E81C}',
                    "Restore points",
                    "Windows itself, its settings and programs",
                )
                .with(vec![button("Recovery", RECOVERY)]),
                Row::new('\u{E192}', "Passwords", "Those Windows has saved")
                    .with(vec![button("Open", PASSWORDS)]),
            ],
        )
    }

    /// The path in the backup of item `i` of the folder looked at.
    fn item(&self, i: usize) -> Option<(PathBuf, bool)> {
        let (store, v) = (self.store.as_ref()?, self.view.as_ref()?);
        let item = store.items(v.date, &v.folder).into_iter().nth(i)?;
        Some((v.folder.join(item.name), item.folder))
    }
}

/// Tells the page how it goes, a few times a second, until the user stops it.
fn tell<'a>(
    r: &'a Reply<Msg>,
    stop: &'a AtomicBool,
    title: &'static str,
) -> impl FnMut(Step) -> bool + 'a {
    let mut told: Option<Instant> = None;
    move |s| {
        if told.is_none_or(|t| t.elapsed() > Duration::from_millis(250)) {
            told = Some(Instant::now());
            r.send(match s {
                Step::Looking(n) => Msg::Doing(
                    "Looking for what is new".into(),
                    format!("{n} files so far"),
                ),
                Step::Copying(i, all, done, total, name) => Msg::Doing(
                    format!("{title}: {} of {all}", i + 1),
                    format!("{} of {} \u{B7} {name}", size_text(done), size_text(total)),
                ),
            });
        }
        !stop.load(Ordering::Relaxed)
    }
}

impl Source for BackupPage {
    fn refresh(&mut self) {
        self.look();
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        let all: Vec<Msg> = self
            .worker
            .take()
            .into_iter()
            .chain(self.side.take())
            .chain(self.looker.take())
            .collect();
        for m in all {
            match m {
                Msg::Picked(p, place) => note = self.picked(p, place),
                Msg::Measured(m) => {
                    self.measuring = false;
                    self.measured = Some(m);
                }
                Msg::Doing(title, text) if self.doing.is_some() => {
                    self.doing = Some((title, text));
                }
                Msg::Doing(..) => {}
                Msg::Stored(s) => {
                    self.store = Some(Arc::new(s));
                    self.view = None;
                }
                Msg::History(h) => self.history = Some(h),
                Msg::Seen(seen) => {
                    // Of another plan: looked at again (one look runs at a time).
                    let other = seen.to != self.plan.to || seen.folders != self.plan.folders;
                    self.seen = seen;
                    if other {
                        self.look();
                    }
                }
                Msg::Done(n) => {
                    self.doing = None;
                    self.measured = None;
                    self.look();
                    note = n;
                }
            }
        }
        note
    }

    fn busy(&self) -> bool {
        self.worker.busy() || self.side.busy() || self.looker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        // What is looked at comes first: the rest is far below it otherwise.
        match self.view {
            Some(_) => vec![self.top(), self.back()],
            None => vec![
                self.top(),
                self.folders(),
                self.times(),
                self.back(),
                self.others(),
            ],
        }
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            RUN if self.doing.is_none() => return self.run(),
            STOP => {
                self.stop.store(true, Ordering::Relaxed);
                if let Some(d) = &mut self.doing {
                    d.1 = "Stopping\u{2026}".into();
                }
            }
            PLACE => self.pick("Where do the copies go?", true),
            ADD => self.pick("Back up which folder?", false),
            OPEN => {
                let root = self.plan.root()?;
                let e = shell::open(&root.to_string_lossy()).err()?;
                return Some((format!("Can't open it: {}", e.message()), true));
            }
            MEASURE if !self.measuring => {
                self.measuring = true;
                let plan = self.plan.clone();
                self.side.then(move |r| {
                    let store = plan.root().map(|p| Store::read(&p)).unwrap_or_default();
                    r.send(Msg::Measured(backup::measure(&plan, &store)));
                });
            }
            BROWSE if self.doing.is_none() => return self.browse(),
            UP => {
                let v = self.view.as_mut()?;
                v.folder.pop();
            }
            CLOSE => self.view = None,
            ALL_BACK | ALL_INTO => {
                let what = self.view.as_ref()?.folder.clone();
                return self.restore(what, id == ALL_INTO);
            }
            RECOVERY => crate::go(win, SEC_RECOVERY),
            PASSWORDS => crate::go(win, SEC_PASSWORDS),
            id if id >= ITEM => {
                let (path, folder) = self.item((id - ITEM) / 3)?;
                match (id - ITEM) % 3 {
                    0 if folder => self.view.as_mut()?.folder = path,
                    0 => {}
                    n => return self.restore(path, n == 2),
                }
            }
            id if id >= DATE => {
                let date = id - DATE;
                self.view = Some(View {
                    date,
                    folder: first_fork(self.store.as_ref()?, date),
                });
            }
            id if id >= REMOVE => {
                if id - REMOVE < self.plan.folders.len() {
                    self.plan.folders.remove(id - REMOVE);
                    return self.save();
                }
            }
            id if id >= KEEP => {
                self.plan.keep = KEEPS.get(id - KEEP)?.0;
                return self.save();
            }
            id if id >= WHEN => {
                let when = *[When::Click, When::Daily, When::Weekly].get(id - WHEN)?;
                if when != When::Click
                    && let Some(why) = self.wrong()
                {
                    return Some((why.into(), true));
                }
                self.plan.when = when;
                let note = self.save();
                self.side.then(move |r| {
                    let failed = backup::schedule(when).err();
                    r.send(Msg::Done(failed.map(|e| {
                        (format!("Windows doesn't take it: {}", e.message()), true)
                    })));
                });
                return note;
            }
            _ => {}
        }
        None
    }
}

/// The first folder with something to choose from: not "C", "Users", "me" one after the other.
fn first_fork(store: &Store, date: usize) -> PathBuf {
    let mut at = PathBuf::new();
    loop {
        let items = store.items(date, &at);
        match items.as_slice() {
            [one] if one.folder => at = Path::new(&at).join(&one.name),
            _ => return at,
        }
    }
}
