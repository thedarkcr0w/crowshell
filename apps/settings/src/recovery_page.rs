//! Settings > Recovery: going back to a restore point (System Restore), starting Windows
//! another way (recovery options, the firmware, safe mode, the memory test), and what helps
//! when it doesn't start at all.
//!
//! Safe mode is for one start only (`bcd::safe_once`), so nobody gets stuck in it; what
//! msconfig set for every start is shown on top, with a button that undoes it.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/sr/systemrestore-class>
//! - <https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/shutdown>
//! - <https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/vssadmin>
//! - <https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/reagentc-command-line-options>

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use crow_win32::computer::{self, Start};
use crow_win32::hw::wmi::{Value, Wmi};
use crow_win32::registry::{self, Key, Root};
use crow_win32::wmido::Arg;
use crow_win32::{Win, clock, elevated, procs, shell};

use crate::backup::size_text;
use crate::computer_page::restart;
use crate::job::{self, Teller};
use crate::page::{Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button, choice};
use crate::{SEC_BACKUP, SEC_TROUBLE, bcd};

const READ: usize = 1;
const MAKE: usize = 2;
const FIELD: usize = 3;
const RESTART: usize = 4;
const NORMAL: usize = 5;
const OPTIONS: usize = 6;
const FIRMWARE: usize = 7;
const SAFE: usize = 8;
const SAFE_NET: usize = 9;
const MEMORY: usize = 10;
const DRIVE: usize = 11;
const RESET: usize = 12;
const TOOLS_ON: usize = 13;
const BACKUP: usize = 14;
const TROUBLE: usize = 15;
const MORE: usize = 16;
const QUICK: usize = 17;
/// Drive `d`'s protection: on, off, and so many percent; `PROTECT + 10 * d + what`.
const PROTECT: usize = 100;
/// Restore point `i`.
const POINT: usize = 1000;

/// How much of a drive restore points may take, in percent.
const SPACE: [u32; 4] = [3, 5, 10, 15];
/// What less room means.
const OLDER_GO: &str = "The oldest restore points that don't fit in any more are deleted";
/// Restore points that show before "Show all".
const FEW: usize = 6;

const SR_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore";
/// Minutes between restore points that programs make: 0 lets one be made at any time.
/// <https://learn.microsoft.com/en-us/windows/win32/sr/calling-srsetrestorepoint>
const SR_OFTEN: &str = "SystemRestorePointCreationFrequency";

