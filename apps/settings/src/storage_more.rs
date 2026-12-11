//! The lower part of Settings > Storage: what Windows leaves behind (Disk Cleanup's
//! handlers), cleaning up by itself (`crate::cleanup`), looking after the drives (what
//! "Optimize drives" did), and where the user's folders are.

use std::collections::HashMap;

use crow_win32::diskcleanup::{self, Leftover};
use crow_win32::disks::{self, Volume};
use crow_win32::elevated::{self, Teller, unword, word};
use crow_win32::files::{self, Known};
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::{Win, events, partition, tasksched};

use crate::cleanup::{Plan, When};
use crate::elevate;
use crate::page::{
    Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice, primary,
};
use crate::storage_page::size_text;

/// The first id of this part; the page's own are smaller.
pub const FIRST: usize = 1000;
const LOOK: usize = 1000;
const CLEAN: usize = 1001;
const SCHEDULE: usize = 1002;
const COMPACT: usize = 1003;
const UNCOMPACT: usize = 1004;
const MANAGE: usize = 1005;
const NAME: usize = 1006;
const SAVE_NAME: usize = 1007;
const CANCEL: usize = 1008;
const WHEN: usize = 1020;
const DAYS: usize = 1030;
const LEFTOVER: usize = 1100;
/// Drive `i`.
const OPTIMIZE: usize = 1200;
const RENAME: usize = 1300;
/// Folder `i`.
const MOVE: usize = 1400;
const BACK: usize = 1500;

const DEFRAG: &str = r"\Microsoft\Windows\Defrag\ScheduledDefrag";

/// Handlers of Windows' in plain words: name, what they find, and whether it is better kept
/// unless the user wants it gone.
#[rustfmt::skip]
const WORDS: [(&str, &str, &str, bool); 22] = [
    ("Update Cleanup", "Old updates", "Updates that newer ones replaced; they can't be taken off any more", false),
    ("Previous Installations", "The Windows before this one", "There is no going back to it then", true),
    ("Temporary Files", "Temporary files of Windows", "Windows' and everybody's, older than a week", false),
    ("Temporary Setup Files", "Setup's temporary files", "Left behind by installing Windows", false),
    ("Windows ESD installation files", "Windows' installation files", "\"Reset this PC\" needs them", true),
    ("Device Driver Packages", "Old drivers", "There is no going back to an older driver then", true),
    ("Delivery Optimization Files", "Updates kept for other PCs", "Downloaded updates, kept to share them", false),
    ("D3D Shader Cache", "Shader cache", "Games make it again, and start slower once", false),
    ("Thumbnail Cache", "Thumbnails", "Small pictures of files, made again when they are needed", false),
    ("System error memory dump files", "Blue screen records (large)", "What was in memory when Windows stopped", false),
    ("System error minidump files", "Blue screen records", "Manage > Events tells the crashes without them too", false),
    ("Windows Error Reporting Files", "Error reports", "Waiting to be sent to Microsoft, or sent", false),
    ("Windows Defender", "Virus protection's leftovers", "Old files of Microsoft Defender", false),
    ("Internet Cache Files", "Old web cache", "Pages kept by programs that show them", false),
    ("Downloaded Program Files", "Old web programs", "ActiveX controls of Internet Explorer", false),
    ("Setup Log Files", "Setup logs", "What Windows wrote down while it was installed", false),
    ("Windows Upgrade Log Files", "Upgrade logs", "What Windows wrote down while it was upgraded", false),
    ("Windows Reset Log Files", "Reset logs", "What Windows wrote down while it was reset", false),
    ("Upgrade Discarded Files", "Upgrade leftovers", "Files an upgrade had no place for", true),
    ("Old ChkDsk Files", "Pieces of damaged files", "Found when a drive was checked", true),
    ("BranchCache", "BranchCache", "A company's files, kept for other PCs", false),
    ("Diagnostic Data Viewer database files", "Diagnostic data", "What was shown of the reports to Microsoft", false),
];

