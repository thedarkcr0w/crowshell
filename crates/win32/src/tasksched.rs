//! Scheduled tasks (Task Scheduler 2.0): what there is, when it runs and how that went, in
//! words; running, ending, turning off and deleting a task.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/taskschd/nn-taskschd-itaskservice>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/taskschd/nn-taskschd-iregisteredtask>
//! - <https://learn.microsoft.com/en-us/windows/win32/taskschd/task-scheduler-error-and-success-constants>
//!
//! Needs COM on the calling thread, which should be a worker: it talks to a service.

use windows::Win32::Foundation::{SYSTEMTIME, VARIANT_BOOL};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::TaskScheduler::{
    IAction, IComHandlerAction, IDailyTrigger, IEventTrigger, IExecAction, ILogonTrigger,
    IMonthlyDOWTrigger, IMonthlyTrigger, IRegisteredTask, ISessionStateChangeTrigger, ITaskFolder,
    ITaskService, ITrigger, IWeeklyTrigger, TASK_ACTION_COM_HANDLER, TASK_ACTION_EXEC,
    TASK_ACTION_SEND_EMAIL, TASK_ACTION_SHOW_MESSAGE, TASK_CONSOLE_CONNECT,
    TASK_CONSOLE_DISCONNECT, TASK_CREATE_OR_UPDATE, TASK_ENUM_HIDDEN, TASK_LOGON_INTERACTIVE_TOKEN,
    TASK_REMOTE_CONNECT, TASK_REMOTE_DISCONNECT, TASK_RUNLEVEL_HIGHEST, TASK_SESSION_LOCK,
    TASK_SESSION_UNLOCK, TASK_STATE_DISABLED, TASK_STATE_QUEUED, TASK_STATE_READY,
    TASK_STATE_RUNNING, TASK_TRIGGER_BOOT, TASK_TRIGGER_DAILY, TASK_TRIGGER_EVENT,
    TASK_TRIGGER_IDLE, TASK_TRIGGER_LOGON, TASK_TRIGGER_MONTHLY, TASK_TRIGGER_MONTHLYDOW,
    TASK_TRIGGER_REGISTRATION, TASK_TRIGGER_SESSION_STATE_CHANGE, TASK_TRIGGER_TIME,
    TASK_TRIGGER_WEEKLY, TaskScheduler,
};
use windows::Win32::System::Variant::{VARIANT, VariantTimeToSystemTime};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::core::{BSTR, HRESULT, Interface, PCWSTR};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Ready,
    Running,
    Queued,
    Off,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Task {
    /// "\Folder\Name", which everything else here takes.
    pub path: String,
    pub name: String,
    /// "\" or "\Microsoft\Windows\...".
    pub folder: String,
    pub state: State,
    pub hidden: bool,
    /// `FILETIME`s.
    pub last: Option<u64>,
    pub next: Option<u64>,
    /// What the last run came to: 0, or a code ([`result_words`]).
    pub result: u32,
    pub author: String,
    pub description: String,
    /// When it runs, in words: one line for each trigger.
    pub when: Vec<String>,
    /// What it does.
    pub does: Vec<String>,
    pub runs_as: String,
    /// With administrator rights.
    pub highest: bool,
}

fn service() -> crate::Result<ITaskService> {
    // SAFETY: COM is initialized on this thread (the module's contract). Empty variants:
    // this PC, as this user.
    unsafe {
        let s: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let no = VARIANT::default();
        s.Connect(&no, &no, &no, &no)?;
        Ok(s)
    }
}

fn text(b: &BSTR) -> String {
    String::from_utf16_lossy(b)
}

/// Calls a COM getter that fills a string in.
fn string(f: impl FnOnce(*mut BSTR) -> crate::Result<()>) -> String {
    let mut b = BSTR::new();
    match f(&mut b) {
        Ok(()) => text(&b),
        Err(_) => String::new(),
    }
}

