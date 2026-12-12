//! Settings > System properties, as Windows' sysdm.cpl: the PC's name and workgroup, whether
//! Windows is activated, performance (visual effects, what the processor prefers, virtual
//! memory), how Windows starts and what it does after a crash, and the users' folders.
//!
//! What needs an administrator is done by this program run elevated (`job.rs`).

use crow_win32::computer::{self, Group as Member};
use crow_win32::effects::{self, Effect};
use crow_win32::hw::wmi::Wmi;
use crow_win32::registry::{self, Key, Kind, Root, Value};
use crow_win32::{Win, elevated, filesapp, session, shell, sysinfo};

use crate::backup::size_text;
use crate::job::{self, Teller};
use crate::page::{
    Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, asks, button, choice,
};
use crate::{SEC_RATING, SEC_RECOVERY, SEC_REMOTE, bcd};

const CRASH: &str = r"SYSTEM\CurrentControlSet\Control\CrashControl";
const PRIORITY: &str = r"SYSTEM\CurrentControlSet\Control\PriorityControl";
const MEMORY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";
const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

const RENAME: usize = 1;
const DESCRIBE: usize = 2;
const JOIN: usize = 3;
const DOMAIN: usize = 4;
const RESTART: usize = 5;
const KEY: usize = 6;
const BEST_LOOK: usize = 7;
const BEST_SPEED: usize = 8;
const USUAL: usize = 9;
const SHOW_EFFECTS: usize = 10;
const PROGRAMS: usize = 11;
const BACKGROUND: usize = 12;
const AUTO_PAGING: usize = 13;
const READ_BOOT: usize = 14;
const WAIT: usize = 15;
const AUTO_RESTART: usize = 16;
const OVERWRITE: usize = 17;
const LOG: usize = 18;
const ENVIRONMENT: usize = 19;
const DEVICES: usize = 20;
const PROTECTION: usize = 21;
const REMOTE: usize = 22;
const RATING: usize = 23;
const MEASURE: usize = 24;
const REPORT: usize = 25;
/// Text box `i`.
const FIELD: usize = 40;
const DUMP: usize = 50;
/// Choice `i` of [`MENU_DELAYS`] is `MENU_DELAY + i`.
const MENU_DELAY: usize = 90;
const EFFECT: usize = 100;
/// System `i` of the boot menu.
const BOOT: usize = 200;
/// Drive `d`'s virtual memory: Windows' size, none, or one typed; `PAGING + 10 * d + what`.
const PAGING: usize = 1000;

// The text boxes.
const F_NAME: usize = 0;
const F_ABOUT: usize = 1;
const F_GROUP: usize = 2;
const F_WAIT: usize = 3;
const F_PAGING: usize = 4;

/// What is written down when Windows crashes.
/// <https://learn.microsoft.com/en-us/troubleshoot/windows-server/performance/memory-dump-file-options>
const DUMPS: [(u32, &str); 5] = [
    (0, "Nothing"),
    (3, "Small"),
    (2, "Kernel"),
    (7, "Automatic"),
    (1, "Everything"),
];

/// How long submenus wait, in milliseconds (Windows has 400).
const MENU_DELAYS: [(u32, &str); 5] = [
    (0, "At once"),
    (100, "0.1 s"),
    (200, "0.2 s"),
    (400, "0.4 s"),
    (1000, "1 s"),
];

/// The choice nearest to what Windows has, which may be any. (Pure; unit tested.)
fn nearest_delay(ms: u32) -> u32 {
    let all = MENU_DELAYS.iter().map(|d| d.0);
    all.min_by_key(|d| d.abs_diff(ms)).unwrap_or(400)
}

// --- Virtual memory --------------------------------------------------------------------------

/// Where Windows keeps memory on drives: its `PagingFiles` value.
/// <https://learn.microsoft.com/en-us/troubleshoot/windows-client/performance/how-to-determine-the-appropriate-page-file-size-for-64-bit-versions-of-windows>
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Paging {
    /// Windows decides.
    Auto,
    /// Drives, with the least and the most MB: 0 and 0 is as large as Windows likes.
    Own(Vec<(char, u32, u32)>),
}

/// Reads one line of the value; `None` when it is something else (pure; unit tested).
fn paging_line(line: &str) -> Option<(char, u32, u32)> {
    const FILE: &str = r":\pagefile.sys";
    let line = line.trim();
    let drive = line
        .chars()
        .next()
        .filter(|c| c.is_ascii_alphabetic() || *c == '?')?;
    let rest = line[1..].to_lowercase();
    let rest = rest.strip_prefix(FILE)?;
    let mut numbers = rest.split_whitespace().map(str::parse::<u32>);
    let (least, most) = match (numbers.next(), numbers.next(), numbers.next()) {
        (None, ..) => (0, 0),
        (Some(Ok(a)), Some(Ok(b)), None) if a <= b => (a, b),
        _ => return None,
    };
    Some((drive.to_ascii_uppercase(), least, most))
}

impl Paging {
    /// `None` for what we would not understand, and so not change.
    pub fn parse<S: AsRef<str>>(lines: &[S]) -> Option<Self> {
        let v: Vec<_> = lines
            .iter()
            .map(|l| paging_line(l.as_ref()))
            .collect::<Option<_>>()?;
        match v.iter().any(|p| p.0 == '?') {
            true => Some(Paging::Auto),
            false => Some(Paging::Own(v)),
        }
    }

