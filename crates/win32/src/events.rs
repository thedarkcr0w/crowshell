//! Windows' event logs (what Event Viewer shows), read only, and what they say about crashes.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtquery>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtrender>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtformatmessage>
//! - <https://learn.microsoft.com/en-us/windows/win32/wes/consuming-events> (the XPath subset)
//!
//! Reading takes a while: call it from a worker thread.

use std::collections::HashMap;

use windows::Win32::Foundation::{
    ERROR_EVT_MAX_INSERTS_REACHED, ERROR_EVT_UNRESOLVED_PARAMETER_INSERT,
    ERROR_EVT_UNRESOLVED_VALUE_INSERT, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, FILETIME,
    SYSTEMTIME,
};
use windows::Win32::Security::{GetLengthSid, LookupAccountSidW, PSID, SID_NAME_USE};
use windows::Win32::System::EventLog::{
    EVT_HANDLE, EVT_VARIANT, EvtClose, EvtCreateRenderContext, EvtFormatMessage,
    EvtFormatMessageEvent, EvtNext, EvtOpenPublisherMetadata, EvtQuery, EvtQueryChannelPath,
    EvtQueryReverseDirection, EvtRender, EvtRenderContextSystem, EvtRenderContextUser,
    EvtRenderEventValues, EvtSystemComputer, EvtSystemEventID, EvtSystemEventRecordId,
    EvtSystemLevel, EvtSystemProcessID, EvtSystemProviderName, EvtSystemTimeCreated,
    EvtSystemUserID, EvtVarTypeBoolean, EvtVarTypeByte, EvtVarTypeFileTime, EvtVarTypeHexInt32,
    EvtVarTypeHexInt64, EvtVarTypeInt16, EvtVarTypeInt32, EvtVarTypeInt64, EvtVarTypeSid,
    EvtVarTypeSizeT, EvtVarTypeString, EvtVarTypeUInt16, EvtVarTypeUInt32, EvtVarTypeUInt64,
};
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::core::{PCWSTR, PWSTR};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Critical,
    Error,
    Warning,
    Information,
}

impl Level {
    pub const ALL: [Level; 4] = [
        Level::Critical,
        Level::Error,
        Level::Warning,
        Level::Information,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Level::Critical => "Critical",
            Level::Error => "Error",
            Level::Warning => "Warning",
            Level::Information => "Information",
        }
    }

    fn of(v: u8) -> Self {
        match v {
            1 => Level::Critical,
            2 => Level::Error,
            3 => Level::Warning,
            _ => Level::Information, // 0 is "always", 5 and up verbose
        }
    }

    fn xpath(self) -> &'static str {
        match self {
            Level::Critical => "Level=1",
            Level::Error => "Level=2",
            Level::Warning => "Level=3",
            Level::Information => "Level=0 or Level=4 or Level=5",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Event {
    /// Its number in its log.
    pub record: u64,
    pub id: u32,
    pub level: Level,
    /// The program or part of Windows that wrote it.
    pub source: String,
    /// A `FILETIME`.
    pub time: u64,
    pub process: u32,
    pub user: Option<String>,
    pub computer: String,
    pub message: String,
}

/// Which events to read.
#[derive(Clone, Debug, Default)]
pub struct Query {
    /// "System", "Application", "Security", "Setup".
    pub log: String,
    /// Empty: all of them.
    pub levels: Vec<Level>,
    pub source: Option<String>,
    /// From and up to these `FILETIME`s.
    pub since: Option<u64>,
    pub until: Option<u64>,
}

impl Query {
    fn xpath(&self) -> String {
        let mut parts = Vec::new();
        if !self.levels.is_empty() && self.levels.len() < Level::ALL.len() {
            let l: Vec<_> = self.levels.iter().map(|l| l.xpath()).collect();
            parts.push(format!("({})", l.join(" or ")));
        }
        if let Some(s) = &self.source {
            // XPath 1.0 has no escapes: a name with both kinds of quotes cannot be said.
            let q = if s.contains('\'') { '"' } else { '\'' };
            parts.push(format!("Provider[@Name={q}{s}{q}]"));
        }
        if let Some(t) = time_condition(self.since, self.until) {
            parts.push(t);
        }
        if parts.is_empty() {
            "*".into()
        } else {
            format!("*[System[{}]]", parts.join(" and "))
        }
    }
}

fn time_condition(since: Option<u64>, until: Option<u64>) -> Option<String> {
    let a = since.and_then(iso).map(|t| format!("@SystemTime>='{t}'"));
    let b = until.and_then(iso).map(|t| format!("@SystemTime<'{t}'"));
    let both: Vec<String> = a.into_iter().chain(b).collect();
    (!both.is_empty()).then(|| format!("TimeCreated[{}]", both.join(" and ")))
}

/// A `FILETIME` as "2026-12-10T08:30:00.000Z".
fn iso(t: u64) -> Option<String> {
    let ft = FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    };
    let mut s = SYSTEMTIME::default();
    // SAFETY: both structs outlive the call.
    unsafe { FileTimeToSystemTime(&ft, &mut s) }.ok()?;
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        s.wYear, s.wMonth, s.wDay, s.wHour, s.wMinute, s.wSecond, s.wMilliseconds
    ))
}