const FOLDERS: [(Known, char, &str, &str); 6] = [
    (Known::Documents, '\u{E8A5}', "Documents", "Documents"),
    (Known::Downloads, '\u{E896}', "Downloads", "Downloads"),
    (Known::Pictures, '\u{EB9F}', "Pictures", "Pictures"),
    (Known::Music, '\u{EC4F}', "Music", "Music"),
    (Known::Videos, '\u{E714}', "Videos", "Videos"),
    (Known::Desktop, '\u{E7F4}', "Desktop", "Desktop"),
];

/// A drive that stays in the PC.
struct Drive {
    letter: char,
    volume: Volume,
    /// "Samsung SSD 990, healthy".
    disk: String,
    tone: Tone,
    optimized: Option<u64>,
}

struct Found {
    drives: Vec<Drive>,
    /// Windows optimizes the drives by itself, and when it last did.
    schedule: Option<(bool, Option<u64>)>,
    pools: Vec<(String, &'static str, u64)>,
}

enum Msg {
    Found(Found),
    Leftover(Leftover),
    Progress(String),
    /// What the elevated run did, and what to say.
    Done(Note),
    /// The Documents folder and so on, when one was chosen.
    Folder(usize, Option<String>),
}

pub struct More {
    found: Option<Found>,
    leftovers: Option<Vec<(Leftover, bool)>>,
    plan: Plan,
    doing: Option<String>,
    /// The drive whose name is typed, by its volume: the list may be read again meanwhile.
    naming: Option<String>,
    name: Form<1>,
    armed: Armed,
    worker: Worker<Msg>,
}

/// The letter at the end of "The storage optimizer successfully completed retrim on (C:)".
fn letter_in(message: &str) -> Option<char> {
    let at = message.rfind(":)")?;
    let c = message[..at].chars().next_back()?;
    c.is_ascii_uppercase().then_some(c)
}

/// When each drive was last optimized, as Windows wrote it down.
fn optimized() -> HashMap<char, u64> {
    let q = events::Query {
        log: "Application".into(),
        source: Some("Microsoft-Windows-Defrag".into()),
        ..Default::default()
    };
    let mut out = HashMap::new();
    for e in events::read(&q, 60).unwrap_or_default() {
        if e.id == 258
            && let Some(c) = letter_in(&e.message)
        {
            out.entry(c).or_insert(e.time);
        }
    }
    out
}

fn read() -> Found {
    let optimized = optimized();
    let mut drives = Vec::new();
    for d in disks::list() {
        if d.removable || d.bus == "USB" {
            continue;
        }
        let trouble = !d.health.trouble().is_empty();
        let (how, tone) = match (trouble, d.health.known()) {
            (true, _) => (", needs attention", Tone::Danger),
            (false, true) => (", healthy", Tone::Plain),
            (false, false) => ("", Tone::Plain),
        };
        for v in d.parts.iter().filter_map(|p| p.volume.clone()) {
            let Some(letter) = v.letter().filter(|_| !v.fs.is_empty()) else {
                continue;
            };
            drives.push(Drive {
                letter,
                volume: v,
                disk: format!("{}{how}", d.name),
                tone,
                optimized: optimized.get(&letter).copied(),
            });
        }
    }
    drives.sort_by_key(|d| d.letter);
    Found {
        drives,
        schedule: tasksched::look(DEFRAG),
        pools: partition::pools(),
    }
}

fn day(t: u64) -> String {
    crow_win32::clock::from_file_time(t)
        .map(|t| String::from_utf16_lossy(&t.date_short()))
        .unwrap_or_default()
}

/// A `FILETIME` of seconds since 1970.
fn file_time(s: u64) -> u64 {
    (s + 11_644_473_600) * 10_000_000
}

fn words(key: &str) -> Option<&'static (&'static str, &'static str, &'static str, bool)> {
    WORDS.iter().find(|w| w.0 == key)
}