    pub fn lines(&self) -> Vec<String> {
        match self {
            Paging::Auto => vec![r"?:\pagefile.sys".into()],
            Paging::Own(v) => v
                .iter()
                .map(|(d, a, b)| format!(r"{d}:\pagefile.sys {a} {b}"))
                .collect(),
        }
    }

    fn of(&self, drive: char) -> Option<(u32, u32)> {
        match self {
            Paging::Auto => None,
            Paging::Own(v) => v.iter().find(|p| p.0 == drive).map(|p| (p.1, p.2)),
        }
    }

    fn with(&self, drive: char, size: Option<(u32, u32)>) -> Self {
        let mut v = match self {
            Paging::Auto => Vec::new(),
            Paging::Own(v) => v.clone(),
        };
        v.retain(|p| p.0 != drive);
        v.extend(size.map(|(a, b)| (drive, a, b)));
        v.sort_unstable();
        Paging::Own(v)
    }

    fn read() -> Option<Self> {
        let key = Key::new(Root::LocalMachine, MEMORY);
        match registry::value(&key, "PagingFiles").ok()? {
            Some(v) => Self::parse(&v.texts()),
            None => Some(Paging::Own(Vec::new())),
        }
    }
}

/// "4096", or "4096 8192": the least and the most MB (pure; unit tested).
fn paging_size(text: &str) -> Option<(u32, u32)> {
    let v: Vec<u32> = text
        .split([' ', '-', ','])
        .filter(|s| !s.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let (least, most) = match v[..] {
        [one] => (one, one),
        [least, most] => (least, most),
        _ => return None,
    };
    // Windows' own least; more than a TB is a slip of the finger.
    (least >= 16 && least <= most && most <= 1 << 20).then_some((least, most))
}

// --- What is read ---------------------------------------------------------------------------

pub fn number(key: &str, name: &str) -> Option<u32> {
    let v = registry::value(&Key::new(Root::LocalMachine, key), name).ok()??;
    v.number().map(|n| n as u32)
}

pub fn text(key: &str, name: &str) -> Option<String> {
    let v = registry::value(&Key::new(Root::LocalMachine, key), name).ok()??;
    v.texts()
        .into_iter()
        .next()
        .filter(|t| !t.trim().is_empty())
}

pub fn product_id() -> Option<String> {
    text(VERSION, "ProductId")
}

/// Whether Windows is activated, and in words. Slow: worker threads only, with COM.
/// <https://learn.microsoft.com/en-us/previous-versions/windows/desktop/sppwmi/softwarelicensingproduct>
pub fn activation() -> Option<(bool, String)> {
    let w = Wmi::connect(r"root\cimv2").ok()?;
    let rows = w
        .query(
            "SELECT LicenseStatus, PartialProductKey FROM SoftwareLicensingProduct WHERE \
             ApplicationID='55c92734-d682-4d71-983e-d6ec3f16059f' AND PartialProductKey IS NOT NULL",
            &["LicenseStatus", "PartialProductKey"],
        )
        .ok()?;
    let row = rows
        .iter()
        .max_by_key(|r| (r[0].number() == Some(1.0)) as u8)?;
    let words = match row[0].number()? as u32 {
        1 => "Windows is activated",
        2 | 3 | 6 => "Windows is not activated yet",
        4 => "This copy of Windows is not genuine",
        _ => "Windows is not activated",
    };
    let key = row[1].text().unwrap_or_default();
    Some((
        words == "Windows is activated",
        format!("{words} \u{B7} key ends in {key}"),
    ))
}

struct Profile {
    path: String,
    here: bool,
    size: Option<u64>,
}

fn profiles() -> Option<Vec<Profile>> {
    let w = Wmi::connect(r"root\cimv2").ok()?;
    let rows = w
        .query(
            "SELECT * FROM Win32_UserProfile WHERE Special = FALSE",
            &["LocalPath", "Loaded"],
        )
        .ok()?;
    let list = rows.iter().filter_map(|r| {
        Some(Profile {
            path: r[0].text()?.to_string(),
            here: r[1].number() == Some(1.0),
            size: None,
        })
    });
    Some(list.collect())
}

/// MB set aside and in use.
fn paging_used() -> Option<(u32, u32)> {
    let w = Wmi::connect(r"root\cimv2").ok()?;
    let props = ["AllocatedBaseSize", "CurrentUsage"];
    let rows = w.query("SELECT * FROM Win32_PageFileUsage", &props).ok()?;
    let sum = |i: usize| rows.iter().filter_map(|r| r[i].number()).sum::<f64>() as u32;
    Some((sum(0), sum(1)))
}

/// The boot menu: seconds, and the systems (id, name, whether it is the usual one).
#[derive(Clone, Default)]
struct Boot {
    wait: Option<u32>,
    list: Vec<(String, String, bool)>,
}

enum Msg {
    Activation(Option<(bool, String)>),
    Profiles(Option<Vec<Profile>>),
    Size(String, u64),
    Used(Option<(u32, u32)>),
    Boot(Boot),
    Done(Note),
}

pub struct ComputerPage {
    worker: Worker<Msg>,
    /// What changes something, and measuring: not behind reading.
    doing: Worker<Msg>,
    name: String,
    next: Option<String>,
    about: Option<String>,
    group: Member,
    activation: Option<Option<(bool, String)>>,
    profiles: Option<Option<Vec<Profile>>>,
    measuring: bool,
    effects_open: bool,
    priority: Option<u32>,
    paging: Option<Paging>,
    used: Option<(u32, u32)>,
    /// The drive whose own size is being typed.
    typing: Option<char>,
    /// The fixed drives, and what is free on them.
    drives: Vec<(char, Option<u64>)>,
    boot: Option<Boot>,
    /// Windows has to start again for what was changed.
    restart: bool,
    form: Form<5>,
    armed: Armed,
}

impl ComputerPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            worker: Worker::new(win),
            doing: Worker::new(win),
            name: String::new(),
            next: None,
            about: None,
            group: Member::Unknown,
            activation: None,
            profiles: None,
            measuring: false,
            effects_open: false,
            priority: None,
            paging: None,
            used: None,
            typing: None,
            drives: Vec::new(),
            boot: None,
            restart: false,
            form: Form::default(),
            armed: Armed::default(),
        };
        p.look();
        p.worker.run(|r| {
            r.send(Msg::Used(paging_used()));
            r.send(Msg::Profiles(profiles()));
            if elevated::already() {
                r.send(Msg::Boot(read_boot()));
            }
            r.send(Msg::Activation(activation()));
        });
        p
    }

    /// Reads again what is quick to read.
    fn look(&mut self) {
        self.name = sysinfo::device_name();
        self.next = computer::next_name();
        self.about = computer::description();
        self.group = computer::group();
        self.priority = number(PRIORITY, "Win32PrioritySeparation");
        self.paging = Paging::read();
        self.drives = crow_win32::files::drives_here()
            .into_iter()
            .filter(|d| crow_win32::files::is_on_fixed_drive(&d.root))
            .filter_map(|d| Some((d.root.chars().next()?, d.free)))
            .collect();
    }

    /// Has an administrator do something.
    fn admin(&mut self, what: &'static str, args: Vec<String>, good: &'static str) {
        self.doing.then(move |r| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let done = job::quick(what, &args);
            r.send(Msg::Done(job::note(done, good, "Not changed")));
        });
    }

    fn rename(&mut self) -> Note {
        let name = self.form.get(F_NAME).trim().to_string();
        if let Err(why) = computer::name_fits(&name) {
            return Some((why.into(), true));
        }
        self.form.focus = None;
        self.restart = true;
        self.admin("name", vec![name], "It gets its new name when it restarts");
        None
    }

    fn describe(&mut self) -> Note {
        let t = self.form.get(F_ABOUT).trim().to_string();
        if t.chars().count() > 48 {
            return Some(("A description has at most 48 characters".into(), true));
        }
        self.form.focus = None;
        self.admin("describe", vec![t], "The description was changed");
        None
    }

    fn join(&mut self) -> Note {
        let name = self.form.get(F_GROUP).trim().to_string();
        if let Err(why) = computer::name_fits(&name) {
            return Some((why.replace("A name", "A workgroup's name"), true));
        }
        self.form.focus = None;
        self.restart = true;
        self.admin("workgroup", vec![name], "It joins when it restarts");
        None
    }

    fn wait(&mut self) -> Note {
        match self.form.get(F_WAIT).trim().parse::<u32>() {
            Ok(n @ 0..=999) => {
                self.form.focus = None;
                let good = "The menu's time was changed";
                self.admin("boot-wait", vec![n.to_string()], good);
                self.read_boot();
                None
            }
            _ => Some(("Type seconds, up to 999".into(), true)),
        }
    }

    fn own_size(&mut self) -> Note {
        let drive = self.typing?;
        let Some(size) = paging_size(self.form.get(F_PAGING)) else {
            let how = "Type the least and the most MB, such as 4096 8192";
            return Some((how.into(), true));
        };
        self.form.focus = None;
        self.typing = None;
        let now = self.paging.clone()?;
        self.set_paging(now.with(drive, Some(size)));
        None
    }

    fn set_paging(&mut self, to: Paging) {
        self.restart = true;
        self.admin("paging", to.lines(), "It changes when the PC restarts");
    }

    fn read_boot(&mut self) {
        self.doing.then(|r| r.send(Msg::Boot(read_boot())));
    }

    fn focus(&mut self, i: usize) {
        if self.form.focus == Some(i) {
            return;
        }
        self.form.focus = Some(i);
        // What is there now, to be changed.
        let now = match i {
            F_NAME => self.next.clone().unwrap_or_else(|| self.name.clone()),
            F_ABOUT => self.about.clone().unwrap_or_default(),
            F_GROUP => match &self.group {
                Member::Workgroup(g) => g.clone(),
                _ => String::new(),
            },
            F_WAIT => match self.boot.as_ref().and_then(|b| b.wait) {
                Some(w) => w.to_string(),
                None => String::new(),
            },
            _ => return,
        };
        if self.form.text[i].0.is_empty() {
            self.form.text[i].0 = now;
        }
    }

    // --- Groups -----------------------------------------------------------------------------

    fn name_group(&self) -> Group {
        let f = |i, hint: &str, w| self.form.field(i, hint, FIELD + i, w);
        let mut rows = Vec::new();
        let sub = match &self.next {
            Some(n) => format!("{n} when the PC restarts"),
            None => "How other devices on the network see this PC".into(),
        };
        let tone = match self.next {
            Some(_) => Tone::Warning,
            None => Tone::Plain,
        };
        rows.push(
            Row::new('\u{E7F8}', &self.name, sub)
                .tone(tone)
                .field(f(F_NAME, "New name", 170.0))
                .with(vec![button("Rename", RENAME)]),
        );
        let about = match &self.about {
            None => "Windows doesn't say: its Server service is off".to_string(),
            Some(d) if d.is_empty() => "Nothing yet".into(),
            Some(d) => d.clone(),
        };
        let row = Row::new('\u{E8A0}', "Description", about);
        rows.push(match self.about {
            Some(_) => row
                .field(f(F_ABOUT, "The PC in the study", 200.0))
                .with(vec![button("Save", DESCRIBE)]),
            None => row,
        });
        let domain = button("Join a domain", DOMAIN);
        rows.push(match &self.group {
            Member::Domain(d) => Row::new('\u{E902}', "Domain", d.clone())
                .with(vec![button("Leave or change", DOMAIN)]),
            Member::Workgroup(g) => Row::new('\u{E902}', "Workgroup", g.clone())
                .field(f(F_GROUP, "New name", 150.0))
                .with(vec![button("Change", JOIN), domain]),
            Member::Unknown => {
                Row::new('\u{E902}', "Workgroup", "Windows doesn't say").with(vec![domain])
            }
        });
        Group::new("Name", rows).asks()
    }

    fn windows_group(&self) -> Group {
        let os = sysinfo::os();
        let title = format!("{} {}", os.name, os.version);
        let (sub, tone) = match &self.activation {
            None => (
                "Asking whether it is activated\u{2026}".to_string(),
                Tone::Plain,
            ),
            Some(None) => (
                "Windows doesn't say whether it is activated".into(),
                Tone::Plain,
            ),
            Some(Some((true, t))) => (t.clone(), Tone::Good),
            Some(Some((false, t))) => (t.clone(), Tone::Danger),
        };
        let mut detail: Vec<String> = Vec::new();
        detail.extend(product_id().map(|p| format!("Product ID {p}")));
        detail.extend(
            os.install_date
                .and_then(unix_date)
                .map(|d| format!("installed {d}")),
        );
        let row = Row::new('\u{E977}', title, sub)
            .tone(tone)
            .detail(detail.join(" \u{B7} "))
            .with(vec![button("Product key", KEY)]);
        Group::new("Windows", vec![row])
    }

    fn effects(&self) -> Vec<Row> {
        let on: Vec<(Effect, Option<bool>)> =
            Effect::ALL.into_iter().map(|e| (e, e.on())).collect();
        let all = |f: &dyn Fn(Effect) -> bool| on.iter().all(|(e, v)| *v == Some(f(*e)));
        let (look, speed) = (all(&|_| true), all(&|_| false));
        let usual = all(&|e| e.usual());
        let count = on.iter().filter(|(_, v)| *v == Some(true)).count();
        let sub = format!("{count} of {} are on", on.len());
        let show = if self.effects_open {
            "Close"
        } else {
            "Each one"
        };
        let mut rows = vec![Row::new('\u{E790}', "Visual effects", sub).with(vec![
            choice("Windows' choice", usual, USUAL),
            choice("Best look", look, BEST_LOOK),
            choice("Best speed", speed, BEST_SPEED),
            button(show, SHOW_EFFECTS),
        ])];
        if self.effects_open {
            for (i, (e, v)) in on.into_iter().enumerate() {
                let row = match e.explorer() {
                    true => Row::new('\u{EC50}', e.title(), "In Explorer, from its next start on"),
                    false => Row::new('\u{E790}', e.title(), ""),
                };
                rows.push(row.switched(v.unwrap_or(false), EFFECT + i));
            }
        }
        let row = Row::new(
            '\u{E700}',
            "Submenus open after",
            "The pointer rests on a menu item so long",
        );
        rows.push(match effects::menu_delay() {
            Some(ms) => {
                let now = nearest_delay(ms);
                row.with(
                    MENU_DELAYS
                        .iter()
                        .enumerate()
                        .map(|(i, (v, t))| choice(*t, *v == now, MENU_DELAY + i))
                        .collect(),
                )
            }
            None => Row::new('\u{E700}', "Submenus open after", "Windows doesn't say"),
        });
        rows
    }

    fn performance_group(&self) -> Group {
        let mut rows = self.effects();
        // Windows' dialog writes 38 and 24; 2 is what a new Windows has.
        // <https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-operatingsystem>
        let (programs, background) = match self.priority {
            Some(2 | 0x26) => (true, false),
            Some(0x18) => (false, true),
            _ => (false, false),
        };
        let sub = match self.priority {
            None => "Windows doesn't say".to_string(),
            Some(n) if !programs && !background => format!("Set by hand, to {n}"),
            _ => "What gets the processor first".into(),
        };
        rows.push(
            Row::new('\u{E950}', "Processor time", asks(&sub)).with(vec![
                choice("The program in front", programs, PROGRAMS),
                choice("Background services", background, BACKGROUND),
            ]),
        );
        rows.extend(self.paging_rows());
        Group::new("Performance", rows)
    }

    fn paging_rows(&self) -> Vec<Row> {
        let sub = match self.used {
            Some((all, now)) => format!(
                "{} set aside on drives, {} in use",
                size_text(u64::from(all) << 20),
                size_text(u64::from(now) << 20)
            ),
            None => "Room on drives for when memory runs out".into(),
        };
        let row = Row::new('\u{EEA0}', "Virtual memory", asks(&sub));
        let Some(paging) = &self.paging else {
            return vec![row.detail("It is set up in a way that can't be changed here")];
        };
        let auto = *paging == Paging::Auto;
        let words = if auto {
            "Windows chooses how much, and where"
        } else {
            "Turn this on to let Windows choose how much, and where"
        };
        let mut rows = vec![row.detail(words).switched(auto, AUTO_PAGING)];
        if auto {
            return rows;
        }
        for (i, (d, free)) in self.drives.iter().enumerate() {
            let now = paging.of(*d);
            let own = matches!(now, Some((a, b)) if (a, b) != (0, 0));
            let sub = match now {
                None => "None".to_string(),
                Some((0, 0)) => "As much as Windows likes".into(),
                Some((a, b)) if a == b => format!("{a} MB"),
                Some((a, b)) => format!("{a} to {b} MB"),
            };
            let free = match free {
                Some(f) => format!("{} free", size_text(*f)),
                None => String::new(),
            };
            let id = PAGING + 10 * i;
            let typing = self.typing == Some(*d);
            let mut buttons = Vec::new();
            if typing {
                buttons.push(crate::page::primary("Set", id + 3));
            } else {
                buttons.push(choice("Windows' size", now == Some((0, 0)), id));
                buttons.push(choice("Own size", own, id + 1));
                // Without any, programs end when memory is full.
                buttons.push(match now {
                    None => choice("None", true, id + 2),
                    Some(_) => self.armed.button("None", id + 2),
                });
            }
            let mut row = Row::new('\u{EDA2}', format!("Drive {d}:"), sub)
                .detail(free)
                .with(buttons);
            if typing {
                let hint = "Least and most MB";
                row = row.field(self.form.field(F_PAGING, hint, FIELD + F_PAGING, 170.0));
            }
            rows.push(row);
        }
        rows
    }

    fn start_group(&self) -> Group {
        let mut rows = Vec::new();
        match &self.boot {
            None => rows.push(
                Row::new(
                    '\u{E7E8}',
                    "Boot menu",
                    "Windows tells only an administrator",
                )
                .with(vec![button("Read", READ_BOOT)]),
            ),
            Some(b) => {
                let sub = match (b.wait, b.list.len()) {
                    (_, 0 | 1) => "Not shown: there is only one system to start".to_string(),
                    (Some(w), n) => format!("{n} systems, shown for {w} seconds"),
                    (None, n) => format!("{n} systems"),
                };
                rows.push(
                    Row::new('\u{E7E8}', "Boot menu", sub)
                        .field(self.form.field(F_WAIT, "Seconds", FIELD + F_WAIT, 90.0))
                        .with(vec![button("Set", WAIT)]),
                );
                if b.list.len() > 1 {
                    for (i, (_, name, usual)) in b.list.iter().enumerate() {
                        let title = match usual {
                            true => format!("{name}   \u{B7}   starts by itself"),
                            false => format!("Start {name} by itself"),
                        };
                        rows.push(Row::pick(title, *usual, BOOT + i));
                    }
                }
            }
        }
        let on = |name: &str| number(CRASH, name).is_some_and(|n| n != 0);
        rows.push(
            Row::new(
                '\u{E72C}',
                "Restart after a blue screen",
                "Off: it stays, to be read",
            )
            .switched(on("AutoReboot"), AUTO_RESTART),
        );
        let now = number(CRASH, "CrashDumpEnabled").unwrap_or(0);
        let place = match now {
            0 => "Nothing is kept of what went wrong".to_string(),
            3 => text(CRASH, "MinidumpDir").unwrap_or_default(),
            _ => text(CRASH, "DumpFile").unwrap_or_default(),
        };
        let dumps = DUMPS.iter().enumerate();
        let place = crow_win32::startup::expand_env(&place);
        rows.push(
            Row::new('\u{E7BA}', "What is kept of a crash", place).with(
                dumps
                    .map(|(i, (v, t))| choice(*t, *v == now, DUMP + i))
                    .collect(),
            ),
        );
        rows.push(
            Row::new(
                '\u{E8C8}',
                "Only the newest crash",
                "A new one takes the old one's place",
            )
            .switched(on("Overwrite"), OVERWRITE),
        );
        rows.push(
            Row::new('\u{E7C3}', "Note it in the event log", "Manage shows it")
                .switched(on("LogEvent"), LOG),
        );
        Group::new("Starting and crashes", rows).asks()
    }

    fn people_group(&self) -> Group {
        let mut rows = Vec::new();
        match &self.profiles {
            None => rows.push(Row::new('\u{E77B}', "Reading\u{2026}", "")),
            Some(None) => rows.push(Row::new('\u{E77B}', "Windows doesn't say", "")),
            Some(Some(v)) => {
                for p in v {
                    let name = p.path.rsplit('\\').next().unwrap_or(&p.path);
                    let mut sub = p.path.clone();
                    if let Some(s) = p.size {
                        sub.push_str(&format!(" \u{B7} {}", size_text(s)));
                    }
                    if p.here {
                        sub.push_str(" \u{B7} in use");
                    }
                    rows.push(Row::new('\u{E77B}', name, sub));
                }
                let known = v.iter().any(|p| p.size.is_some());
                if !known {
                    let sub = if self.measuring {
                        "Measuring\u{2026}"
                    } else {
                        "It can take a minute"
                    };
                    let row = Row::new('\u{EDA2}', "How big they are", sub);
                    rows.push(match self.measuring {
                        true => row,
                        false => row.with(vec![button("Measure", MEASURE)]),
                    });
                }
            }
        }
        Group::new("Users' folders", rows)
    }

    fn more_group(&self) -> Group {
        let row = |g, t: &str, s: &str, id| Row::new(g, t, s).with(vec![button("Open", id)]);
        Group::new(
            "More",
            vec![
                row(
                    '\u{E943}',
                    "Environment variables",
                    "Yours and the PC's, in Manage",
                    ENVIRONMENT,
                ),
                row(
                    '\u{E772}',
                    "Devices",
                    "What is built in and connected, in Manage",
                    DEVICES,
                ),
                row(
                    '\u{E81C}',
                    "System protection",
                    "Restore points",
                    PROTECTION,
                ),
                row(
                    '\u{E8AF}',
                    "Remote Desktop",
                    "Using this PC from another one",
                    REMOTE,
                ),
                row(
                    '\u{E9D9}',
                    "Experience Index",
                    "How fast this PC is",
                    RATING,
                ),
                Row::new(
                    '\u{E8A5}',
                    "All about this PC, in a file",
                    "Hardware, drivers, programs and services: for whoever helps you",
                )
                .with(vec![button("Save", REPORT)]),
            ],
        )
    }
}