/// A text that may stand in a file: "$(@%SystemRoot%\x.dll,-101)".
/// <https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-shloadindirectstring>
fn resolved(s: String) -> String {
    let Some(inner) = s.strip_prefix("$(").and_then(|s| s.strip_suffix(')')) else {
        return s;
    };
    let w = crate::wide(inner);
    let mut buf = vec![0u16; 2048];
    // SAFETY: NUL-terminated source; the binding passes the buffer's length.
    match unsafe { SHLoadIndirectString(PCWSTR(w.as_ptr()), &mut buf, None) } {
        Ok(()) => {
            let n = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..n])
        }
        Err(_) => String::new(),
    }
}

/// Every task this user may see.
pub fn list() -> crate::Result<Vec<Task>> {
    let s = service()?;
    let mut out = Vec::new();
    // SAFETY: live interface.
    let root = unsafe { s.GetFolder(&BSTR::from("\\"))? };
    walk(&root, &mut out);
    out.sort_by_cached_key(|t| t.path.to_lowercase());
    Ok(out)
}

fn walk(folder: &ITaskFolder, out: &mut Vec<Task>) {
    // SAFETY: live interfaces; the collections count from 1, as documented. What cannot be
    // read (folders for administrators only) is left out.
    unsafe {
        let path = folder.Path().map(|p| text(&p)).unwrap_or_default();
        if let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN.0) {
            for i in 1..=tasks.Count().unwrap_or(0) {
                if let Ok(t) = tasks.get_Item(&VARIANT::from(i)) {
                    out.extend(read(&t, &path));
                }
            }
        }
        if let Ok(folders) = folder.GetFolders(0) {
            for i in 1..=folders.Count().unwrap_or(0) {
                if let Ok(f) = folders.get_Item(&VARIANT::from(i)) {
                    walk(&f, out);
                }
            }
        }
    }
}

fn read(t: &IRegisteredTask, folder: &str) -> Option<Task> {
    // SAFETY: live interfaces; every out-pointer outlives its call.
    unsafe {
        let mut task = Task {
            path: text(&t.Path().ok()?),
            name: text(&t.Name().ok()?),
            folder: folder.to_string(),
            state: match t.State() {
                Ok(s) if s == TASK_STATE_READY => State::Ready,
                Ok(s) if s == TASK_STATE_RUNNING => State::Running,
                Ok(s) if s == TASK_STATE_QUEUED => State::Queued,
                Ok(s) if s == TASK_STATE_DISABLED => State::Off,
                _ => State::Unknown,
            },
            hidden: false,
            last: t.LastRunTime().ok().and_then(date),
            next: t.NextRunTime().ok().and_then(date),
            result: t.LastTaskResult().unwrap_or(0) as u32,
            author: String::new(),
            description: String::new(),
            when: Vec::new(),
            does: Vec::new(),
            runs_as: String::new(),
            highest: false,
        };
        let Ok(d) = t.Definition() else {
            return Some(task);
        };
        if let Ok(i) = d.RegistrationInfo() {
            task.author = resolved(string(|b| i.Author(b)));
            task.description = resolved(string(|b| i.Description(b)));
        }
        if let Ok(p) = d.Principal() {
            task.runs_as = string(|b| p.UserId(b));
            if task.runs_as.is_empty() {
                task.runs_as = string(|b| p.GroupId(b));
            }
            let mut level = Default::default();
            let _ = p.RunLevel(&mut level);
            task.highest = level == TASK_RUNLEVEL_HIGHEST;
        }
        if let Ok(s) = d.Settings() {
            let mut hidden = VARIANT_BOOL::default();
            let _ = s.Hidden(&mut hidden);
            task.hidden = hidden.as_bool();
        }
        if let Ok(all) = d.Triggers() {
            let mut n = 0;
            let _ = all.Count(&mut n);
            task.when = (1..=n)
                .filter_map(|i| all.get_Item(i).ok())
                .map(|t| trigger(&t).words())
                .collect();
        }
        if let Ok(all) = d.Actions() {
            let mut n = 0;
            let _ = all.Count(&mut n);
            task.does = (1..=n)
                .filter_map(|i| all.get_Item(i).ok())
                .map(|a| action(&a))
                .collect();
        }
        Some(task)
    }
}