impl More {
    pub fn new(win: Option<Win>) -> Self {
        let mut m = Self {
            found: None,
            leftovers: None,
            plan: Plan::load(),
            doing: None,
            naming: None,
            name: Form::default(),
            armed: Armed::default(),
            worker: Worker::new(win),
        };
        m.read_again();
        m.take();
        m
    }

    fn read_again(&mut self) {
        self.worker.run(|r| r.send(Msg::Found(read())));
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Found(f) => self.found = Some(f),
                Msg::Leftover(l) => {
                    let keep = words(&l.key).is_some_and(|w| w.3);
                    let list = self.leftovers.get_or_insert_default();
                    list.push((l, !keep));
                    list.sort_by_key(|l| std::cmp::Reverse(l.0.bytes));
                }
                Msg::Progress(p) => self.doing = Some(p),
                Msg::Done(n) => {
                    self.doing = None;
                    note = n.or(note);
                }
                Msg::Folder(_, None) => {}
                Msg::Folder(i, Some(path)) => note = move_folder(i, &path),
            }
        }
        note
    }

    /// Has something done as an administrator.
    fn ask(&mut self, doing: &str, args: String, good: &'static str) {
        if self.doing.is_some() {
            return;
        }
        self.doing = Some(doing.to_string());
        let doing = doing.to_string();
        self.worker.then(move |r| {
            let end = elevate::ask(&args, |l| {
                if let Some(n) = l.strip_prefix("% ") {
                    r.send(Msg::Progress(format!("{doing} \u{B7} {n}%")));
                }
            });
            r.send(Msg::Done(match end {
                Ok(()) => Some((good.into(), false)),
                Err(n) => n,
            }));
            r.send(Msg::Found(read()));
        });
    }

    fn look(&mut self) {
        if self.doing.is_some() {
            return;
        }
        self.doing = Some("Looking; this can take a minute".into());
        self.leftovers = None;
        self.worker.then(|r| {
            let mut none = true;
            let end = elevate::ask("leftovers", |l| {
                let parts: Vec<&str> = l.split('\t').collect();
                if let [key, name, about, bytes] = parts[..] {
                    none = false;
                    r.send(Msg::Leftover(Leftover {
                        key: key.into(),
                        name: name.into(),
                        about: about.into(),
                        bytes: bytes.parse().unwrap_or(0),
                    }));
                }
            });
            r.send(Msg::Done(match end {
                Ok(()) if none => Some(("Windows left nothing behind".into(), false)),
                Ok(()) => None,
                Err(n) => n,
            }));
        });
    }

    fn chosen(&self) -> (Vec<String>, u64) {
        let list = self.leftovers.iter().flatten().filter(|l| l.1);
        let keys: Vec<String> = list.clone().map(|l| l.0.key.clone()).collect();
        (keys, list.map(|l| l.0.bytes).sum())
    }

    fn clean(&mut self) {
        let keys: Vec<String> = self.chosen().0.iter().map(|k| word(k)).collect();
        if keys.is_empty() {
            return;
        }
        self.ask(
            "Cleaning up; this can take a while",
            format!("clean {}", keys.join(",")),
            "Cleaned up",
        );
        self.leftovers = None;
    }

    fn set_plan(&mut self, plan: Plan) {
        self.plan = plan;
        self.worker.then(move |r| {
            r.send(Msg::Done(
                plan.choose()
                    .err()
                    .map(|e| (format!("Windows didn't take it: {e}"), true)),
            ));
        });
    }

    fn save_name(&mut self) -> Note {
        let id = self.naming.take()?;
        let name = self.name.get(0).trim().to_string();
        self.name.clear();
        let args = format!("label {} {}", word(&id), word(&format!("={name}")));
        self.ask("Renaming the drive", args, "The drive has its new name");
        None
    }

    fn leftover_group(&self) -> Group {
        let title = "What Windows leaves behind";
        let busy = self.doing.is_some();
        let mut rows = Vec::new();
        match &self.leftovers {
            None => {
                let row = Row::new(
                    '\u{E74D}',
                    "Old updates, caches, reports",
                    self.doing
                        .as_deref()
                        .unwrap_or("Windows shows an administrator what can go"),
                );
                rows.push(match busy {
                    true => row.tone(Tone::Warning),
                    false => row.with(vec![button("Look", LOOK)]),
                });
            }
            Some(list) => {
                let (keys, bytes) = self.chosen();
                let sub = match &self.doing {
                    Some(d) => d.clone(),
                    None if keys.is_empty() => "Nothing is chosen".into(),
                    None => format!("{} chosen", keys.len()),
                };
                let row = Row::new('\u{E74D}', size_text(bytes), sub);
                rows.push(match (busy, keys.is_empty()) {
                    (true, _) => row.tone(Tone::Warning),
                    (_, true) => row,
                    _ if self.armed.is(CLEAN) => {
                        row.with(vec![self.armed.button("Clean up", CLEAN)])
                    }
                    _ => row.with(vec![primary("Clean up", CLEAN)]),
                });
                for (i, (l, on)) in list.iter().enumerate() {
                    let (name, about) = match words(&l.key) {
                        Some(w) => (w.1.to_string(), w.2.to_string()),
                        None => (l.name.clone(), l.about.clone()),
                    };
                    let keep = words(&l.key).is_some_and(|w| w.3);
                    rows.push(
                        Row::new(
                            '\u{E7B8}',
                            name,
                            format!("{} \u{B7} {about}", size_text(l.bytes)),
                        )
                        .tone(if keep { Tone::Warning } else { Tone::Plain })
                        .switched(*on, LEFTOVER + i),
                    );
                }
            }
        }
        Group::new(title, rows)
    }

    fn plan_group(&self) -> Group {
        let p = &self.plan;
        let last = match p.last {
            Some((t, b)) => format!("Last on {}: {} freed", day(file_time(t)), size_text(b)),
            None => "Temporary files older than a week, and old files in the Recycle Bin".into(),
        };
        let when = Row::new('\u{E823}', "Clean up by itself", last).with(vec![
            choice("Never", p.when == When::Never, WHEN),
            choice("Every week", p.when == When::Weekly, WHEN + 1),
            choice("When space is low", p.when == When::Low, WHEN + 2),
        ]);
        let mut rows = vec![when];
        if p.when != When::Never {
            let days = [
                (14, "14 days"),
                (30, "30 days"),
                (60, "60 days"),
                (0, "Never"),
            ];
            let choices = days
                .iter()
                .enumerate()
                .map(|(i, (d, l))| choice(*l, p.days == *d, DAYS + i));
            rows.push(
                Row::new(
                    '\u{E74D}',
                    "Delete from the Recycle Bin after",
                    "They can't be brought back then",
                )
                .with(choices.collect()),
            );
        }
        Group::new("By itself", rows)
    }

    fn drive_group(&self) -> Group {
        let Some(f) = &self.found else {
            let row = Row::new('\u{EDA2}', "Reading\u{2026}", "");
            return Group::new("Looking after the drives", vec![row]);
        };
        let mut rows = Vec::new();
        for (i, d) in f.drives.iter().enumerate() {
            let name = match d.volume.label.is_empty() {
                true => format!("{}:", d.letter),
                false => format!("{}: {}", d.letter, d.volume.label),
            };
            let when = match d.optimized {
                Some(t) => format!("optimized on {}", day(t)),
                None => "Windows doesn't say when it was optimized".into(),
            };
            let mut buttons = vec![button("Rename", RENAME + i)];
            if self.doing.is_none() {
                buttons.insert(0, button("Optimize", OPTIMIZE + i));
            }
            rows.push(
                Row::new('\u{EDA2}', name, format!("{} \u{B7} {when}", d.disk))
                    .tone(d.tone)
                    .with(buttons),
            );
            if self.naming.as_ref() == Some(&d.volume.id) {
                rows.push(
                    Row::new(
                        '\u{E8AC}',
                        "Its new name",
                        "Up to 32 letters; none is fine too",
                    )
                    .field(self.name.field(0, "No name", NAME, 180.0))
                    .with(vec![button("Cancel", CANCEL), primary("Rename", SAVE_NAME)]),
                );
            }
        }
        if let Some((on, last)) = f.schedule {
            let sub = match last {
                Some(t) => format!("Windows does it while the PC is idle, last on {}", day(t)),
                None => "Windows does it while the PC is idle".into(),
            };
            rows.push(
                Row::new('\u{E823}', "Optimize the drives regularly", sub).switched(on, SCHEDULE),
            );
        }
        rows.push(
            Row::new(
                '\u{E7B8}',
                "Windows' own files",
                "Compressed, they take about 2 GB less; programs may start a little slower",
            )
            .with(match self.doing {
                None => vec![
                    self.armed.button("Compress", COMPACT),
                    self.armed.button("As they were", UNCOMPACT),
                ],
                Some(_) => Vec::new(),
            }),
        );
        for (name, health, size) in &f.pools {
            let sub = format!("Storage Spaces \u{B7} {health} \u{B7} {}", size_text(*size));
            rows.push(Row::new('\u{EDA2}', name, sub).tone(match *health {
                "Healthy" => Tone::Good,
                _ => Tone::Warning,
            }));
        }
        rows.push(
            Row::new(
                '\u{E90F}',
                "Format, partitions, how the disks are",
                "In Manage, with the health of each disk",
            )
            .with(vec![button("Open Manage", MANAGE)]),
        );
        let about = match &self.doing {
            Some(d) if self.leftovers.is_none() => format!("{d}\u{2026}"),
            _ => "Optimizing tells an SSD what is free, and puts files on a hard disk in order."
                .into(),
        };
        Group::new("Looking after the drives", rows)
            .about(about)
            .asks()
    }

    fn folder_group(&self) -> Group {
        let home = files::known_folder(Known::Profile).unwrap_or_default();
        let rows = FOLDERS
            .iter()
            .enumerate()
            .map(|(i, (k, glyph, name, usual))| {
                let path = files::known_folder(*k);
                let mut buttons = vec![button("Change\u{2026}", MOVE + i)];
                let at_home = format!("{home}\\{usual}");
                if path
                    .as_ref()
                    .is_some_and(|p| !p.eq_ignore_ascii_case(&at_home))
                {
                    buttons.insert(0, button("Usual place", BACK + i));
                }
                Row::new(
                    *glyph,
                    *name,
                    path.unwrap_or_else(|| "Windows doesn't say".into()),
                )
                .with(buttons)
            });
        Group::new("Where your files are", rows.collect()).about(
            "Programs save into the folder that is chosen here. Files in the old one stay \
             there: move them over in Files.",
        )
    }
}