#[derive(Clone, PartialEq, Eq, Debug)]
struct Point {
    number: u32,
    /// As Windows writes it: "20261210091300.000000-000".
    made: String,
    about: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Protected {
    letter: char,
    size: u64,
    /// At most, and now, for restore points; `None`: nothing is set aside.
    room: Option<(u64, u64)>,
}

impl Protected {
    /// How much of it restore points may take, in percent.
    fn percent(&self) -> u32 {
        let most = self.room.map_or(0, |r| r.0);
        (most as f64 / self.size.max(1) as f64 * 100.0).round() as u32
    }
}

/// What only an administrator may read.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
struct Known {
    points: Vec<Point>,
    drives: Vec<Protected>,
    /// Every start is in safe mode.
    safe: bool,
    /// Windows' recovery tools are there.
    tools: Option<bool>,
    /// When the PC doesn't start, Windows looks for help at Microsoft.
    quick: Option<bool>,
}

impl Known {
    /// A line the elevated half told.
    fn hear(&mut self, line: &str) {
        let (what, rest) = line.split_once(' ').unwrap_or((line, ""));
        let mut parts = rest.splitn(3, ' ');
        let mut next = || parts.next().unwrap_or_default();
        match what {
            "point" => {
                let (Ok(number), made, about) = (next().parse(), next(), next()) else {
                    return;
                };
                self.points.push(Point {
                    number,
                    made: made.into(),
                    about: about.into(),
                });
            }
            "drive" => {
                let (letter, size, room) = (next(), next(), next());
                let (Some(letter), Ok(size)) = (letter.chars().next(), size.parse()) else {
                    return;
                };
                let room = room
                    .split_once(' ')
                    .and_then(|(m, u)| Some((m.parse().ok()?, u.parse().ok()?)));
                self.drives.push(Protected { letter, size, room });
            }
            "safe" => self.safe = true,
            "tools" => self.tools = Some(rest == "on"),
            "quick" => self.quick = Some(rest == "on"),
            _ => {}
        }
    }
}

fn read() -> Option<Known> {
    let mut k = Known::default();
    let r = job::run("restore-list", &[], &AtomicBool::new(false), |l| k.hear(l));
    k.points.reverse(); // the newest first
    k.drives.sort_by_key(|d| d.letter);
    r.ok().map(|()| k)
}

/// A date of WMI's, in local time: "20261210091300.000000-000" (pure; unit tested).
/// <https://learn.microsoft.com/en-us/windows/win32/wmisdk/cim-datetime>
fn file_time(t: &str) -> Option<u64> {
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<u16>().ok();
    let (y, mo, d) = (n(0..4)?, n(4..6)?, n(6..8)?);
    let (h, mi, s) = (n(8..10)?, n(10..12)?, n(12..14)?);
    if y < 1601 || !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let days = clock::day_number(y, mo, d) - clock::day_number(1601, 1, 1);
    // Minutes ahead of UTC, at the end.
    let ahead: i64 = t.get(21..25).and_then(|z| z.parse().ok()).unwrap_or(0);
    let secs = days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(s);
    u64::try_from((secs - ahead * 60) * 10_000_000).ok()
}

fn date_text(t: &str) -> String {
    let Some(t) = file_time(t).and_then(clock::from_file_time) else {
        return "Windows doesn't say when".into();
    };
    let text = |u: Vec<u16>| String::from_utf16_lossy(&u);
    format!("{}, {}", text(t.date_short()), text(t.time_short()))
}

// --- What was set for the next start --------------------------------------------------------

fn kept(name: &str) -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join(name))
}

/// What the next start is, if we set it: "safe" or "memory".
const NEXT: &str = "next-start";
/// The boot entry made for safe mode.
const ENTRY: &str = "safe-mode-entry";

/// What was set for the next start and has not happened yet.
fn next_start() -> Option<String> {
    let f = kept(NEXT)?;
    let set = f.metadata().ok()?.modified().ok()?;
    let started = SystemTime::now().checked_sub(Duration::from_millis(procs::uptime_ms()))?;
    if set < started {
        let _ = std::fs::remove_file(f); // it has
        return None;
    }
    std::fs::read_to_string(f).ok()
}

fn keep(name: &str, text: Option<&str>) {
    let Some(f) = kept(name) else { return };
    let _ = match text {
        Some(t) => std::fs::write(f, t),
        None => std::fs::remove_file(f),
    };
}

enum Msg {
    Known(Option<Known>),
    /// The next start was set, or set back.
    Next,
    /// Going back to a restore point begins with a restart.
    Going,
    Done(Note),
}

pub struct RecoveryPage {
    worker: Worker<Msg>,
    known: Option<Known>,
    /// What is being done.
    doing: Option<&'static str>,
    next: Option<String>,
    going: bool,
    all: bool,
    form: Form<1>,
    armed: Armed,
}