/// An OLE date of the task service (local time) as a `FILETIME`. "Never" is a date long ago.
fn date(d: f64) -> Option<u64> {
    const YEAR_2000: f64 = 36526.0;
    if d < YEAR_2000 {
        return None;
    }
    let mut st = SYSTEMTIME::default();
    // SAFETY: a plain conversion into a local.
    if unsafe { VariantTimeToSystemTime(d, &mut st) } == 0 {
        return None;
    }
    crate::clock::to_file_time(&st)
}

fn action(a: &IAction) -> String {
    let mut kind = Default::default();
    // SAFETY: live interface; the out-pointer outlives the call.
    let _ = unsafe { a.Type(&mut kind) };
    match kind {
        k if k == TASK_ACTION_EXEC => a
            .cast::<IExecAction>()
            .map(|x| {
                // SAFETY: as above.
                let (p, args) = unsafe { (string(|b| x.Path(b)), string(|b| x.Arguments(b))) };
                format!("{p} {args}").trim().to_string()
            })
            .unwrap_or_default(),
        k if k == TASK_ACTION_COM_HANDLER => a
            .cast::<IComHandlerAction>()
            .map(|x| {
                // SAFETY: as above.
                format!("A part of Windows {}", unsafe { string(|b| x.ClassId(b)) })
            })
            .unwrap_or_default(),
        k if k == TASK_ACTION_SEND_EMAIL => "Sends a mail".into(),
        k if k == TASK_ACTION_SHOW_MESSAGE => "Shows a message".into(),
        _ => "Something Windows does not name".into(),
    }
}

// --- When a task runs -----------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
enum Kind {
    Once,
    Daily(i16),
    /// Days as bits from Sunday, and every so many weeks.
    Weekly(i16, i16),
    /// Days as bits from the 1st (bit 31: the last), months as bits from January.
    Monthly(i32, i16),
    /// Days of the week, weeks as bits from the first (bit 4: the last), months.
    MonthlyDow(i16, i16, i16),
    Event(String),
    Idle,
    Registered,
    Boot,
    SignIn(String),
    Session(i32),
    Other,
}

#[derive(Clone, Debug)]
struct Trigger {
    kind: Kind,
    /// As the task has it: "2026-12-10T03:00:00".
    start: String,
    /// Again every ("PT10M"), for as long as ("P1D").
    every: String,
    during: String,
    off: bool,
}