fn unix_date(secs: u64) -> Option<String> {
    let t = crow_win32::clock::from_file_time((secs + 11_644_473_600) * 10_000_000)?;
    Some(String::from_utf16_lossy(&t.date_short()))
}

/// When Windows was installed.
pub fn installed() -> Option<String> {
    sysinfo::os().install_date.and_then(unix_date)
}

/// Opens Manage on one of its tools.
pub fn manage(tool: &str) -> Note {
    let Some(exe) = filesapp::companion("crowshell-manage.exe") else {
        return Some(("Manage is not next to Settings.".into(), true));
    };
    shell::run(&exe.to_string_lossy(), tool)
        .err()
        .map(|e| (format!("Can't open it: {}", e.message()), true))
}

/// Restarts; what it says when that fails.
pub fn restart() -> Note {
    let e = session::restart().err()?;
    Some((format!("Can't restart: {}", e.message()), true))
}

/// Writes the report where the user wants it.
fn save_report() -> Note {
    let name = format!("{}.txt", sysinfo::device_name());
    let kinds = [("Text", "*.txt")];
    let folder = crow_win32::files::known_folder(crow_win32::files::Known::Documents);
    let folder = folder.map(std::path::PathBuf::from);
    let to = crow_win32::pick::save(None, &kinds, folder.as_deref(), &name, "txt")?;
    // With a mark that it is UTF-8, for any program that opens it.
    let text = format!("\u{FEFF}{}", crate::report::read());
    Some(match std::fs::write(&to, text) {
        Ok(()) => (format!("Saved as {}", to.display()), false),
        Err(e) => (format!("Not saved: {e}"), true),
    })
}