impl RecoveryPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            worker: Worker::new(win),
            known: None,
            doing: None,
            next: next_start(),
            going: false,
            all: false,
            form: Form::default(),
            armed: Armed::default(),
        };
        if elevated::already() {
            p.read();
        }
        p
    }

    fn read(&mut self) {
        self.worker.then(|r| r.send(Msg::Known(read())));
    }

    /// Has an administrator do something, and reads again.
    fn admin(
        &mut self,
        doing: &'static str,
        what: &'static str,
        args: Vec<String>,
        good: &'static str,
    ) {
        self.doing = Some(doing);
        self.worker.then(move |r| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let mut said = String::new();
            let done = job::run(what, &args, &AtomicBool::new(false), |l| said = l.into());
            let worked = done.is_ok();
            match (what, worked) {
                ("safe", true) => {
                    if let Some(id) = said.strip_prefix("id ") {
                        keep(ENTRY, Some(id));
                    }
                    keep(NEXT, Some("safe"));
                }
                ("memory", true) => keep(NEXT, Some("memory")),
                ("normal", true) => {
                    keep(NEXT, None);
                    keep(ENTRY, None);
                }
                ("restore-to", true) => r.send(Msg::Going),
                _ => {}
            }
            r.send(Msg::Next);
            // "The service is disabled."
            let off = matches!(&done, Err(e) if e.code().0 as u32 & 0xFFFF == 1058);
            r.send(Msg::Done(match off {
                true => Some(("Turn protection of the drive on first".into(), true)),
                false => job::note(done, good, "It didn't work"),
            }));
            if worked && (what.starts_with("restore") || what == "normal" || what == "tools-on") {
                r.send(Msg::Known(read()));
            }
        });
    }

    fn make(&mut self) -> Note {
        let about = match self.form.get(0).trim() {
            "" => "Made in CrowShell".to_string(),
            t => t.chars().take(60).collect(),
        };
        self.form.clear();
        let doing = "Making it\u{2026} this can take a minute";
        self.admin(
            doing,
            "restore-make",
            vec![about],
            "The restore point was made",
        );
        None
    }

    /// What has to be known before anything else.
    fn top(&self) -> Option<Row> {
        let restart = self.armed.button("Restart now", RESTART);
        let normal = button("Start normally", NORMAL);
        let safe_now = computer::started() != Start::Normal;
        let always = self.known.as_ref().is_some_and(|k| k.safe);
        let next = self.next.as_deref();
        let (title, sub, buttons) = match (self.going, always, safe_now, next) {
            (true, ..) => (
                "Restart to go back",
                "Windows goes back to the restore point while it restarts",
                vec![restart],
            ),
            (_, true, ..) => (
                "Windows starts in safe mode every time",
                "Until it is told to start normally again",
                vec![normal, restart],
            ),
            (_, _, true, None) => (
                "Windows is in safe mode",
                "The next start is a normal one, if msconfig didn't say otherwise",
                vec![normal, restart],
            ),
            (.., Some("memory")) => (
                "The next start tests the memory",
                "It takes some minutes; Windows starts by itself afterwards",
                vec![button("Don't", NORMAL), restart],
            ),
            (.., Some(_)) => (
                "The next start is in safe mode",
                "With Windows' own desktop. The start after that is a normal one again",
                vec![normal, restart],
            ),
            _ => return None,
        };
        Some(
            Row::new('\u{E7BA}', title, sub)
                .tone(Tone::Warning)
                .with(buttons),
        )
    }

    fn restore_group(&self) -> Group {
        let about = "A restore point keeps Windows' files, its settings and programs as they \
                     are. Going back to one leaves documents and pictures alone.";
        let mut rows = Vec::new();
        let Some(k) = &self.known else {
            let row = match self.worker.busy() {
                true => Row::new('\u{E81C}', "Restore points", "Reading\u{2026}"),
                false => Row::new(
                    '\u{E81C}',
                    "Restore points",
                    "Windows shows them only to an administrator",
                )
                .with(vec![button("Show", READ)]),
            };
            return Group::new("System Restore", vec![row]).about(about);
        };
        let sub = self.doing.unwrap_or("Before trying something new");
        rows.push(
            Row::new('\u{E710}', "Make a restore point", sub)
                .field(self.form.field(0, "What it is for", FIELD, 200.0))
                .with(vec![crate::page::primary("Make", MAKE)]),
        );
        if k.points.is_empty() {
            rows.push(Row::new(
                '\u{E81C}',
                "No restore points",
                "None was made yet",
            ));
        }
        let shown = if self.all { usize::MAX } else { FEW };
        for (i, p) in k.points.iter().enumerate().take(shown) {
            rows.push(
                Row::new('\u{E81C}', &p.about, date_text(&p.made))
                    .with(vec![self.armed.button("Go back to it", POINT + i)]),
            );
        }
        if k.points.len() > shown {
            let title = format!("Show all {}", k.points.len());
            rows.push(Row::pick(title, false, MORE));
        }
        Group::new("System Restore", rows).about(about)
    }

    fn drives_group(&self) -> Option<Group> {
        let k = self.known.as_ref()?;
        let rows = k.drives.iter().enumerate().map(|(i, d)| {
            let id = PROTECT + 10 * i;
            let sub = match d.room {
                None => "No room is set aside for restore points: it is off".to_string(),
                Some((most, now)) => format!(
                    "{} in use, {} at most",
                    size_text(now),
                    match most {
                        m if m >= d.size => "all of it".to_string(),
                        m => size_text(m),
                    }
                ),
            };
            let mut buttons = Vec::new();
            match d.room {
                None => buttons.push(button("Turn on", id)),
                Some(_) => {
                    for (n, p) in SPACE.iter().enumerate() {
                        let id = id + 2 + n;
                        buttons.push(match self.armed.is(id) {
                            true => self.armed.button("", id),
                            false => choice(format!("{p}%"), d.percent() == *p, id),
                        });
                    }
                    // Its restore points go with it.
                    buttons.push(self.armed.button("Turn off", id + 1));
                }
            }
            let name = format!("Drive {}:", d.letter);
            Row::new('\u{EDA2}', name, sub).with(buttons)
        });
        let about = "Turning it off for a drive also deletes the drive's restore points.";
        Some(Group::new("Protected drives", rows.collect()).about(about))
    }

    /// The drive whose button this is, and which of them.
    fn protect(&self, id: usize) -> Option<(&Protected, usize)> {
        if !(PROTECT..POINT).contains(&id) {
            return None;
        }
        let drive = self.known.as_ref()?.drives.get((id - PROTECT) / 10)?;
        Some((drive, (id - PROTECT) % 10))
    }

    /// What such a button does is asked twice: it can't be undone.
    fn asks(&self, id: usize) -> bool {
        match self.protect(id) {
            Some((_, 0)) => false,
            Some((d, n @ 2..)) => SPACE.get(n - 2).is_some_and(|p| *p < d.percent()),
            _ => true,
        }
    }

    fn start_group(&self) -> Group {
        let a = &self.armed;
        let rows = vec![
            Row::new(
                '\u{E90F}',
                "Recovery options",
                "Repairing the start, going back, command prompt, another system",
            )
            .with(vec![a.button("Restart there", OPTIONS)]),
            Row::new(
                '\u{E81C}',
                "Point-in-time restore",
                "All as it was in the last three days, files too: in Recovery options, under \
                 Troubleshoot",
            ),
            Row::new(
                '\u{E950}',
                "Firmware settings",
                "The UEFI setup, or BIOS, where it can be asked for",
            )
            .with(vec![a.button("Restart there", FIRMWARE)]),
            Row::new(
                '\u{EA18}',
                "Safe mode",
                "With only what Windows needs, for one start",
            )
            .detail("Where the drive is encrypted, have its recovery key at hand")
            .with(vec![
                a.button("Safe mode", SAFE),
                a.button("With network", SAFE_NET),
            ]),
            Row::new(
                '\u{E777}',
                "Normal start",
                "Undoes safe mode, whoever set it",
            )
            .with(vec![button("Back to normal", NORMAL)]),
            Row::new(
                '\u{EEA0}',
                "Memory test",
                "When the PC crashes for no reason; before Windows starts",
            )
            .with(vec![button("Test at the next start", MEMORY)]),
        ];
        Group::new("Start another way", rows).asks()
    }

    fn last_group(&self) -> Group {
        let tools = match self.known.as_ref().and_then(|k| k.tools) {
            Some(false) => Row::new(
                '\u{E90F}',
                "Windows' recovery tools are off",
                "Recovery options and resetting need them",
            )
            .tone(Tone::Warning)
            .with(vec![button("Turn on", TOOLS_ON)]),
            Some(true) => Row::new(
                '\u{E90F}',
                "Windows' recovery tools",
                "They are there when Windows doesn't start",
            ),
            None => Row::new(
                '\u{E90F}',
                "Windows' recovery tools",
                "Windows tells only an administrator whether they are there",
            ),
        };
        let quick = match self.known.as_ref().map(|k| k.quick) {
            Some(Some(on)) => Some(
                Row::new(
                    '\u{E896}',
                    "Help from the internet",
                    "When the PC doesn't start, Windows looks for what helps at Microsoft",
                )
                .switched(on, QUICK),
            ),
            _ => None, // another line says that only an administrator may know
        };
        let reset = if Path::new(&elevated::system32(RESET_EXE)).exists() {
            Row::new(
                '\u{E72C}',
                "Reset this PC",
                "Windows anew, with or without your files",
            )
            .with(vec![button("Start", RESET)])
        } else {
            Row::new(
                '\u{E72C}',
                "Reset this PC",
                "This Windows can't from here. Recovery options has it, under Troubleshoot",
            )
        };
        let mut rows = vec![tools];
        rows.extend(quick);
        rows.extend([
            Row::new(
                '\u{E88E}',
                "Recovery drive",
                "A USB stick that starts the PC. What is on it is deleted",
            )
            .with(vec![button("Make one", DRIVE)]),
            reset,
            Row::new(
                '\u{E90F}',
                "Troubleshooting",
                "Repairs Windows' files, and more",
            )
            .with(vec![button("Open", TROUBLE)]),
            Row::new('\u{EDA2}', "Backup", "Copies of your own files")
                .with(vec![button("Open", BACKUP)]),
        ]);
        Group::new("When Windows is broken", rows)
    }
}