fn trigger(t: &ITrigger) -> Trigger {
    // SAFETY: live interfaces; every out-pointer outlives its call.
    unsafe {
        let mut kind = Default::default();
        let _ = t.Type(&mut kind);
        let mut on = VARIANT_BOOL::from(true);
        let _ = t.Enabled(&mut on);
        let (mut every, mut during) = (String::new(), String::new());
        if let Ok(r) = t.Repetition() {
            every = string(|b| r.Interval(b));
            during = string(|b| r.Duration(b));
        }
        let (mut a, mut b, mut c, mut long) = (0i16, 0i16, 0i16, 0i32);
        let mut yes = VARIANT_BOOL::default();
        let what = match kind {
            k if k == TASK_TRIGGER_TIME => Kind::Once,
            k if k == TASK_TRIGGER_DAILY => {
                if let Ok(x) = t.cast::<IDailyTrigger>() {
                    let _ = x.DaysInterval(&mut a);
                }
                Kind::Daily(a)
            }
            k if k == TASK_TRIGGER_WEEKLY => {
                if let Ok(x) = t.cast::<IWeeklyTrigger>() {
                    let _ = x.DaysOfWeek(&mut a);
                    let _ = x.WeeksInterval(&mut b);
                }
                Kind::Weekly(a, b)
            }
            k if k == TASK_TRIGGER_MONTHLY => {
                if let Ok(x) = t.cast::<IMonthlyTrigger>() {
                    let _ = x.DaysOfMonth(&mut long);
                    let _ = x.MonthsOfYear(&mut a);
                    let _ = x.RunOnLastDayOfMonth(&mut yes);
                }
                Kind::Monthly(long | if yes.as_bool() { i32::MIN } else { 0 }, a)
            }
            k if k == TASK_TRIGGER_MONTHLYDOW => {
                if let Ok(x) = t.cast::<IMonthlyDOWTrigger>() {
                    let _ = x.DaysOfWeek(&mut a);
                    let _ = x.WeeksOfMonth(&mut b);
                    let _ = x.MonthsOfYear(&mut c);
                    let _ = x.RunOnLastWeekOfMonth(&mut yes);
                }
                Kind::MonthlyDow(a, b | if yes.as_bool() { 16 } else { 0 }, c)
            }
            k if k == TASK_TRIGGER_EVENT => Kind::Event(
                t.cast::<IEventTrigger>()
                    .map(|x| string(|b| x.Subscription(b)))
                    .unwrap_or_default(),
            ),
            k if k == TASK_TRIGGER_IDLE => Kind::Idle,
            k if k == TASK_TRIGGER_REGISTRATION => Kind::Registered,
            k if k == TASK_TRIGGER_BOOT => Kind::Boot,
            k if k == TASK_TRIGGER_LOGON => Kind::SignIn(
                t.cast::<ILogonTrigger>()
                    .map(|x| string(|b| x.UserId(b)))
                    .unwrap_or_default(),
            ),
            k if k == TASK_TRIGGER_SESSION_STATE_CHANGE => {
                let mut s = Default::default();
                if let Ok(x) = t.cast::<ISessionStateChangeTrigger>() {
                    let _ = x.StateChange(&mut s);
                }
                Kind::Session(s.0)
            }
            _ => Kind::Other,
        };
        Trigger {
            kind: what,
            start: string(|b| t.StartBoundary(b)),
            every,
            during,
            off: !on.as_bool(),
        }
    }
}

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// "a", "a and b", "a, b and c".
fn and(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The names of the bits that are set.
fn bits(v: i32, names: &[&str]) -> Vec<String> {
    (0..names.len())
        .filter(|i| v >> i & 1 == 1)
        .map(|i| names[i].to_string())
        .collect()
}

/// "every", or "in January and July" when not all months are meant.
fn months(v: i16) -> Option<String> {
    let m = bits(v.into(), &MONTHS);
    (!m.is_empty() && m.len() < 12).then(|| and(&m))
}

/// "PT1H30M" as "1 hour 30 minutes" (pure; unit tested).
fn duration(iso: &str) -> Option<String> {
    let mut rest = iso.strip_prefix('P')?;
    let mut time = false;
    let mut out = Vec::new();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('T') {
            (time, rest) = (true, r);
            continue;
        }
        let n = rest.find(|c: char| !c.is_ascii_digit())?;
        let value: u64 = rest[..n].parse().ok()?;
        let unit = match (rest[n..].chars().next()?, time) {
            ('Y', _) => "year",
            ('M', false) => "month",
            ('W', _) => "week",
            ('D', _) => "day",
            ('H', _) => "hour",
            ('M', true) => "minute",
            ('S', _) => "second",
            _ => return None,
        };
        if value > 0 {
            out.push(format!(
                "{value} {unit}{}",
                if value == 1 { "" } else { "s" }
            ));
        }
        rest = &rest[n + 1..];
    }
    (!out.is_empty()).then(|| out.join(" "))
}

