//! Settings > Virus protection: what Windows Security, a Store app that needs Explorer, showed
//! of Microsoft Defender (or which other antivirus there is): scans, what was found, the
//! quarantine, what is left out. What protects the PC is shown, never switched here.

use std::time::Duration;

use crow_win32::clock;
use crow_win32::defender::{
    self, Became, Exclusion, Finding, Left, Product, Quarantined, Running, Scan, Scanned, Status,
};
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::{Win, elevated};

use crate::page::{Armed, Group, Note, Reply, Row, Source, Tone, Worker, button};
use crate::{errands, when};

const QUICK: usize = 1;
const FULL: usize = 2;
const FOLDER: usize = 3;
const STOP: usize = 4;
const OFFLINE: usize = 5;
const UPDATE: usize = 6;
const FOUND: usize = 7;
const CLEAN: usize = 8;
const QUARANTINE: usize = 9;
const EXCLUSIONS: usize = 10;
const EXCLUDE_FOLDER: usize = 11;
const EXCLUDE_FILE: usize = 12;
const EXCLUDE_PROGRAM: usize = 13;
const GUARDED: usize = 14;
const GUARD_FOLDER: usize = 15;
const TRUST_PROGRAM: usize = 16;
/// What was found number `i` is not a button; put away `i`, left out `i`.
const RESTORE: usize = 1000;
const INCLUDE: usize = 2000;
/// Take it off the lists of ransomware protection.
const UNGUARD: usize = 3000;

/// What is shown of what was found.
const MOST: usize = 12;

struct Read {
    products: Vec<Product>,
    status: Result<Status, String>,
}

enum Msg {
    Read(Read),
    Found(Vec<Finding>),
    Quarantine(Vec<Quarantined>),
    Exclusions(Vec<Exclusion>),
    /// The lists of ransomware protection.
    Guarded(Vec<Exclusion>),
    /// What an administrator told is not so any more.
    Stale,
    Note(Note),
}

pub struct DefenderPage {
    read: Option<Read>,
    /// `None`: only an administrator may know, and nobody asked one yet.
    found: Option<Vec<Finding>>,
    quarantine: Option<Vec<Quarantined>>,
    exclusions: Option<Vec<Exclusion>>,
    guarded: Option<Vec<Exclusion>>,
    worker: Worker<Msg>,
    /// The scan (or update), which takes its time.
    scan: Worker<Note>,
    doing: Option<String>,
    armed: Armed,
}

fn read() -> Msg {
    Msg::Read(Read {
        products: defender::products().unwrap_or_default(),
        status: defender::status().map_err(|e| e.message()),
    })
}

fn found() -> Result<Msg, Note> {
    let v = errands::ask(&["virus", "found"]).map_err(|e| Some(e.note()))?;
    Ok(Msg::Found(
        v.iter().filter_map(|s| Finding::unpack(s)).collect(),
    ))
}

fn quarantine() -> Result<Msg, Note> {
    let v = errands::ask(&["virus", "quarantine"]).map_err(|e| Some(e.note()))?;
    let all = v
        .as_chunks::<3>()
        .0
        .iter()
        .map(|[name, place, when]| Quarantined {
            name: name.clone(),
            place: place.clone(),
            when: when.clone(),
        });
    Ok(Msg::Quarantine(all.collect()))
}

fn exclusions() -> Result<Msg, Note> {
    let v = errands::ask(&["virus", "exclusions"]).map_err(|e| Some(e.note()))?;
    Ok(Msg::Exclusions(pairs(&v)))
}

fn guarded() -> Result<Msg, Note> {
    // Often everybody may see them.
    if let Ok(all) = defender::guarded() {
        return Ok(Msg::Guarded(all));
    }
    let v = errands::ask(&["virus", "guarded"]).map_err(|e| Some(e.note()))?;
    Ok(Msg::Guarded(pairs(&v)))
}