const RESET_EXE: &str = "systemreset.exe";

/// Opens a program of Windows' that needs no Explorer.
fn open(exe: &str) -> Note {
    let e = shell::run(&elevated::system32(exe), "").err()?;
    Some((format!("Can't open it: {}", e.message()), true))
}

impl Source for RecoveryPage {
    fn refresh(&mut self) {
        self.next = next_start();
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Known(k) => self.known = k.or(self.known.take()),
                Msg::Next => self.next = next_start(),
                Msg::Going => self.going = true,
                Msg::Done(n) => {
                    self.doing = None;
                    note = n;
                }
            }
        }
        note
    }

    fn busy(&self) -> bool {
        self.worker.busy() || self.going
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut v = Vec::new();
        v.extend(self.top().map(|r| Group::new("", vec![r])));
        v.push(self.restore_group());
        v.extend(self.drives_group());
        v.push(self.start_group());
        v.push(self.last_group());
        v
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            READ => self.read(),
            MAKE => return self.make(),
            FIELD => self.form.focus = Some(0),
            MORE => self.all = true,
            BACKUP => crate::go(win, SEC_BACKUP),
            TROUBLE => crate::go(win, SEC_TROUBLE),
            DRIVE => return open("RecoveryDrive.exe"),
            RESET => return open(RESET_EXE),
            QUICK => {
                let on = self.known.as_ref()?.quick?;
                let to = if on { "off" } else { "on" };
                self.admin("", "quick", vec![to.into()], "It was changed");
            }
            TOOLS_ON => self.admin("", "tools-on", Vec::new(), "They are on"),
            NORMAL => {
                let made = kept(ENTRY).and_then(|f| std::fs::read_to_string(f).ok());
                let args = made.into_iter().collect();
                self.admin("", "normal", args, "Windows starts normally");
            }
            MEMORY => self.admin("", "memory", Vec::new(), "Restart when it suits you"),
            // The rest is clicked twice.
            id if self.asks(id) && !self.armed.click(id, win) => {
                return matches!(self.protect(id), Some((_, 2..))).then(|| (OLDER_GO.into(), true));
            }
            RESTART => return restart(),
            OPTIONS => {
                self.worker.then(|r| {
                    let code = job::done(SHUTDOWN, "/r /o /t 0");
                    let done = elevated::error_of(code);
                    r.send(Msg::Done(job::note(
                        done,
                        "Restarting\u{2026}",
                        "It didn't work",
                    )));
                });
            }
            FIRMWARE => {
                let good = "Restarting\u{2026}";
                self.admin("", "firmware", Vec::new(), good);
            }
            SAFE | SAFE_NET => {
                let kind = if id == SAFE { "minimal" } else { "network" };
                let good = "The next start is in safe mode";
                self.admin("", "safe", vec![kind.into()], good);
            }
            id if id >= POINT => {
                let n = self.known.as_ref()?.points.get(id - POINT)?.number;
                let good = "Restart to go back to it";
                self.admin(
                    "Getting ready\u{2026}",
                    "restore-to",
                    vec![n.to_string()],
                    good,
                );
            }
            id => {
                let (drive, what) = self.protect(id)?;
                let drive = drive.letter.to_string();
                let (what, args) = match what {
                    0 => ("restore-on", vec![drive]),
                    1 => ("restore-off", vec![drive]),
                    n => ("restore-room", vec![drive, SPACE.get(n - 2)?.to_string()]),
                };
                self.admin("", what, args, "It was changed");
            }
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        self.form.focus?;
        Some(match self.form.typed(c) {
            Typed::Done => self.make(),
            _ => None,
        })
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}