/// The date and the time of a start boundary, in the user's way: UTC ones ("...Z") in local
/// time.
fn start(s: &str) -> Option<(String, String)> {
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<u16>().ok();
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi) = (num(11, 13)?, num(14, 16)?);
    let mut t = crate::clock::at(y, mo, d, h, mi);
    if s.ends_with('Z') {
        t = crate::clock::from_file_time(utc_file_time(y, mo, d, h, mi)?)?;
    }
    let text = |v: Vec<u16>| String::from_utf16_lossy(&v);
    Some((text(t.date_short()), text(t.time_short())))
}

fn utc_file_time(y: u16, mo: u16, d: u16, h: u16, mi: u16) -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    let st = SYSTEMTIME {
        wYear: y,
        wMonth: mo,
        wDay: d,
        wHour: h,
        wMinute: mi,
        ..Default::default()
    };
    let mut ft = FILETIME::default();
    // SAFETY: both structs outlive the call.
    unsafe { windows::Win32::System::Time::SystemTimeToFileTime(&st, &mut ft) }.ok()?;
    Some(((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64)
}

/// The text between two marks.
fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let from = s.find(a)? + a.len();
    let to = s[from..].find(b)? + from;
    Some(&s[from..to])
}

impl Trigger {
    fn words(&self) -> String {
        let when = start(&self.start);
        let time = when.as_ref().map(|w| w.1.clone()).unwrap_or_default();
        let at = |what: String| {
            if time.is_empty() {
                what
            } else {
                format!("{what} at {time}")
            }
        };
        let mut t = match &self.kind {
            Kind::Once => match &when {
                Some((d, t)) => format!("Once, {d} at {t}"),
                None => "Once".into(),
            },
            Kind::Daily(n) if *n <= 1 => at("Every day".into()),
            Kind::Daily(n) => at(format!("Every {n} days")),
            Kind::Weekly(days, n) => {
                let d = bits((*days).into(), &DAYS);
                let which = if d.len() == 7 {
                    "Every day".to_string()
                } else if *days == 0b0111110 {
                    "Monday to Friday".to_string()
                } else {
                    format!("Every {}", and(&d))
                };
                at(match n {
                    0 | 1 => which,
                    n => format!("{which}, every {n} weeks,"),
                })
            }
            Kind::Monthly(days, m) => {
                let mut d: Vec<String> = (0..31)
                    .filter(|i| days >> i & 1 == 1)
                    .map(|i| (i + 1).to_string())
                    .collect();
                if *days < 0 {
                    d.push("the last".into());
                }
                at(match months(*m) {
                    Some(m) => format!("On day {} of {m}", and(&d)),
                    None => format!("On day {} of every month", and(&d)),
                })
            }
            Kind::MonthlyDow(days, weeks, m) => {
                let w = bits(
                    (*weeks).into(),
                    &["first", "second", "third", "fourth", "last"],
                );
                let d = bits((*days).into(), &DAYS);
                let of = months(*m).unwrap_or("every month".into());
                at(format!("On the {} {} of {of}", and(&w), and(&d)))
            }
            Kind::Event(q) => {
                let log = between(q, "Path=\"", "\"").or_else(|| between(q, "Path='", "'"));
                let id = between(q, "EventID=", ")").map(|s| s.trim_end_matches(']'));
                match (log, id) {
                    (Some(l), Some(i)) if i.len() < 12 => {
                        format!("When event {i} is written to the log {l}")
                    }
                    (Some(l), _) => format!("On an event in the log {l}"),
                    _ => "On an event in Windows' logs".into(),
                }
            }
            Kind::Idle => "When the PC is idle".into(),
            Kind::Registered => "When the task is made or changed".into(),
            Kind::Boot => "When the PC starts".into(),
            Kind::SignIn(u) if u.is_empty() => "When anyone signs in".into(),
            Kind::SignIn(u) => {
                let name = u.rsplit('\\').next().unwrap_or(u);
                format!("When {name} signs in")
            }
            Kind::Session(s) => match *s {
                s if s == TASK_CONSOLE_CONNECT.0 => "When someone comes to the PC",
                s if s == TASK_CONSOLE_DISCONNECT.0 => "When someone leaves the PC",
                s if s == TASK_REMOTE_CONNECT.0 => "On a remote connection",
                s if s == TASK_REMOTE_DISCONNECT.0 => "When a remote connection ends",
                s if s == TASK_SESSION_LOCK.0 => "When the PC is locked",
                s if s == TASK_SESSION_UNLOCK.0 => "When the PC is unlocked",
                _ => "When a session changes",
            }
            .into(),
            Kind::Other => "When Windows asks for it".into(),
        };
        let every = duration(&self.every);
        if let (Kind::Once, Some(e), Some((d, at)), "") =
            (&self.kind, &every, &when, self.during.as_str())
        {
            t = format!("Every {e}, from {d} at {at}");
        } else if let Some(e) = every {
            t.push_str(&format!(", then every {e}"));
            if let Some(d) = duration(&self.during) {
                t.push_str(&format!(" for {d}"));
            }
        }
        if self.off {
            t.push_str(" (off)");
        }
        t
    }
}