/// An event log handle, closed on drop.
struct Handle(EVT_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned and open; closed once.
        let _ = unsafe { EvtClose(self.0) };
    }
}

/// What a rendered value holds.
#[derive(Clone, Debug)]
enum Value {
    Text(String),
    Number(u64),
    Sid(Vec<u8>),
    None,
}

impl Value {
    fn number(&self) -> u64 {
        match self {
            Value::Number(n) => *n,
            _ => 0,
        }
    }

    fn text(&self) -> String {
        match self {
            Value::Text(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        }
    }
}

struct Reader {
    system: Handle,
    user: Handle,
    /// The messages of each source (`None`: it has none any more).
    sources: HashMap<String, Option<Handle>>,
    users: HashMap<Vec<u8>, Option<String>>,
    /// Space for rendered values; `u64` so that they are aligned.
    space: Vec<u64>,
    text: Vec<u16>,
}

impl Reader {
    fn new() -> crate::Result<Self> {
        // SAFETY: no value paths: one of the two ready-made contexts.
        let context = |flags| unsafe { EvtCreateRenderContext(None, flags) }.map(Handle);
        Ok(Self {
            system: context(EvtRenderContextSystem.0 as u32)?,
            user: context(EvtRenderContextUser.0 as u32)?,
            sources: HashMap::new(),
            users: HashMap::new(),
            space: vec![0; 1024],
            text: vec![0; 4096],
        })
    }

    /// The system values of an event, or the ones its source wrote.
    fn values(&mut self, event: &Handle, system: bool) -> crate::Result<Vec<Value>> {
        let context = if system { self.system.0 } else { self.user.0 };
        for _ in 0..2 {
            let (mut used, mut count) = (0u32, 0u32);
            // SAFETY: `space` has the size passed and the alignment of EVT_VARIANT; both
            // handles are open.
            let r = unsafe {
                EvtRender(
                    Some(context),
                    event.0,
                    EvtRenderEventValues.0 as u32,
                    (self.space.len() * 8) as u32,
                    Some(self.space.as_mut_ptr().cast()),
                    &mut used,
                    &mut count,
                )
            };
            match r {
                Ok(()) => {
                    // SAFETY: on success the buffer starts with `count` EVT_VARIANTs, whose
                    // pointers lead into the same buffer, which lives while they are read.
                    return Ok(unsafe {
                        std::slice::from_raw_parts(
                            self.space.as_ptr().cast::<EVT_VARIANT>(),
                            count as usize,
                        )
                        .iter()
                        .map(|v| read_value(v))
                        .collect()
                    });
                }
                Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {
                    self.space.resize(used as usize / 8 + 1, 0);
                }
                Err(e) => return Err(e),
            }
        }
        Err(crate::Error::empty())
    }