fn read_boot() -> Boot {
    let mut b = Boot::default();
    let mut usual = String::new();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let _ = job::run("boot-list", &[], &stop, |l| {
        if let Some(n) = l.strip_prefix("wait ") {
            b.wait = n.parse().ok();
        } else if let Some(id) = l.strip_prefix("usual ") {
            usual = id.to_string();
        } else if let Some((id, name)) = l.strip_prefix("os ").and_then(|l| l.split_once(' ')) {
            b.list.push((id.to_string(), name.to_string(), false));
        }
    });
    for e in &mut b.list {
        e.2 = e.0 == usual;
    }
    b
}

impl Source for ComputerPage {
    fn refresh(&mut self) {
        self.look();
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        let found: Vec<Msg> = self
            .worker
            .take()
            .into_iter()
            .chain(self.doing.take())
            .collect();
        for m in found {
            match m {
                Msg::Activation(a) => self.activation = Some(a),
                Msg::Profiles(p) => self.profiles = Some(p),
                Msg::Used(u) => self.used = u,
                Msg::Boot(b) => self.boot = Some(b).filter(|b| b.wait.is_some()),
                Msg::Size(path, size) => {
                    self.measuring = false;
                    if let Some(Some(v)) = &mut self.profiles {
                        for p in v.iter_mut().filter(|p| p.path == path) {
                            p.size = Some(size);
                        }
                    }
                }
                Msg::Done(n) => {
                    // A job that failed changed nothing to restart for.
                    let bad = n
                        .as_ref()
                        .is_some_and(|n| n.1 || n.0.starts_with("Nothing"));
                    self.restart &= !bad;
                    note = n;
                    self.form.clear();
                    self.look();
                }
            }
        }
        note
    }