/// What the code of a task's last run means, and whether it is bad.
pub fn result_words(code: u32) -> (String, bool) {
    let plain = match code {
        0 => ("Worked", false),
        0x0004_1300 => ("Ready to run", false),
        0x0004_1301 => ("Running", false),
        0x0004_1302 => ("Turned off", false),
        0x0004_1303 => ("Has not run yet", false),
        0x0004_1304 => ("No more runs", false),
        0x0004_1305 => ("Not scheduled", false),
        0x0004_1306 => ("Was ended", false),
        0x0004_1307 => ("Nothing starts it", false),
        0x0004_1308 => ("Waits for an event", false),
        0x0004_1325 => ("Waiting to run", false),
        0x8004_131F => ("Was already running", false),
        0x8007_0420 => ("Was already running", false),
        0x8007_10E0 => ("Windows refused to start it", true),
        0x8004_1323 => ("The scheduler was too busy", true),
        0x8004_1326 => ("Turned off", false),
        0x8007_0002 | 2 => ("Its program is missing", true),
        0x8007_0003 | 3 => ("Its folder is missing", true),
        0x8007_0005 | 5 => ("Access was denied", true),
        0xC000_013A => ("Was closed", false),
        0xC000_0005 => ("Crashed", true),
        0xC000_0142 => ("Could not start", true),
        0xFFFF_FFFF => ("Failed", true),
        0x8004_0154 | 0x8002_0005 => ("A part of it is not installed", true),
        _ => ("", true),
    };
    if !plain.0.is_empty() {
        return (plain.0.into(), plain.1);
    }
    if code & 0x8000_0000 != 0 {
        let m = HRESULT(code as i32).message();
        let m = m.trim().trim_end_matches('.');
        if !m.is_empty() {
            return (format!("{m} (0x{code:08X})"), true);
        }
        return (format!("Failed (0x{code:08X})"), true);
    }
    (format!("Ended with code {code}"), true)
}

// --- Changes --------------------------------------------------------------------------------

fn find(path: &str) -> crate::Result<IRegisteredTask> {
    // SAFETY: live interfaces.
    unsafe {
        service()?
            .GetFolder(&BSTR::from("\\"))?
            .GetTask(&BSTR::from(path))
    }
}

/// Starts a task now.
pub fn run(path: &str) -> crate::Result<()> {
    // SAFETY: live interface; no parameters for the task.
    unsafe { find(path)?.Run(&VARIANT::default()) }.map(|_| ())
}

/// Ends a running task.
pub fn end(path: &str) -> crate::Result<()> {
    // SAFETY: live interface; the flags are reserved.
    unsafe { find(path)?.Stop(0) }
}