/// What an errand told, two lines for each.
fn pairs(told: &[String]) -> Vec<Exclusion> {
    let pairs = told.as_chunks::<2>().0.iter();
    let all = pairs.filter_map(|[kind, what]| {
        Some(Exclusion {
            kind: Left::named(kind)?,
            what: what.clone(),
        })
    });
    all.collect()
}

/// Reads again after something was changed: without asking an administrator once more.
fn again(r: &Reply<Msg>, what: Option<fn() -> Result<Msg, Note>>) {
    // Defender takes a moment to know it itself.
    std::thread::sleep(Duration::from_millis(400));
    if !elevated::already() {
        r.send(Msg::Stale);
    }
    r.send(read());
    if elevated::already()
        && let Some(Ok(m)) = what.map(|w| w())
    {
        r.send(m);
    }
}

/// How well the antivirus does.
fn state(p: &Product) -> (&'static str, Tone) {
    match (p.running, p.up_to_date) {
        (Running::On, true) => ("On, and up to date", Tone::Good),
        (Running::On, false) => ("On, but out of date: it misses what is new", Tone::Warning),
        (Running::Snoozed, _) => ("Off for a while: nothing is checked", Tone::Warning),
        (Running::Expired, _) => ("No longer paid for: it may miss what is new", Tone::Danger),
        (Running::Off, _) => ("Off", Tone::Plain),
    }
}

fn severity(n: u32) -> &'static str {
    match n {
        1 => "Low",
        2 => "Moderate",
        4 => "High",
        5 => "Severe",
        _ => "Unknown",
    }
}

/// The day of "12/4/2026 6:58:40 PM (UTC)", as Defender writes it.
fn put_away(when: &str) -> &str {
    let day = when.split(' ').next().unwrap_or_default();
    let parts: Vec<&str> = day.split(['/', '.', '-']).collect();
    let number = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    match parts.len() == 3 && parts.iter().all(number) {
        true => day,
        false => when,
    }
}

fn became(b: Became) -> (&'static str, Tone) {
    match b {
        Became::Found => ("Nothing was done about it yet", Tone::Danger),
        Became::Cleaned => ("Cleaned", Tone::Plain),
        Became::Quarantined => ("Put away in the quarantine", Tone::Plain),
        Became::Removed => ("Removed", Tone::Plain),
        Became::Allowed => ("You allowed it", Tone::Warning),
        Became::Blocked => ("Blocked", Tone::Plain),
        Became::Failed => ("It could not be removed", Tone::Warning),
        Became::Unknown => ("It isn't known what became of it", Tone::Warning),
    }
}

/// A row for each part of the protection, only to be seen.
fn parts(s: &Status) -> Vec<Row> {
    let on = |glyph, title: &str, what: &str, on: Option<bool>| {
        let (word, tone) = match on {
            Some(true) => ("On", Tone::Good),
            Some(false) => ("Off", Tone::Danger),
            None => ("Windows doesn't say", Tone::Warning),
        };
        Row::new(glyph, title, word).tone(tone).detail(what)
    };
    let folders = match s.folders {
        Some(1) => Row::new('\u{E8B7}', "Ransomware protection", "On").tone(Tone::Good),
        Some(0) => Row::new(
            '\u{E8B7}',
            "Ransomware protection",
            "Off, as Windows has it",
        ),
        Some(_) => Row::new(
            '\u{E8B7}',
            "Ransomware protection",
            "Only noted, not kept away",
        )
        .tone(Tone::Warning),
        None => Row::new('\u{E8B7}', "Ransomware protection", "Windows doesn't say"),
    };
    let unwanted = match s.unwanted {
        Some(1) => Row::new('\u{E74D}', "Unwanted apps", "Blocked").tone(Tone::Good),
        Some(0) => Row::new('\u{E74D}', "Unwanted apps", "Not looked for"),
        Some(_) => Row::new('\u{E74D}', "Unwanted apps", "Only noted"),
        None => Row::new('\u{E74D}', "Unwanted apps", "Windows doesn't say"),
    };
    vec![
        on(
            '\u{EA18}',
            "Real-time protection",
            "Every file is looked at before it is opened",
            s.realtime,
        ),
        on(
            '\u{E9D9}',
            "Behavior",
            "Programs that act like harmful ones are stopped",
            s.behavior,
        ),
        on(
            '\u{E896}',
            "Downloads",
            "What comes from the internet is looked at",
            s.downloads,
        ),
        on(
            '\u{E774}',
            "Network",
            "Attacks from the network are stopped",
            s.network,
        ),
        on(
            '\u{E753}',
            "Cloud protection",
            match s.samples {
                Some(0) => "Microsoft is asked about what isn't known; you are asked about files",
                Some(2) => "Microsoft is asked about what isn't known; no files are sent",
                _ => "Microsoft is asked about what isn't known, and sent files",
            },
            s.cloud.map(|n| n != 0),
        ),
        on(
            '\u{E72E}',
            "Tamper protection",
            "Programs can't turn any of this off",
            s.tamper,
        ),
        folders.detail("Programs that aren't known can't change your documents and pictures"),
        unwanted.detail("Programs that bring others along, show advertising or slow the PC down"),
    ]
}