// --- As an administrator ----------------------------------------------------------------------

const SHUTDOWN: &str = "shutdown.exe";
const SR: &str = r"root\default";

fn drive_arg(s: &str) -> Option<char> {
    let mut c = s.chars();
    match (c.next(), c.next()) {
        (Some(d), None) if d.is_ascii_alphabetic() => Some(d.to_ascii_uppercase()),
        _ => None,
    }
}

/// Calls a method of System Restore's: the exit code.
fn system_restore(method: &str, args: &[(&str, Arg<'_>)]) -> u32 {
    match Wmi::connect(SR).and_then(|w| w.run_method("SystemRestore", method, args)) {
        Ok(n) => n.unwrap_or(0),
        Err(e) => elevated::code_of(&Err(e)),
    }
}

fn make_point(about: &str) -> u32 {
    // "If an application calls it while a restore point was created within 24 hours, none is
    // created", unless this value says otherwise; it is put back as it was.
    let key = Key::new(Root::LocalMachine, SR_KEY);
    let before = registry::value(&key, SR_OFTEN).ok().flatten();
    let _ = crate::computer_page::set_number(SR_KEY, SR_OFTEN, 0);
    let args = [
        ("Description", Arg::Text(about)),
        ("RestorePointType", Arg::Number(12)), // MODIFY_SETTINGS
        ("EventType", Arg::Number(100)),       // BEGIN_SYSTEM_CHANGE
    ];
    let code = system_restore("CreateRestorePoint", &args);
    let _ = match before {
        Some(v) => registry::set(&key, &v),
        None => registry::delete_value(&key, SR_OFTEN),
    };
    code
}

fn tell_all(t: &mut Teller) {
    if let Ok(w) = Wmi::connect(SR) {
        let props = ["SequenceNumber", "CreationTime", "Description"];
        for r in w
            .query("SELECT * FROM SystemRestore", &props)
            .unwrap_or_default()
        {
            if let (Some(n), Some(made)) = (r[0].number(), r[1].text()) {
                let about = r[2].text().unwrap_or("Restore point");
                t.tell(&format!("point {n} {made} {about}"));
            }
        }
    }
    if let Ok(w) = Wmi::connect(r"root\cimv2") {
        let text = |v: &Value| v.text().map(str::to_string);
        let number = |v: &Value| v.number().map(|n| n as u64);
        let rooms = w
            .query(
                "SELECT * FROM Win32_ShadowStorage",
                &["Volume", "MaxSpace", "UsedSpace"],
            )
            .unwrap_or_default();
        let volumes = w
            .query(
                "SELECT * FROM Win32_Volume WHERE DriveType = 3",
                &["DeviceID", "DriveLetter", "Capacity", "FileSystem"],
            )
            .unwrap_or_default();
        for v in volumes {
            let (Some(id), Some(letter), Some(size)) = (text(&v[0]), text(&v[1]), number(&v[2]))
            else {
                continue;
            };
            if v[3].text() != Some("NTFS") {
                continue; // it keeps no restore points
            }
            // The reference has it with its backslashes doubled.
            let id = id.replace('\\', r"\\");
            let room = rooms
                .iter()
                .find(|r| r[0].text().is_some_and(|t| t.contains(&id)));
            let room = room.and_then(|r| Some((number(&r[1])?, number(&r[2])?)));
            let room = match room {
                Some((most, now)) => format!(" {most} {now}"),
                None => String::new(),
            };
            t.tell(&format!("drive {letter} {size}{room}"));
        }
    }
    // The system that runs, and the one that starts by itself.
    for id in ["{current}", "{default}"] {
        let safe = job::output("bcdedit.exe", &format!("/enum {id}"))
            .map(|(l, _)| bcd::parse(&l).iter().any(|e| e.get("safeboot").is_some()));
        // A start set for once isn't every start.
        if safe.unwrap_or(false) && (id == "{default}" || computer::started() == Start::Normal) {
            t.tell("safe");
            break;
        }
    }
    if let Ok((lines, 0)) = job::output("reagentc.exe", "/info") {
        // The place it is in, which is said only when it is on.
        let on = lines
            .iter()
            .any(|l| l.to_lowercase().contains("globalroot"));
        t.tell(if on { "tools on" } else { "tools off" });
    }
    if let Some(on) = quick_recovery().and_then(|x| cloud_state(&x)) {
        t.tell(if on { "quick on" } else { "quick off" });
    }
}

/// Windows' quick machine recovery, as it is set: its XML. An administrator's only.
/// <https://learn.microsoft.com/en-us/windows/configuration/quick-machine-recovery/>
fn quick_recovery() -> Option<String> {
    let (lines, code) = job::output("reagentc.exe", "/getrecoverysettings").ok()?;
    let all = lines.join("\n");
    let from = all.find("<WindowsRE")?;
    let end = "</WindowsRE>";
    let to = all.find(end)? + end.len();
    (code == 0 && from < to).then(|| all[from..to].to_string())
}

/// Whether help is looked for: the state of `CloudRemediation`. (Pure; unit tested.)
fn cloud_state(xml: &str) -> Option<bool> {
    let rest = &xml[xml.find("<CloudRemediation")?..];
    let tag = &rest[..rest.find('>')?];
    let value = tag.split("state=\"").nth(1)?.split('"').next()?;
    Some(value == "1")
}

/// The same with that changed. (Pure; unit tested.)
fn with_cloud_state(xml: &str, on: bool) -> Option<String> {
    let from = xml.find("<CloudRemediation")?;
    let to = from + xml[from..].find('>')? + 1;
    let state = u8::from(on);
    Some(format!(
        "<?xml version='1.0' encoding='utf-8'?>\n{}<CloudRemediation state=\"{state}\" />{}",
        &xml[..from],
        &xml[to..]
    ))
}

fn set_quick_recovery(on: bool) -> u32 {
    use std::io::Write;
    let Some(new) = quick_recovery().and_then(|x| with_cloud_state(&x, on)) else {
        return job::WRONG;
    };
    // A file of our own, which nobody made before; it may hold the password of a Wi-Fi.
    let name = format!("crowshell-recovery-{}.xml", std::process::id());
    let file = std::env::temp_dir().join(name);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .and_then(|mut f| f.write_all(new.as_bytes()));
    let code = match written {
        Ok(()) => job::done(
            "reagentc.exe",
            &format!("/setrecoverysettings /path \"{}\"", file.to_string_lossy()),
        ),
        Err(_) => job::WRONG,
    };
    let _ = std::fs::remove_file(&file);
    code
}

/// This page's part of [`job::command`].
pub fn job(what: &str, args: &[&str], t: &mut Teller) -> Option<u32> {
    let wrong = Some(job::WRONG);
    match (what, args) {
        ("restore-list", []) => {
            tell_all(t);
            Some(0)
        }
        ("restore-make", [about]) => Some(make_point(about)),
        ("restore-to", [n]) => match n.parse::<i32>() {
            Ok(n) => Some(system_restore(
                "Restore",
                &[("SequenceNumber", Arg::Number(n))],
            )),
            Err(_) => wrong,
        },
        ("restore-on" | "restore-off", [d]) => {
            let Some(d) = drive_arg(d) else {
                return wrong;
            };
            let drive = format!("{d}:\\");
            let method = match what {
                "restore-on" => "Enable",
                _ => "Disable",
            };
            Some(system_restore(method, &[("Drive", Arg::Text(&drive))]))
        }
        ("restore-room", [d, percent]) => match (drive_arg(d), percent.parse::<u32>()) {
            (Some(d), Ok(p @ 1..=50)) => Some(job::done(
                "vssadmin.exe",
                &format!("resize shadowstorage /for={d}: /on={d}: /maxsize={p}%"),
            )),
            _ => wrong,
        },
        ("firmware", []) => Some(job::done(SHUTDOWN, "/r /fw /t 0")),
        ("safe", [kind]) => match bcd::safe_once(*kind == "network") {
            Ok(id) => {
                t.tell(&format!("id {id}"));
                Some(0)
            }
            Err(code) => Some(code),
        },
        ("normal", made) => Some(bcd::normal(made.first().copied())),
        ("memory", []) => Some(bcd::set("/bootsequence {memdiag}")),
        ("quick", [to @ ("on" | "off")]) => Some(set_quick_recovery(*to == "on")),
        ("tools-on", []) => Some(job::done("reagentc.exe", "/enable")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_what_is_told() {
        let mut k = Known::default();
        for l in [
            "point 61 20261210091300.000000-000 Scheduled Checkpoint",
            "drive C: 1000000 100 50",
            "drive D: 2000",
            "safe",
            "tools off",
            "nonsense",
            "point x",
        ] {
            k.hear(l);
        }
        assert_eq!(k.points.len(), 1);
        assert_eq!(k.points[0].about, "Scheduled Checkpoint");
        assert_eq!(k.drives[0].room, Some((100, 50)));
        assert_eq!((k.drives[1].letter, k.drives[1].room), ('D', None));
        assert!(k.safe && k.tools == Some(false));
    }

    #[test]
    fn what_deletes_restore_points_is_asked_twice() {
        let mut k = Known::default();
        k.hear("drive C: 1000 100 50"); // 10 %
        k.hear("drive D: 2000");
        let p = RecoveryPage {
            worker: Worker::new(None),
            known: Some(k),
            doing: None,
            next: None,
            going: false,
            all: false,
            form: Form::default(),
            armed: Armed::default(),
        };
        let asks = |id: usize| p.asks(PROTECT + id);
        assert!(!asks(0) && asks(1));
        assert_eq!([2, 3, 4, 5].map(asks), [true, true, false, false]);
        assert!(!asks(10)); // turning D on
        assert!(p.asks(RESTART) && p.asks(POINT));
        assert_eq!(
            p.protect(PROTECT + 13).map(|x| (x.0.letter, x.1)),
            Some(('D', 3))
        );
    }

    #[test]
    fn reads_and_changes_quick_recovery() {
        let xml = "<WindowsRE>\n<CloudRemediation state=\"1\" />\n\
                   <AutoRemediation state=\"0\" totalwaittime=\"2400\"/>\n</WindowsRE>";
        assert_eq!(cloud_state(xml), Some(true));
        let off = with_cloud_state(xml, false).unwrap();
        assert_eq!(cloud_state(&off), Some(false));
        assert!(off.contains("totalwaittime") && off.ends_with("</WindowsRE>"));
        assert_eq!(cloud_state("<WindowsRE/>"), None);
    }

    #[test]
    fn reads_dates() {
        // 1970-01-01 in UTC.
        let unix = 116_444_736_000_000_000;
        assert_eq!(file_time("19700101000000.000000-000"), Some(unix));
        assert_eq!(file_time("19700101020000.000000+120"), Some(unix));
        assert_eq!(
            file_time("19700101000001.000000-000"),
            Some(unix + 10_000_000)
        );
        assert_eq!(file_time("never"), None);
        assert_eq!(file_time("19701301000000.000000-000"), None);
    }

    #[test]
    fn takes_only_what_it_knows() {
        let mut t = Teller::nowhere();
        let w = Some(job::WRONG);
        assert_eq!(job("restore-on", &["C: & x"], &mut t), w);
        assert_eq!(job("restore-room", &["C", "90"], &mut t), w);
        assert_eq!(job("restore-to", &["x"], &mut t), w);
        assert_eq!(job("unknown", &[], &mut t), None);
    }
}