/// How a task is, if there is one of that path: whether it is on, and when it last ran.
pub fn look(path: &str) -> Option<(bool, Option<u64>)> {
    let t = read(&find(path).ok()?, "")?;
    Some((t.state != State::Off, t.last))
}

/// How often a task of ours runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Often {
    Daily,
    Weekly,
}

/// A task that runs `program` with `args` as this user, at noon or as soon as the PC is on
/// after that; not while it runs on battery. (Pure; unit tested.)
/// <https://learn.microsoft.com/en-us/windows/win32/taskschd/task-scheduler-schema>
fn task_xml(about: &str, program: &str, args: &str, often: Often) -> String {
    let x = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let when = match often {
        Often::Daily => "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>",
        Often::Weekly => {
            "<ScheduleByWeek><WeeksInterval>1</WeeksInterval><DaysOfWeek><Sunday/></DaysOfWeek></ScheduleByWeek>"
        }
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<RegistrationInfo><Author>CrowShell</Author><Description>{}</Description></RegistrationInfo>
<Triggers><CalendarTrigger><StartBoundary>2026-01-04T12:00:00</StartBoundary><Enabled>true</Enabled>{when}</CalendarTrigger></Triggers>
<Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>true</DisallowStartIfOnBatteries><StartWhenAvailable>true</StartWhenAvailable><ExecutionTimeLimit>PT1H</ExecutionTimeLimit><Priority>7</Priority></Settings>
<Actions Context="Author"><Exec><Command>{}</Command><Arguments>{}</Arguments></Exec></Actions>
</Task>"#,
        x(about),
        x(program),
        x(args)
    )
}

/// Makes such a task at `path`, in place of one that is there.
/// <https://learn.microsoft.com/en-us/windows/win32/api/taskschd/nf-taskschd-itaskfolder-registertask>
pub fn register(
    path: &str,
    about: &str,
    program: &str,
    args: &str,
    often: Often,
) -> crate::Result<()> {
    let xml = task_xml(about, program, args, often);
    let no = VARIANT::default();
    // SAFETY: live interfaces; empty variants: this user, no password, the usual rights.
    unsafe {
        service()?.GetFolder(&BSTR::from("\\"))?.RegisterTask(
            &BSTR::from(path),
            &BSTR::from(xml.as_str()),
            TASK_CREATE_OR_UPDATE.0,
            &no,
            &no,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &no,
        )?;
    }
    Ok(())
}

pub fn set_enabled(path: &str, on: bool) -> crate::Result<()> {
    // SAFETY: live interface.
    unsafe { find(path)?.SetEnabled(VARIANT_BOOL::from(on)) }
}

/// Makes a task of this user's, or changes the one of that name, which runs while the user is
/// signed in. `xml` is as Windows describes tasks.
/// <https://learn.microsoft.com/en-us/windows/win32/taskschd/task-scheduler-schema>
/// <https://learn.microsoft.com/en-us/windows/win32/api/taskschd/nf-taskschd-itaskfolder-registertask>
pub fn register_xml(path: &str, xml: &str) -> crate::Result<()> {
    let no = VARIANT::default();
    // SAFETY: live interfaces; empty variants: this user, no password, the usual rights.
    unsafe {
        service()?.GetFolder(&BSTR::from("\\"))?.RegisterTask(
            &BSTR::from(path),
            &BSTR::from(xml),
            TASK_CREATE_OR_UPDATE.0,
            &no,
            &no,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &no,
        )?;
    }
    Ok(())
}