fn scan_text(s: &Status) -> String {
    let at = |t: Option<u64>| t.map_or("never".to_string(), when::when);
    format!(
        "Quick scan {} \u{B7} full scan {}",
        at(s.quick_scan),
        at(s.full_scan)
    )
}

impl DefenderPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            read: None,
            found: None,
            quarantine: None,
            exclusions: None,
            guarded: None,
            worker: Worker::new(win),
            scan: Worker::new(win),
            doing: None,
            armed: Armed::default(),
        };
        p.refresh();
        p
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(r) => {
                    if let Ok(s) = &r.status
                        && s.exclusions.is_some()
                    {
                        self.exclusions = s.exclusions.clone();
                    }
                    self.read = Some(r);
                }
                Msg::Found(v) => self.found = Some(v),
                Msg::Quarantine(v) => self.quarantine = Some(v),
                Msg::Exclusions(v) => self.exclusions = Some(v),
                Msg::Guarded(v) => self.guarded = Some(v),
                Msg::Stale => {
                    (self.found, self.quarantine, self.exclusions) = (None, None, None);
                    self.guarded = None;
                }
                Msg::Note(n) => note = n,
            }
        }
        note
    }

    /// Asks an administrator what only they may know.
    fn ask(&mut self, what: fn() -> Result<Msg, Note>) {
        self.worker.then(move |r| {
            r.send(match what() {
                Ok(m) => m,
                Err(n) => Msg::Note(n),
            });
        });
    }

    /// Has an administrator do it, and reads what came of it.
    fn have_done(
        &mut self,
        words: Vec<String>,
        good: &'static str,
        then: fn() -> Result<Msg, Note>,
    ) {
        self.worker.then(move |r| {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let note = errands::have_done(&words, good);
            if note.as_ref().is_some_and(|n| !n.1) {
                again(r, Some(then));
            }
            r.send(Msg::Note(note));
        });
    }

    fn start(&mut self, doing: &str, f: impl FnOnce() -> Note + Send + 'static) -> Note {
        if self.scan.busy() {
            return Some(("It is busy: stop it first".into(), true));
        }
        let now = String::from_utf16_lossy(&clock::now().time_short());
        self.doing = Some(format!("{doing} since {now}"));
        self.scan.then(move |r| r.send(f()));
        None
    }

    fn scan(&mut self, what: &str, s: Scan) -> Note {
        self.start(what, move || {
            Some(match defender::scan(&s) {
                Ok(Scanned::Clean) => ("The scan found nothing that is still there".into(), false),
                Ok(Scanned::Trouble) => (
                    "The scan found something, or was stopped: see What was found".into(),
                    true,
                ),
                Err(e) => (e, true),
            })
        })
    }

    /// Adds to what is left out: what is chosen in Files.
    fn exclude(&mut self, kind: Left, pick: Pick) {
        self.worker.then(move |r| {
            let picker = Picker {
                what: pick,
                title: match kind {
                    Left::Guarded => "A folder to guard",
                    Left::Trusted => "A program to trust",
                    _ => "Leave out of scans",
                }
                .into(),
                filters: match kind {
                    Left::Program | Left::Trusted => vec![("Programs".into(), "*.exe".into())],
                    _ => Vec::new(),
                },
                ..Default::default()
            };
            let Some(chosen) = filesapp::pick(&picker)
                .ok()
                .and_then(|v| v.into_iter().next())
            else {
                return;
            };
            let what = chosen.to_string_lossy().into_owned();
            let words = ["virus", "exclude", kind.name(), &what, "1"];
            let (good, then) = match kind {
                Left::Guarded => ("It is guarded now", Some(guarded as fn() -> _)),
                Left::Trusted => (
                    "It may change guarded folders now",
                    Some(guarded as fn() -> _),
                ),
                _ => ("It is left out of scans now", None),
            };
            let note = errands::have_done(&words, good);
            if note.as_ref().is_some_and(|n| !n.1) {
                again(r, then);
            }
            r.send(Msg::Note(note));
        });
    }

    fn scan_rows(&self, s: &Status) -> Vec<Row> {
        let mut rows = Vec::new();
        let look = Row::new(
            '\u{E721}',
            "Look for viruses",
            self.doing.clone().unwrap_or_else(|| scan_text(s)),
        );
        rows.push(match self.doing {
            Some(_) => look.tone(Tone::Warning).with(vec![button("Stop", STOP)]),
            None => look.with(vec![
                button("Quick", QUICK),
                button("Everything", FULL),
                button("A folder", FOLDER),
            ]),
        });
        rows.push(
            Row::new(
                '\u{E777}',
                "Before Windows starts",
                "Restarts the PC and looks for what hides while Windows runs: about 15 minutes",
            )
            .with(vec![self.armed.button("Restart and scan", OFFLINE)]),
        );
        let (age, tone) = match s.updated.map(|t| (when::when(t), when::days_since(t))) {
            None => ("Windows doesn't say when".to_string(), Tone::Warning),
            Some((at, 0..4)) => (format!("Updated {at}"), Tone::Plain),
            Some((at, _)) => (format!("Old: updated {at}"), Tone::Warning),
        };
        let mut definitions = Row::new(
            '\u{E895}',
            "What it knows viruses by",
            format!("{age} \u{B7} version {}", s.definitions),
        )
        .tone(tone);
        if self.doing.is_none() {
            definitions = definitions.with(vec![button("Update", UPDATE)]);
        }
        rows.push(definitions);
        rows
    }

    fn found_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        match &self.found {
            None => rows.push(
                Row::new(
                    '\u{E7BA}',
                    "What was found",
                    "Only an administrator may see it",
                )
                .with(vec![button("Show", FOUND)]),
            ),
            Some(v) if v.is_empty() => {
                rows.push(Row::new('\u{E73E}', "Nothing was found lately", ""));
            }
            Some(v) => {
                if v.iter().any(|f| f.active) {
                    let row = Row::new(
                        '\u{E7BA}',
                        "Something harmful is still there",
                        "Microsoft Defender can remove it",
                    );
                    rows.push(
                        row.tone(Tone::Danger)
                            .with(vec![self.armed.button("Remove it", CLEAN)]),
                    );
                }
                for f in v.iter().take(MOST) {
                    let (text, tone) = became(f.became());
                    let mut sub = format!("{} \u{B7} {text}", severity(f.severity));
                    if let Some(t) = f.when {
                        sub.push_str(&format!(" \u{B7} {}", when::when(t)));
                    }
                    let place = match f.places.as_slice() {
                        [] => String::new(),
                        [one] => one.clone(),
                        [one, more @ ..] => format!("{one} and {} more", more.len()),
                    };
                    let tone = if f.active { tone } else { Tone::Plain };
                    rows.push(Row::new('\u{E7BA}', &f.name, sub).tone(tone).detail(place));
                }
            }
        }
        match &self.quarantine {
            None => rows.push(
                Row::new(
                    '\u{E7B8}',
                    "Quarantine",
                    "Files that were put away, where they can do nothing",
                )
                .with(vec![button("Show", QUARANTINE)]),
            ),
            Some(v) if v.is_empty() => {
                rows.push(Row::new('\u{E7B8}', "The quarantine is empty", ""));
            }
            Some(v) => rows.extend(v.iter().enumerate().map(|(i, q)| {
                Row::new(
                    '\u{E7B8}',
                    &q.name,
                    format!("Put away {}", put_away(&q.when)),
                )
                .detail(&q.place)
                .with(vec![self.armed.button("Put it back", RESTORE + i)])
            })),
        }
        rows
    }

    /// The lists of ransomware protection (controlled folder access).
    fn guarded_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        match &self.guarded {
            None => rows.push(
                Row::new(
                    '\u{E8B7}',
                    "Guarded folders and trusted programs",
                    "Besides the ones Windows knows by itself",
                )
                .with(vec![button("Show", GUARDED)]),
            ),
            Some(v) if v.is_empty() => rows.push(Row::new(
                '\u{E8B7}',
                "Only Windows' usual folders are guarded",
                "Documents, Pictures, Desktop and the like",
            )),
            Some(v) => rows.extend(v.iter().enumerate().map(|(i, e)| {
                let (glyph, sub) = match e.kind {
                    Left::Guarded => ('\u{E8B7}', "Guarded"),
                    _ => ('\u{E71D}', "Trusted: it may change guarded folders"),
                };
                let row = Row::new(glyph, &e.what, sub);
                row.with(vec![self.armed.button("Take off", UNGUARD + i)])
            })),
        }
        rows.push(
            Row::new(
                '\u{E710}',
                "Guard a folder, or trust a program",
                "A program that was kept from saving, for one",
            )
            .with(vec![
                button("Folder", GUARD_FOLDER),
                self.armed.button("Program", TRUST_PROGRAM),
            ]),
        );
        rows
    }

    fn exclusion_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        match &self.exclusions {
            None => rows.push(
                Row::new(
                    '\u{E7B3}',
                    "What is left out",
                    "Only an administrator may see it",
                )
                .with(vec![button("Show", EXCLUSIONS)]),
            ),
            Some(v) if v.is_empty() => {
                rows.push(Row::new('\u{E73E}', "Nothing is left out", ""));
            }
            Some(v) => rows.extend(v.iter().enumerate().map(|(i, e)| {
                let (glyph, sub) = match e.kind {
                    _ if e.is_wide() => (
                        '\u{E7BA}',
                        "Nothing on all of this is looked at: harmful programs there go unseen",
                    ),
                    Left::Path => ('\u{E8B7}', "This file or folder is not looked at"),
                    Left::Program => ('\u{E71D}', "What this program opens is not looked at"),
                    Left::Extension => ('\u{E7C3}', "Files of this kind are not looked at"),
                    Left::Address => ('\u{E774}', "What comes from this address is not looked at"),
                    Left::Guarded | Left::Trusted => ('\u{E8B7}', ""),
                };
                let tone = if e.is_wide() {
                    Tone::Warning
                } else {
                    Tone::Plain
                };
                Row::new(glyph, &e.what, sub)
                    .tone(tone)
                    .with(vec![button("Look at it again", INCLUDE + i)])
            })),
        }
        rows.push(
            Row::new(
                '\u{E710}',
                "Leave something out",
                "Viruses in it are not found: only for what you are sure of",
            )
            .with(vec![
                self.armed.button("Folder", EXCLUDE_FOLDER),
                self.armed.button("File", EXCLUDE_FILE),
                self.armed.button("Program", EXCLUDE_PROGRAM),
            ]),
        );
        rows
    }
}