    /// What an event says, in the user's language.
    fn message(&mut self, source: &str, event: &Handle) -> Option<String> {
        if !self.sources.contains_key(source) {
            let w = crate::wide(source);
            // SAFETY: NUL-terminated name; no log file; the user's language.
            let h =
                unsafe { EvtOpenPublisherMetadata(None, PCWSTR(w.as_ptr()), PCWSTR::null(), 0, 0) };
            self.sources.insert(source.into(), h.ok().map(Handle));
        }
        let metadata = self.sources.get(source)?.as_ref()?.0;
        for _ in 0..2 {
            let mut used = 0u32;
            // SAFETY: open handles; the binding passes the buffer's length.
            let r = unsafe {
                EvtFormatMessage(
                    Some(metadata),
                    Some(event.0),
                    0,
                    None,
                    EvtFormatMessageEvent.0 as u32,
                    Some(&mut self.text),
                    &mut used,
                )
            };
            let filled = match r {
                Ok(()) => true,
                Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {
                    self.text.resize(used as usize + 1, 0);
                    continue;
                }
                // Something in the message could not be filled in; the rest could.
                Err(e) => [
                    ERROR_EVT_UNRESOLVED_VALUE_INSERT,
                    ERROR_EVT_UNRESOLVED_PARAMETER_INSERT,
                    ERROR_EVT_MAX_INSERTS_REACHED,
                ]
                .iter()
                .any(|w| e.code() == w.to_hresult()),
            };
            if !filled {
                return None;
            }
            let n = (used as usize).min(self.text.len());
            let s = String::from_utf16_lossy(&self.text[..n]);
            let s = s.trim_end_matches('\0').trim();
            return (!s.is_empty()).then(|| s.replace("\r\n", "\n"));
        }
        None
    }

    fn user(&mut self, sid: Vec<u8>) -> Option<String> {
        self.users
            .entry(sid)
            .or_insert_with_key(|sid| account_name(sid))
            .clone()
    }