fn move_folder(i: usize, path: &str) -> Note {
    let (k, _, name, _) = *FOLDERS.get(i)?;
    // A drive itself, or Windows' folders, are no place for it.
    let deep = path.trim_end_matches('\\').matches('\\').count() >= 1;
    let windows = std::env::var("SystemRoot")
        .unwrap_or_default()
        .to_lowercase();
    if !deep || (!windows.is_empty() && path.to_lowercase().starts_with(&windows)) {
        return Some((format!("{name} can't be there: choose a folder"), true));
    }
    Some(match files::set_known_folder(k, path) {
        Ok(()) => (format!("{name} is {path} now"), false),
        Err(e) => (format!("Not changed: {}", e.message()), true),
    })
}

impl Source for More {
    fn refresh(&mut self) {
        self.plan = Plan::load();
        if self.doing.is_none() {
            self.read_again();
        }
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        self.doing.is_some() || self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        vec![
            self.leftover_group(),
            self.plan_group(),
            self.drive_group(),
            self.folder_group(),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        self.name.focus = (id == NAME).then_some(0);
        match id {
            LOOK => self.look(),
            CLEAN => {
                if self.armed.click(id, win) {
                    self.clean();
                }
            }
            SCHEDULE => {
                let (on, _) = self.found.as_ref()?.schedule?;
                let args = format!("optimize schedule {}", if on { "off" } else { "on" });
                self.ask("Changing the schedule", args, "Changed");
            }
            COMPACT | UNCOMPACT => {
                if self.armed.click(id, win) {
                    let (to, doing) = match id {
                        COMPACT => ("always", "Compressing Windows; this can take 20 minutes"),
                        _ => ("never", "Putting Windows back; this can take 20 minutes"),
                    };
                    self.ask(doing, format!("compact {to}"), "Done");
                }
            }
            MANAGE => {
                let exe = std::env::current_exe().ok()?;
                let exe = exe.parent()?.join("crowshell-manage.exe");
                let r = crow_win32::shell::run(&exe.to_string_lossy(), "disks");
                return r
                    .err()
                    .map(|e| (format!("Can't start it: {}", e.message()), true));
            }
            NAME => {}
            SAVE_NAME => return self.save_name(),
            CANCEL => self.naming = None,
            id if id >= BACK => {
                let home = files::known_folder(Known::Profile)?;
                let usual = FOLDERS.get(id - BACK)?.3;
                let path = format!("{home}\\{usual}");
                let _ = std::fs::create_dir_all(&path);
                return move_folder(id - BACK, &path);
            }
            id if id >= MOVE => {
                let i = id - MOVE;
                let (k, _, name, _) = *FOLDERS.get(i)?;
                let picker = Picker {
                    what: Pick::Folder,
                    title: format!("{name}: choose a folder"),
                    start: files::known_folder(k).map(Into::into),
                    ..Default::default()
                };
                self.worker.then(move |r| {
                    let v = filesapp::pick(&picker).unwrap_or_default();
                    let one = v.first().map(|p| p.to_string_lossy().into_owned());
                    r.send(Msg::Folder(i, one));
                });
            }
            id if id >= RENAME => {
                let i = id - RENAME;
                let v = &self.found.as_ref()?.drives.get(i)?.volume;
                let (id, label) = (v.id.clone(), v.label.clone());
                self.name.clear();
                self.name.text[0].paste(&label);
                self.name.focus = Some(0);
                self.naming = Some(id);
            }
            id if id >= OPTIMIZE => {
                let c = self.found.as_ref()?.drives.get(id - OPTIMIZE)?.letter;
                self.ask(
                    &format!("Optimizing {c}:"),
                    format!("optimize {c}"),
                    "The drive is optimized",
                );
            }
            id if id >= LEFTOVER => {
                let l = self.leftovers.as_mut()?.get_mut(id - LEFTOVER)?;
                l.1 = !l.1;
            }
            id if id >= DAYS => {
                let days = *[14, 30, 60, 0].get(id - DAYS)?;
                self.set_plan(Plan { days, ..self.plan });
            }
            id => {
                let when = *[When::Never, When::Weekly, When::Low].get(id.checked_sub(WHEN)?)?;
                self.set_plan(Plan { when, ..self.plan });
            }
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        // NTFS allows 32 characters.
        if !c.is_control() && self.name.get(0).chars().count() >= 32 {
            return self.name.focus.map(|_| None);
        }
        match self.name.typed(c) {
            Typed::Nothing => None,
            Typed::Done => Some(self.save_name()),
            Typed::Left => {
                self.naming = None;
                Some(None)
            }
            Typed::Changed => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        self.name.pasted(text);
    }
}

// --- As an administrator ---------------------------------------------------------------------

/// The drive Windows is on.
fn windows_drive() -> String {
    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\"
}

/// The last percentage in some output of defrag.exe, whatever its encoding. (Pure; unit
/// tested.)
fn percent(output: &[u8]) -> Option<u32> {
    let text: Vec<u8> = output.iter().copied().filter(|b| *b != 0).collect();
    let at = text.iter().rposition(|b| *b == b'%')?;
    let digits: Vec<u8> = text[..at]
        .iter()
        .rev()
        .skip_while(|b| **b == b' ')
        .take_while(|b| b.is_ascii_digit())
        .copied()
        .collect();
    let n: String = digits.iter().rev().map(|b| *b as char).collect();
    n.parse().ok().filter(|n| *n <= 100)
}

/// <https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/defrag>
fn optimize(letter: char, t: &mut Teller) -> Result<(), String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let mut p = std::process::Command::new(elevated::system32("defrag.exe"))
        .args([format!("{letter}:").as_str(), "/O", "/U"])
        .creation_flags(NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut out) = p.stdout.take() {
        let mut buf = [0u8; 512];
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
            if let Some(n) = percent(&buf[..n]) {
                t.say(&format!("% {n}"));
            }
        }
    }
    match p.wait().map_err(|e| e.to_string())?.code() {
        Some(0) => Ok(()),
        Some(n) => Err(format!("defrag says error 0x{n:X}")),
        None => Err("it ended early".into()),
    }
}

pub fn command(what: &str, args: &[&str], t: &mut Teller) -> Result<(), String> {
    let wrong = || "Settings doesn't know how to do that".to_string();
    let text = |e: crow_win32::Error| e.message();
    match (what, args) {
        ("leftovers", []) => {
            diskcleanup::find(&windows_drive(), |l| {
                let clean = |s: &str| s.replace('\t', " ");
                t.say(&format!(
                    "{}\t{}\t{}\t{}",
                    clean(&l.key),
                    clean(&l.name),
                    clean(&l.about),
                    l.bytes
                ));
            });
            Ok(())
        }
        ("clean", [keys]) => {
            let mut first = Ok(());
            for k in keys.split(',') {
                let key = unword(k).ok_or_else(wrong)?;
                let r = diskcleanup::clean(&key, &windows_drive());
                if let (Ok(()), Err(e)) = (&first, r) {
                    first = Err(format!("{key}: {}", e.message()));
                }
            }
            first
        }
        ("label", [id, name]) => {
            let id = unword(id).ok_or_else(wrong)?;
            let name = unword(name).ok_or_else(wrong)?;
            let name = name.strip_prefix('=').ok_or_else(wrong)?;
            let all = disks::list();
            let mut volumes = all
                .iter()
                .flat_map(|d| &d.parts)
                .filter_map(|p| p.volume.as_ref());
            let v = volumes.find(|v| v.id == id).ok_or_else(wrong)?;
            disks::set_label(v, name).map_err(text)
        }
        ("optimize", ["schedule", to]) => tasksched::set_enabled(DEFRAG, *to == "on").map_err(text),
        ("optimize", [letter]) => {
            let mut c = letter.chars();
            match (c.next(), c.next()) {
                (Some(l @ 'A'..='Z'), None) => optimize(l, t),
                _ => Err(wrong()),
            }
        }
        ("compact", [to @ ("always" | "never")]) => {
            let exe = elevated::system32("compact.exe");
            match elevated::quietly(&exe, &format!("/CompactOS:{to}")).map_err(text)? {
                0 => Ok(()),
                n => Err(format!("compact says error {n}")),
            }
        }
        _ => Err(wrong()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_windows_wrote() {
        let m = "The storage optimizer successfully completed retrim on SSD1 (G:)";
        assert_eq!(letter_in(m), Some('G'));
        assert_eq!(letter_in("on (C:)"), Some('C'));
        assert_eq!(letter_in("nothing"), None);
        assert_eq!(percent(b"Retrim: 45% complete...\r"), Some(45));
        assert_eq!(percent(b"4\x005\x00%\x00"), Some(45));
        assert_eq!(percent(b"100 %"), Some(100));
        assert_eq!(percent(b"nothing"), None);
        assert_eq!(file_time(0), 116_444_736_000_000_000);
    }

    #[test]
    fn only_known_orders_are_taken() {
        let mut t = Teller::open("nobody");
        for (what, args) in [
            ("optimize", &["C: /X"][..]),
            ("compact", &["query"]),
            ("label", &["00"]),
            ("clean", &["zz"]),
        ] {
            assert!(command(what, args, &mut t).is_err(), "{what}");
        }
    }
}