impl Source for DefenderPage {
    fn refresh(&mut self) {
        let news = self.quarantine.is_none();
        self.worker.run(move |r| {
            r.send(read());
            // An administrator is told without being asked.
            if news && elevated::already() {
                for what in [found, quarantine] {
                    if let Ok(m) = what() {
                        r.send(m);
                    }
                }
            }
        });
    }

    fn woke(&mut self) -> Note {
        let mut note = self.take();
        if let Some(n) = self.scan.take().pop() {
            self.doing = None;
            note = n;
            self.quarantine = None;
            self.refresh();
        }
        note
    }

    fn busy(&self) -> bool {
        self.scan.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        let Some(r) = &self.read else {
            let row = Row::new('\u{EA18}', "Reading\u{2026}", "");
            return vec![Group::new("", vec![row])];
        };
        let mut rows: Vec<Row> = r
            .products
            .iter()
            .map(|p| {
                let (text, tone) = state(p);
                Row::new('\u{EA18}', &p.name, text).tone(tone)
            })
            .collect();
        if rows.is_empty() {
            rows.push(match &r.status {
                Ok(s) if s.realtime == Some(true) => {
                    Row::new('\u{EA18}', "Microsoft Defender", "On").tone(Tone::Good)
                }
                _ => Row::new(
                    '\u{EA18}',
                    "No antivirus is known",
                    "Windows' Security Center doesn't run, or knows of none",
                )
                .tone(Tone::Danger),
            });
        }
        let s = match &r.status {
            Ok(s) => s,
            Err(e) => {
                let row = Row::new('\u{EA18}', "Microsoft Defender doesn't answer", e);
                rows.push(row.tone(Tone::Warning));
                return vec![Group::new("Antivirus", rows)];
            }
        };
        if s.idle() {
            rows.push(Row::new(
                '\u{EA18}',
                "Microsoft Defender rests",
                "Another antivirus does its work, and has what is below in its own window",
            ));
        }
        if s.restart {
            rows.push(
                Row::new(
                    '\u{E777}',
                    "Restart the PC",
                    "Only then something harmful is gone",
                )
                .tone(Tone::Danger),
            );
        }
        let mut groups = vec![Group::new("Antivirus", rows)];
        if !s.idle() {
            groups.push(Group::new("Scan", self.scan_rows(s)));
        }
        groups.push(Group::new("What was found", self.found_rows()));
        groups.push(Group::new("What it does", parts(s)).about(
            "Only shown here. Windows' tamper protection lets no program switch these, and \
             that is good: harmful ones would. They are switched in Windows Security, which \
             runs only with Explorer (Win+X, \"Bring Windows' desktop back\").",
        ));
        let on = s.folders == Some(1);
        groups.push(
            Group::new("Ransomware protection", self.guarded_rows()).about(match on {
                true => "Programs that aren't known can't change what is in these folders.",
                false => "It is off: this counts when it is on.",
            }),
        );
        groups.push(Group::new("Left out of scans", self.exclusion_rows()));
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let warn = |m: &str| Some((m.to_string(), true));
        match id {
            QUICK => {
                return self.scan("Looking where viruses usually are,", Scan::Quick);
            }
            FULL => {
                return self.scan("Looking through everything, which takes hours,", Scan::Full);
            }
            FOLDER => {
                // Choosing first: the scan has not begun until then.
                return self.start("Looking through a folder", || {
                    let picker = Picker {
                        title: "Look for viruses in".into(),
                        ..Default::default()
                    };
                    let chosen = filesapp::pick(&picker).ok()?.into_iter().next()?;
                    let s = Scan::Of(chosen.to_string_lossy().into_owned());
                    Some(match defender::scan(&s) {
                        Ok(Scanned::Clean) => ("Nothing was found there".into(), false),
                        Ok(Scanned::Trouble) => (
                            "Something was found there, or the scan was stopped".into(),
                            true,
                        ),
                        Err(e) => (e, true),
                    })
                });
            }
            STOP => self.worker.then(|r| {
                if let Err(e) = defender::stop_scan() {
                    r.send(Msg::Note(Some((e, true))));
                }
            }),
            OFFLINE => {
                if !self.armed.click(id, win) {
                    return warn(
                        "The PC restarts at once: save what you work on. Click again to do it.",
                    );
                }
                self.have_done(
                    vec!["virus".into(), "offline".into()],
                    "The PC restarts now",
                    found,
                );
            }
            UPDATE => {
                return self.start("Updating", || {
                    Some(match defender::update() {
                        Ok(()) => ("It knows the newest viruses".into(), false),
                        Err(e) => (e, true),
                    })
                });
            }
            FOUND => self.ask(found),
            QUARANTINE => self.ask(quarantine),
            EXCLUSIONS => self.ask(exclusions),
            GUARDED => self.ask(guarded),
            GUARD_FOLDER => self.exclude(Left::Guarded, Pick::Folder),
            TRUST_PROGRAM => {
                if !self.armed.click(id, win) {
                    return warn(
                        "The program you choose may change every guarded folder. Click again to \
                         choose it.",
                    );
                }
                self.exclude(Left::Trusted, Pick::File);
            }
            CLEAN => {
                if !self.armed.click(id, win) {
                    return warn("The files are removed for good. Click again to do it.");
                }
                self.have_done(
                    vec!["virus".into(), "clean".into()],
                    "It was removed",
                    found,
                );
            }
            EXCLUDE_FOLDER | EXCLUDE_FILE | EXCLUDE_PROGRAM => {
                if !self.armed.click(id, win) {
                    return warn(
                        "Viruses in what you choose are neither found nor stopped. Click again \
                         to choose it.",
                    );
                }
                match id {
                    EXCLUDE_FOLDER => self.exclude(Left::Path, Pick::Folder),
                    EXCLUDE_FILE => self.exclude(Left::Path, Pick::File),
                    _ => self.exclude(Left::Program, Pick::File),
                }
            }
            id if id >= UNGUARD => {
                let e = self.guarded.as_ref()?.get(id - UNGUARD)?.clone();
                if !self.armed.click(id, win) {
                    return None;
                }
                let words = ["virus", "exclude", e.kind.name(), &e.what, "0"];
                let words = words.map(String::from).to_vec();
                self.have_done(words, "It is off the list", guarded);
            }
            id if id >= INCLUDE => {
                let e = self.exclusions.as_ref()?.get(id - INCLUDE)?.clone();
                let words = ["virus", "exclude", e.kind.name(), &e.what, "0"];
                let words = words.map(String::from).to_vec();
                self.have_done(words, "It is looked at again", exclusions);
            }
            id if id >= RESTORE => {
                let q = self.quarantine.as_ref()?.get(id - RESTORE)?.clone();
                if !self.armed.click(id, win) {
                    return warn(
                        "It was put away because it is harmful, and can be opened again then. \
                         Click again to put it back.",
                    );
                }
                let words = ["virus", "restore", &q.name, &q.place];
                let words = words.map(String::from).to_vec();
                self.have_done(words, "It is back where it was", quarantine);
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_day_it_was_put_away() {
        assert_eq!(put_away("12/4/2026 6:58:40 PM (UTC)"), "12/4/2026");
        assert_eq!(put_away("04.12.2026 18:58:40 (UTC)"), "04.12.2026");
        for other in ["", "4. 12. 2026 18:58 (UTC)", "yesterday at 3"] {
            assert_eq!(put_away(other), other);
        }
    }

    #[test]
    fn says_how_well_it_does() {
        let p = |running, up_to_date| Product {
            name: "Made-up Antivirus".into(),
            running,
            up_to_date,
        };
        assert_eq!(state(&p(Running::On, true)).1, Tone::Good);
        assert_eq!(state(&p(Running::On, false)).1, Tone::Warning);
        assert_eq!(state(&p(Running::Expired, true)).1, Tone::Danger);
        let s = Status {
            realtime: Some(false),
            ..Default::default()
        };
        let rows = parts(&s);
        assert_eq!(rows[0].tone, Tone::Danger);
        assert!(rows[1].sub.contains("doesn't say"));
        // None of it can be switched.
        assert!(
            rows.iter()
                .all(|r| r.switch.is_none() && r.buttons.is_empty())
        );
    }
}