    fn event(&mut self, h: &Handle) -> crate::Result<Event> {
        let v = self.values(h, true)?;
        let get = |p: windows::Win32::System::EventLog::EVT_SYSTEM_PROPERTY_ID| {
            v.get(p.0 as usize).cloned().unwrap_or(Value::None)
        };
        let source = get(EvtSystemProviderName).text();
        let message = match self.message(&source, h) {
            Some(m) => m,
            // Its source is gone, or never said how to put it: what it wrote, plainly.
            None => {
                let data: Vec<String> = self
                    .values(h, false)
                    .unwrap_or_default()
                    .iter()
                    .map(Value::text)
                    .filter(|s| !s.trim().is_empty())
                    .collect();
                if data.is_empty() {
                    "(Its source left no description.)".into()
                } else {
                    data.join("\n")
                }
            }
        };
        let user = match get(EvtSystemUserID) {
            Value::Sid(s) => self.user(s),
            _ => None,
        };
        Ok(Event {
            record: get(EvtSystemEventRecordId).number(),
            id: get(EvtSystemEventID).number() as u32,
            level: Level::of(get(EvtSystemLevel).number() as u8),
            source,
            time: get(EvtSystemTimeCreated).number(),
            process: get(EvtSystemProcessID).number() as u32,
            user,
            computer: get(EvtSystemComputer).text(),
            message,
        })
    }
}

/// # Safety
/// `v` must have been rendered by `EvtRender` into memory that is still there.
unsafe fn read_value(v: &EVT_VARIANT) -> Value {
    const ARRAY: u32 = 128;
    if v.Type & ARRAY != 0 {
        return Value::None;
    }
    let kind = windows::Win32::System::EventLog::EVT_VARIANT_TYPE(v.Type as i32);
    // SAFETY: the type says which member of the union holds the value; pointers are valid
    // per the contract.
    unsafe {
        let a = &v.Anonymous;
        match kind {
            k if k == EvtVarTypeString => Value::Text(a.StringVal.to_string().unwrap_or_default()),
            k if k == EvtVarTypeByte => Value::Number(a.ByteVal.into()),
            k if k == EvtVarTypeBoolean => Value::Number(a.BooleanVal.as_bool().into()),
            k if k == EvtVarTypeInt16 => Value::Number(a.Int16Val as u64),
            k if k == EvtVarTypeUInt16 => Value::Number(a.UInt16Val.into()),
            k if k == EvtVarTypeInt32 => Value::Number(a.Int32Val as u64),
            k if k == EvtVarTypeUInt32 || k == EvtVarTypeHexInt32 => {
                Value::Number(a.UInt32Val.into())
            }
            k if k == EvtVarTypeInt64 => Value::Number(a.Int64Val as u64),
            k if k == EvtVarTypeUInt64 || k == EvtVarTypeHexInt64 => Value::Number(a.UInt64Val),
            k if k == EvtVarTypeSizeT => Value::Number(a.SizeTVal as u64),
            k if k == EvtVarTypeFileTime => Value::Number(a.FileTimeVal),
            k if k == EvtVarTypeSid && !a.SidVal.0.is_null() => {
                let n = GetLengthSid(a.SidVal) as usize;
                Value::Sid(std::slice::from_raw_parts(a.SidVal.0.cast::<u8>(), n).to_vec())
            }
            _ => Value::None,
        }
    }
}

/// "DOMAIN\name" of a SID.
fn account_name(sid: &[u8]) -> Option<String> {
    let mut name = [0u16; 256];
    let mut domain = [0u16; 256];
    let (mut n, mut d) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    // SAFETY: `sid` is a SID copied whole; both buffers hold the lengths passed.
    unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            PSID(sid.as_ptr() as *mut _),
            Some(PWSTR(name.as_mut_ptr())),
            &mut n,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut d,
            &mut kind,
        )
        .ok()?;
    }
    let name = String::from_utf16_lossy(&name[..(n as usize).min(256)]);
    let domain = String::from_utf16_lossy(&domain[..(d as usize).min(256)]);
    Some(if domain.is_empty() {
        name
    } else {
        format!(r"{domain}\{name}")
    })
}

/// Calls `f` with the events of `log` that match, newest first, until it says to stop.
fn each(
    log: &str,
    xpath: &str,
    mut f: impl FnMut(&mut Reader, &Handle) -> bool,
) -> crate::Result<()> {
    let (log, xpath) = (crate::wide(log), crate::wide(xpath));
    // SAFETY: NUL-terminated strings that outlive the call.
    let results = Handle(unsafe {
        EvtQuery(
            None,
            PCWSTR(log.as_ptr()),
            PCWSTR(xpath.as_ptr()),
            (EvtQueryChannelPath.0 | EvtQueryReverseDirection.0) as u32,
        )?
    });
    let mut reader = Reader::new()?;
    loop {
        let mut batch = [0isize; 64];
        let mut n = 0u32;
        // SAFETY: open handle; the binding passes the array's length; no waiting.
        match unsafe { EvtNext(results.0, &mut batch, u32::MAX, 0, &mut n) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => return Ok(()),
            Err(e) => return Err(e),
        }
        // All of them, so that all are closed.
        let events: Vec<Handle> = batch[..n as usize]
            .iter()
            .map(|h| Handle(EVT_HANDLE(*h)))
            .collect();
        for h in &events {
            if !f(&mut reader, h) {
                return Ok(());
            }
        }
    }
}

/// The newest `max` events that match, newest first.
pub fn read(q: &Query, max: usize) -> crate::Result<Vec<Event>> {
    let mut out = Vec::new();
    if max == 0 {
        return Ok(out);
    }
    each(&q.log, &q.xpath(), |r, h| {
        if let Ok(e) = r.event(h) {
            out.push(e);
        }
        out.len() < max
    })?;
    Ok(out)
}