    fn busy(&self) -> bool {
        self.doing.busy() || self.worker.busy()
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut v = Vec::new();
        if self.restart || self.next.is_some() {
            let row = Row::new(
                '\u{E777}',
                "Restart to finish",
                "What was changed counts when the PC has restarted",
            );
            let row = row
                .tone(Tone::Warning)
                .with(vec![self.armed.button("Restart now", RESTART)]);
            v.push(Group::new("", vec![row]));
        }
        v.extend([
            self.name_group(),
            self.windows_group(),
            self.performance_group(),
            self.start_group(),
            self.people_group(),
            self.more_group(),
        ]);
        v
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let crash = |name: &str, v: u32| vec![name.to_string(), v.to_string()];
        let flip = |name: &str| crash(name, number(CRASH, name).is_none_or(|n| n == 0) as u32);
        match id {
            RENAME => return self.rename(),
            DESCRIBE => return self.describe(),
            JOIN => return self.join(),
            DOMAIN => {
                let exe = elevated::system32("SystemPropertiesComputerName.exe");
                let e = shell::run(&exe, "").err()?;
                return Some((format!("Can't open it: {}", e.message()), true));
            }
            RESTART => {
                if self.armed.click(id, win) {
                    return restart();
                }
            }
            KEY => {
                // 3: entering a product key.
                let e = shell::run(&elevated::system32("slui.exe"), "3").err()?;
                return Some((format!("Can't open it: {}", e.message()), true));
            }
            BEST_LOOK | BEST_SPEED | USUAL => {
                let failed = Effect::ALL.into_iter().filter(|e| {
                    let to = match id {
                        BEST_LOOK => true,
                        BEST_SPEED => false,
                        _ => e.usual(),
                    };
                    e.on() != Some(to) && e.set(to).is_err()
                });
                let failed = failed.count();
                return (failed > 0).then(|| (format!("{failed} couldn't be changed"), true));
            }
            SHOW_EFFECTS => self.effects_open = !self.effects_open,
            PROGRAMS => self.admin("scheduling", vec!["programs".into()], "It was changed"),
            BACKGROUND => self.admin("scheduling", vec!["background".into()], "It was changed"),
            AUTO_PAGING => {
                let to = match self.paging.as_ref()? {
                    Paging::Auto => {
                        // The same as before, until something else is chosen.
                        let windows = std::env::var("SystemDrive").unwrap_or_default();
                        Paging::Own(vec![(windows.chars().next().unwrap_or('C'), 0, 0)])
                    }
                    Paging::Own(_) => Paging::Auto,
                };
                self.set_paging(to);
            }
            READ_BOOT => self.read_boot(),
            WAIT => return self.wait(),
            AUTO_RESTART => self.admin("crash", flip("AutoReboot"), "It was changed"),
            OVERWRITE => self.admin("crash", flip("Overwrite"), "It was changed"),
            LOG => self.admin("crash", flip("LogEvent"), "It was changed"),
            ENVIRONMENT => return manage("environment"),
            DEVICES => return manage("devices"),
            PROTECTION => crate::go(win, SEC_RECOVERY),
            REMOTE => crate::go(win, SEC_REMOTE),
            RATING => crate::go(win, SEC_RATING),
            REPORT => self.doing.then(|r| r.send(Msg::Done(save_report()))),
            MEASURE => {
                let Some(Some(v)) = &self.profiles else {
                    return None;
                };
                self.measuring = true;
                let paths: Vec<String> = v.iter().map(|p| p.path.clone()).collect();
                self.doing.then(move |r| {
                    for p in paths {
                        let size = crate::backup::folder_size(std::path::Path::new(&p));
                        r.send(Msg::Size(p, size));
                    }
                });
            }
            id if id >= PAGING => {
                let (i, what) = ((id - PAGING) / 10, (id - PAGING) % 10);
                let drive = self.drives.get(i)?.0;
                let now = self.paging.clone()?;
                match what {
                    0 => self.set_paging(now.with(drive, Some((0, 0)))),
                    1 => {
                        self.typing = Some(drive);
                        self.form.focus = Some(F_PAGING);
                    }
                    2 => {
                        if now.of(drive).is_some() && self.armed.click(id, win) {
                            self.set_paging(now.with(drive, None));
                        }
                    }
                    _ => return self.own_size(),
                }
            }
            id if id >= BOOT => {
                let to = self.boot.as_ref()?.list.get(id - BOOT)?.0.clone();
                self.admin("boot-usual", vec![to], "It starts by itself from now on");
                self.read_boot();
            }
            id if id >= EFFECT => {
                let e = *Effect::ALL.get(id - EFFECT)?;
                let err = e.set(!e.on()?).err()?;
                return Some((format!("Not changed: {}", err.message()), true));
            }
            id if (MENU_DELAY..MENU_DELAY + MENU_DELAYS.len()).contains(&id) => {
                let ms = MENU_DELAYS[id - MENU_DELAY].0;
                let err = effects::set_menu_delay(ms).err()?;
                return Some((format!("Not changed: {}", err.message()), true));
            }
            id if id >= DUMP => {
                let v = DUMPS.get(id - DUMP)?.0;
                self.admin("crash", crash("CrashDumpEnabled", v), "It was changed");
            }
            id => self.focus(id.checked_sub(FIELD)?),
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let at = self.form.focus?;
        match self.form.typed(c) {
            Typed::Done => Some(match at {
                F_NAME => self.rename(),
                F_ABOUT => self.describe(),
                F_GROUP => self.join(),
                F_WAIT => self.wait(),
                _ => self.own_size(),
            }),
            Typed::Left => {
                self.typing = None;
                self.form.clear();
                Some(None)
            }
            _ => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}

// --- As an administrator ----------------------------------------------------------------------

/// A number in the PC's part of the registry.
pub fn set_number(key: &str, name: &str, v: u32) -> crow_win32::Result<()> {
    let value = Value {
        name: name.into(),
        kind: Kind::Number,
        data: v.to_le_bytes().to_vec(),
    };
    registry::set(&Key::new(Root::LocalMachine, key), &value)
}

/// This page's part of [`job::command`].
pub fn job(what: &str, args: &[&str], t: &mut Teller) -> Option<u32> {
    let code = |r: crow_win32::Result<()>| Some(elevated::code_of(&r));
    let wrong = Some(job::WRONG);
    match (what, args) {
        ("name", [n]) if computer::name_fits(n).is_ok() => code(computer::set_name(n)),
        ("workgroup", [n]) if computer::name_fits(n).is_ok() => code(computer::set_workgroup(n)),
        ("describe", [d]) if d.chars().count() <= 48 => code(computer::set_description(d)),
        ("scheduling", [to]) => {
            let v = match *to {
                "programs" => 0x26,
                "background" => 0x18,
                _ => return wrong,
            };
            code(set_number(PRIORITY, "Win32PrioritySeparation", v))
        }
        ("crash", [name, v]) => {
            let known = match *name {
                "CrashDumpEnabled" => DUMPS.iter().any(|d| d.0.to_string() == *v),
                "AutoReboot" | "Overwrite" | "LogEvent" => matches!(*v, "0" | "1"),
                _ => false,
            };
            match v.parse().ok().filter(|_| known) {
                Some(v) => code(set_number(CRASH, name, v)),
                None => wrong,
            }
        }
        ("paging", lines) => {
            let Some(p) = Paging::parse(lines) else {
                return wrong;
            };
            let text = p.lines().join("\n");
            match Value::parse("PagingFiles", Kind::List, &text) {
                Ok(v) => code(registry::set(&Key::new(Root::LocalMachine, MEMORY), &v)),
                Err(_) => wrong,
            }
        }
        ("boot-list", []) => {
            let list = bcd::list();
            let manager = list.iter().find(|e| e.id == bcd::MANAGER)?;
            t.tell(&format!("wait {}", manager.get("timeout").unwrap_or("30")));
            let usual = manager.get("default").unwrap_or("{current}");
            t.tell(&format!("usual {usual}"));
            for e in list.iter().filter(|e| e.id != bcd::MANAGER) {
                t.tell(&format!(
                    "os {} {}",
                    e.id,
                    e.get("description").unwrap_or("Windows")
                ));
            }
            Some(0)
        }
        ("boot-wait", [n]) => match n.parse::<u32>() {
            Ok(n @ 0..=999) => Some(bcd::set(&format!("/timeout {n}"))),
            _ => wrong,
        },
        ("boot-usual", [id]) if bcd::is_id(id) => Some(bcd::set(&format!("/default {id}"))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submenus_wait_as_long_as_the_nearest_choice() {
        assert_eq!(nearest_delay(400), 400);
        assert_eq!(nearest_delay(0), 0);
        assert_eq!(nearest_delay(250), 200);
        assert_eq!(nearest_delay(u32::MAX), 1000);
        assert!(MENU_DELAY + MENU_DELAYS.len() <= EFFECT && DUMP + DUMPS.len() <= MENU_DELAY);
    }

    #[test]
    fn reads_paging_files() {
        let p = |v: &[&str]| Paging::parse(v);
        assert_eq!(p(&[r"?:\pagefile.sys"]), Some(Paging::Auto));
        let own = p(&[r"c:\pagefile.sys 0 0", r"D:\pagefile.sys 1024 4096"]).unwrap();
        assert_eq!(own, Paging::Own(vec![('C', 0, 0), ('D', 1024, 4096)]));
        assert_eq!(own.lines()[1], r"D:\pagefile.sys 1024 4096");
        assert_eq!(Paging::parse(&own.lines()), Some(own.clone()));
        assert_eq!(
            p(&[r"C:\pagefile.sys"]),
            Some(Paging::Own(vec![('C', 0, 0)]))
        );
        // What isn't understood is not touched.
        for bad in [
            r"C:\other.sys 0 0",
            r"C:\pagefile.sys 5",
            r"C:\pagefile.sys 9 5",
            "",
        ] {
            assert_eq!(p(&[bad]), None, "{bad}");
        }
        assert_eq!(own.with('C', None), Paging::Own(vec![('D', 1024, 4096)]));
        assert_eq!(own.with('C', Some((16, 32))).of('C'), Some((16, 32)));
        assert!(p(&[]).unwrap().lines().is_empty());
    }

    #[test]
    fn reads_sizes() {
        assert_eq!(paging_size("4096"), Some((4096, 4096)));
        assert_eq!(paging_size(" 1024 - 8192 "), Some((1024, 8192)));
        for bad in ["", "x", "5", "8192 1024", "1 2 3", "16 99999999"] {
            assert_eq!(paging_size(bad), None, "{bad}");
        }
    }

    #[test]
    fn takes_only_what_it_knows() {
        // Nothing is changed by any of these.
        let mut t = Teller::nowhere();
        let w = Some(job::WRONG);
        assert_eq!(job("crash", &["DumpFile", "1"], &mut t), w);
        assert_eq!(job("crash", &["AutoReboot", "2"], &mut t), w);
        assert_eq!(job("paging", &[r"C:\evil.sys 0 0"], &mut t), w);
        assert_eq!(job("boot-wait", &["x"], &mut t), w);
        assert_eq!(job("boot-usual", &["x & y"], &mut t), None);
        assert_eq!(job("name", &["not a name"], &mut t), None);
    }
}