/// Makes a task that runs as the system (`xml` as Windows describes tasks, its principal the
/// system's), or changes the one of that name. Needs an administrator.
/// <https://learn.microsoft.com/en-us/windows/win32/api/taskschd/nf-taskschd-itaskfolder-registertask>
/// (`TASK_LOGON_SERVICE_ACCOUNT`, user "SYSTEM")
pub fn register_as_system(path: &str, xml: &str) -> crate::Result<()> {
    use windows::Win32::System::TaskScheduler::TASK_LOGON_SERVICE_ACCOUNT;
    let no = VARIANT::default();
    let system = VARIANT::from(BSTR::from("SYSTEM"));
    // SAFETY: live interfaces; the variants outlive the call: the system, no password.
    unsafe {
        service()?.GetFolder(&BSTR::from("\\"))?.RegisterTask(
            &BSTR::from(path),
            &BSTR::from(xml),
            TASK_CREATE_OR_UPDATE.0,
            &system,
            &no,
            TASK_LOGON_SERVICE_ACCOUNT,
            &no,
        )?;
    }
    Ok(())
}

pub fn delete(path: &str) -> crate::Result<()> {
    let (folder, name) = path.rsplit_once('\\').unwrap_or(("", path));
    let folder = if folder.is_empty() { "\\" } else { folder };
    // SAFETY: live interfaces; the flags are reserved.
    unsafe {
        service()?
            .GetFolder(&BSTR::from(folder))?
            .DeleteTask(&BSTR::from(name), 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_are_told_in_xml() {
        let x = task_xml("a", r"C:\A & B\c.exe", "--clean <x>", Often::Weekly);
        assert!(x.contains(r"<Command>C:\A &amp; B\c.exe</Command>"));
        assert!(x.contains("<Arguments>--clean &lt;x&gt;</Arguments>"));
        assert!(x.contains("<Sunday/>") && !x.contains("ScheduleByDay"));
    }

    #[test]
    fn durations_in_words() {
        assert_eq!(duration("PT10M").as_deref(), Some("10 minutes"));
        assert_eq!(duration("PT1H30M").as_deref(), Some("1 hour 30 minutes"));
        assert_eq!(duration("P1D").as_deref(), Some("1 day"));
        assert_eq!(duration(""), None);
        assert_eq!(duration("nonsense"), None);
    }

    #[test]
    fn triggers_in_words() {
        let t = |kind| Trigger {
            kind,
            start: String::new(),
            every: String::new(),
            during: String::new(),
            off: false,
        };
        assert_eq!(t(Kind::Daily(1)).words(), "Every day");
        assert_eq!(t(Kind::Daily(3)).words(), "Every 3 days");
        assert_eq!(t(Kind::Weekly(0b0111110, 1)).words(), "Monday to Friday");
        assert_eq!(
            t(Kind::Weekly(0b0100010, 1)).words(),
            "Every Monday and Friday"
        );
        assert_eq!(
            t(Kind::Monthly(1 | 1 << 14, 0xFFF)).words(),
            "On day 1 and 15 of every month"
        );
        assert_eq!(
            t(Kind::MonthlyDow(0b100, 0b10, 1)).words(),
            "On the second Tuesday of January"
        );
        assert_eq!(
            t(Kind::SignIn(r"PC\Vlad".into())).words(),
            "When Vlad signs in"
        );
        let q = r#"<QueryList><Query Id="0" Path="System"><Select Path="System">*[System[(EventID=41)]]</Select></Query></QueryList>"#;
        assert_eq!(
            t(Kind::Event(q.into())).words(),
            "When event 41 is written to the log System"
        );
        let mut r = t(Kind::Boot);
        r.every = "PT5M".into();
        r.off = true;
        assert_eq!(r.words(), "When the PC starts, then every 5 minutes (off)");
    }

    #[test]
    fn results_in_words() {
        assert_eq!(result_words(0), ("Worked".into(), false));
        assert_eq!(result_words(0x41303), ("Has not run yet".into(), false));
        assert_eq!(result_words(7), ("Ended with code 7".into(), true));
        assert!(result_words(0x8007_0057).0.contains("0x80070057"));
    }

    /// Reading changes nothing; every Windows has tasks.
    #[test]
    fn lists_tasks() {
        let _com = crate::com::init_mta();
        let all = list().unwrap();
        assert!(!all.is_empty());
        assert!(all.iter().all(|t| t.path.starts_with('\\')));
    }
}