/// What went wrong, for the reliability summary.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trouble {
    /// Windows stopped with a bug check ("blue screen").
    BugCheck,
    /// The PC lost power, was reset, or hung.
    PowerLoss,
    Crash,
    Hang,
    /// Windows restarted the graphics driver.
    DriverReset,
    /// The processor, memory or a bus reported a fault.
    Hardware,
}

impl Trouble {
    pub const ALL: [Trouble; 6] = [
        Trouble::BugCheck,
        Trouble::PowerLoss,
        Trouble::Hardware,
        Trouble::DriverReset,
        Trouble::Crash,
        Trouble::Hang,
    ];
}

#[derive(Clone, Debug)]
pub struct Incident {
    pub what: Trouble,
    /// A `FILETIME`.
    pub time: u64,
    /// The app, or empty when it was the PC.
    pub app: String,
    /// What is known about why.
    pub why: String,
    pub event: Event,
}

/// Crashes, bug checks and unexpected shutdowns since a `FILETIME`, newest first.
pub fn incidents(since: u64) -> crate::Result<Vec<Incident>> {
    let mut out: Vec<Incident> = Vec::new();
    let time = time_condition(Some(since), None).unwrap_or_else(|| "EventID>0".into());
    let app = format!(
        "*[System[{time} and ((Provider[@Name='Application Error'] and EventID=1000) or \
         (Provider[@Name='Application Hang'] and EventID=1002))]]"
    );
    let sys = format!(
        "*[System[{time} and ((Provider[@Name='Microsoft-Windows-Kernel-Power'] and EventID=41) \
         or (Provider[@Name='Microsoft-Windows-WER-SystemErrorReporting'] and EventID=1001) \
         or (Provider[@Name='Display'] and EventID=4101) \
         or (Provider[@Name='Microsoft-Windows-WHEA-Logger'] and (Level=1 or Level=2)))]]"
    );
    let mut add = |r: &mut Reader, h: &Handle| {
        if let Ok(event) = r.event(h) {
            let data: Vec<String> = r
                .values(h, false)
                .unwrap_or_default()
                .iter()
                .map(Value::text)
                .collect();
            out.push(incident(event, &data));
        }
        out.len() < 5000
    };
    each("Application", &app, &mut add)?;
    each("System", &sys, &mut add)?;
    // A bug check is written down twice: as such, and as a start without a shutdown before.
    const MINUTES_10: u64 = 6_000_000_000;
    let checks: Vec<u64> = out
        .iter()
        .filter(|i| i.event.id == 1001 && i.what == Trouble::BugCheck)
        .map(|i| i.time)
        .collect();
    out.retain(|i| i.event.id != 41 || !checks.iter().any(|t| t.abs_diff(i.time) < MINUTES_10));
    out.sort_by_key(|i| std::cmp::Reverse(i.time));
    Ok(out)
}

/// Says what an event of [`incidents`] means (pure; unit tested).
fn incident(event: Event, data: &[String]) -> Incident {
    let at = |i: usize| data.get(i).map(String::as_str).unwrap_or("");
    let (what, app, why) = match (event.source.as_str(), event.id) {
        ("Application Error", _) => {
            let mut why = String::new();
            if !at(3).is_empty() && !at(3).eq_ignore_ascii_case(at(0)) && at(3) != "unknown" {
                why = format!("in {}", at(3));
            }
            if !at(6).is_empty() {
                let code = at(6).trim_start_matches("0x");
                let words = exception_words(u32::from_str_radix(code, 16).unwrap_or(0));
                why = [words, &why].join(" ").trim().to_string();
            }
            (Trouble::Crash, at(0).to_string(), why)
        }
        ("Application Hang", _) => (
            Trouble::Hang,
            at(0).to_string(),
            "stopped answering and was closed".into(),
        ),
        ("Display", _) => (
            Trouble::DriverReset,
            String::new(),
            "The graphics driver stopped answering; Windows restarted it".into(),
        ),
        ("Microsoft-Windows-WHEA-Logger", _) => (
            Trouble::Hardware,
            String::new(),
            event.message.lines().next().unwrap_or("").to_string(),
        ),
        ("Microsoft-Windows-WER-SystemErrorReporting", _) => {
            let code = at(0).split_whitespace().next().unwrap_or("");
            (Trouble::BugCheck, String::new(), format!("code {code}"))
        }
        // Kernel-Power 41: the first value is the bug check's code, or 0.
        _ => match at(0).parse::<u64>() {
            Ok(code) if code != 0 => (
                Trouble::BugCheck,
                String::new(),
                format!("code 0x{code:08x}"),
            ),
            _ => (
                Trouble::PowerLoss,
                String::new(),
                "It lost power, was reset, or hung".into(),
            ),
        },
    };
    Incident {
        what,
        time: event.time,
        app,
        why,
        event,
    }
}

fn exception_words(code: u32) -> &'static str {
    match code {
        0xC000_0005 => "used memory it does not own",
        0xC000_0409 => "stopped itself on finding damage (stack or fast fail)",
        0xC000_0374 => "damaged its own memory (heap)",
        0xC000_00FD => "ran out of stack",
        0xC000_001D => "ran an instruction this processor does not have",
        0xC000_0094 => "divided by zero",
        0xC000_0006 => "could not read from a disk or network",
        0xC000_0135 | 0xC000_007B => "misses a file it needs",
        0x8000_0003 => "ran into a breakpoint",
        0xE043_4352 => "ended on an unhandled .NET error",
        0xE06D_7363 => "ended on an unhandled C++ error",
        _ => "ended on an unexpected error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(source: &str, id: u32) -> Event {
        Event {
            record: 1,
            id,
            level: Level::Error,
            source: source.into(),
            time: 0,
            process: 0,
            user: None,
            computer: String::new(),
            message: String::new(),
        }
    }

    #[test]
    fn queries_in_xpath() {
        let mut q = Query {
            log: "System".into(),
            ..Default::default()
        };
        assert_eq!(q.xpath(), "*");
        q.levels = vec![Level::Critical, Level::Error];
        assert_eq!(q.xpath(), "*[System[(Level=1 or Level=2)]]");
        q.source = Some("Bob's service".into());
        q.since = Some(133_500_000_000_000_000);
        assert_eq!(
            q.xpath(),
            "*[System[(Level=1 or Level=2) and Provider[@Name=\"Bob's service\"] and \
             TimeCreated[@SystemTime>='2024-01-17T21:20:00.000Z']]]"
        );
    }

    #[test]
    fn incidents_in_words() {
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let i = incident(
            event("Application Error", 1000),
            &s(&["game.exe", "1", "x", "ntdll.dll", "1", "x", "c0000005"]),
        );
        assert_eq!(i.what, Trouble::Crash);
        assert_eq!(i.app, "game.exe");
        assert_eq!(i.why, "used memory it does not own in ntdll.dll");
        let k = |code: &str| incident(event("Microsoft-Windows-Kernel-Power", 41), &s(&[code]));
        assert_eq!(k("0").what, Trouble::PowerLoss);
        assert_eq!(k("59").what, Trouble::BugCheck);
        assert_eq!(k("59").why, "code 0x0000003b");
    }

    /// Reading changes nothing; every Windows has events in its System log.
    #[test]
    fn reads_the_system_log() {
        let q = Query {
            log: "System".into(),
            ..Default::default()
        };
        let all = read(&q, 20).unwrap();
        assert!(!all.is_empty());
        assert!(all.iter().all(|e| !e.source.is_empty() && e.time > 0));
        assert!(
            all.iter()
                .any(|e| e.message != "(Its source left no description.)")
        );
        assert!(read(&Query::default(), 1).is_err()); // no log named
    }
}
