//! Settings > Background: the services Windows keeps running that CrowShell has its own of, or
//! that few people need: what each is for, whether it runs and the memory it has, and a switch.
//!
//! The switch does something only when it is clicked: the service is stopped and Windows no
//! longer starts it ("Disabled"), or is set back to how it started before, which is kept in
//! `%LOCALAPPDATA%\CrowShell\services-before`. It needs an administrator: this program runs
//! itself elevated for the one change (`--service`), and only for services in [`CANDIDATES`].
//! What keeps the PC safe is never in that list (unit tested).

use std::collections::HashMap;
use std::path::PathBuf;

use crow_win32::services::{self, StartType, State};
use crow_win32::{Win, elevated, procs};

use crate::page::{Group, Note, Row, Source, Tone, Worker};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Why {
    /// CrowShell does it itself.
    Replaced,
    /// Few people need it.
    Rare,
    /// Reports about this PC.
    Reports,
}

struct Candidate {
    /// Its key name.
    name: &'static str,
    why: Why,
    /// How Windows sets it up, for turning it on when nothing is remembered.
    usual: StartType,
    /// What it is, and what is missing without it.
    about: &'static str,
}

const fn c(name: &'static str, why: Why, usual: StartType, about: &'static str) -> Candidate {
    Candidate {
        name,
        why,
        usual,
        about,
    }
}

use StartType::{Automatic as Auto, AutomaticDelayed as Delayed, Manual};
use Why::{Rare, Replaced, Reports};

const CANDIDATES: [Candidate; 27] = [
    c(
        "WSearch",
        Replaced,
        Delayed,
        "Indexes files. The launcher and Files search by name without it; not inside files.",
    ),
    c(
        "ShellHWDetection",
        Replaced,
        Auto,
        "AutoPlay for drives and discs, which Explorer shows. Nothing is missing here.",
    ),
    c(
        "CDPSvc",
        Replaced,
        Delayed,
        "Nearby sharing, Phone Link and Windows' own Night light. CrowShell's Night light stays.",
    ),
    c(
        "WMPNetworkSvc",
        Replaced,
        Manual,
        "Shares Windows Media Player's library on the network.",
    ),
    c(
        "SysMain",
        Rare,
        Auto,
        "Loads apps into memory ahead of time. Without it some start slower, and memory isn't compressed.",
    ),
    c(
        "DoSvc",
        Rare,
        Delayed,
        "Shares downloaded updates with other PCs. Updates still come, from Microsoft alone.",
    ),
    c(
        "lfsvc",
        Rare,
        Manual,
        "Tells apps where you are. Without it maps and weather don't find you.",
    ),
    c(
        "MapsBroker",
        Rare,
        Delayed,
        "Downloaded maps. Without it apps have no maps while offline.",
    ),
    c(
        "PcaSvc",
        Rare,
        Delayed,
        "Notices old programs that go wrong and offers compatibility settings.",
    ),
    c(
        "DPS",
        Rare,
        Auto,
        "Finds problems for Windows' troubleshooters, which then no longer work.",
    ),
    c(
        "WdiSystemHost",
        Rare,
        Manual,
        "Runs the troubleshooters' checks, for the Diagnostic Policy Service.",
    ),
    c(
        "Spooler",
        Rare,
        Auto,
        "Prints. Without it there are no printers, and no \u{201C}Print to PDF\u{201D}.",
    ),
    c(
        "StiSvc",
        Rare,
        Manual,
        "Gets pictures from scanners and cameras. Without it those aren't found.",
    ),
    c("Fax", Rare, Manual, "Sends and receives faxes."),
    c(
        "PhoneSvc",
        Rare,
        Manual,
        "Phone calls through the PC. Without it Phone Link can't call.",
    ),
    c(
        "icssvc",
        Rare,
        Manual,
        "Shares this PC's connection with other devices as a hotspot.",
    ),
    c(
        "SEMgrSvc",
        Rare,
        Manual,
        "Payments by holding the PC to a terminal (NFC).",
    ),
    c("WalletService", Rare, Manual, "Windows' old Wallet app."),
    c(
        "XblAuthManager",
        Rare,
        Manual,
        "Signs in to Xbox Live. Games from the Xbox app and some in the Store need it.",
    ),
    c(
        "XblGameSave",
        Rare,
        Manual,
        "Keeps saved games in step with Xbox Live.",
    ),
    c(
        "XboxNetApiSvc",
        Rare,
        Manual,
        "Multiplayer and party chat through Xbox Live.",
    ),
    c(
        "XboxGipSvc",
        Rare,
        Manual,
        "Newer Xbox controllers and headsets. Leave it on if you have one.",
    ),
    c(
        "RetailDemo",
        Rare,
        Manual,
        "Turns the PC into a shop's display model.",
    ),
    c(
        "DiagTrack",
        Reports,
        Auto,
        "Sends Microsoft reports of how Windows is used and how it runs.",
    ),
    c(
        "InventorySvc",
        Reports,
        Manual,
        "Lists the programs and devices here, to tell if a newer Windows would run.",
    ),
    c(
        "dmwappushservice",
        Reports,
        Manual,
        "Receives commands for PCs a company manages, and passes reports on.",
    ),
    c(
        "WerSvc",
        Reports,
        Manual,
        "Sends Microsoft a report when a program crashes.",
    ),
];

/// A service of [`CANDIDATES`] on this PC.
struct Found {
    /// Its place in [`CANDIDATES`].
    i: usize,
    display: String,
    state: State,
    start: Option<StartType>,
    /// Private bytes of its process, and how many other services are in it.
    memory: Option<(u64, usize)>,
}

enum Msg {
    Read(Result<Vec<Found>, String>),
    Changed(Note),
}

pub struct BackgroundPage {
    found: Option<Result<Vec<Found>, String>>,
    /// The one being changed.
    changing: Option<usize>,
    worker: Worker<Msg>,
}

/// Printers that are more than a way to make a file.
fn real_printer() -> bool {
    const MADE_UP: [&str; 4] = ["print to pdf", "xps", "onenote", "fax"];
    crow_win32::printers::list().is_ok_and(|v| {
        v.iter()
            .any(|p| !MADE_UP.iter().any(|m| p.driver.to_lowercase().contains(m)))
    })
}

fn read() -> Result<Vec<Found>, String> {
    let all = services::list().map_err(|e| e.message())?;
    let printer = real_printer();
    let mut out = Vec::new();
    for (i, c) in CANDIDATES.iter().enumerate() {
        let Some(s) = all.iter().find(|s| s.name.eq_ignore_ascii_case(c.name)) else {
            continue;
        };
        if c.name == "Spooler" && printer {
            continue; // in use
        }
        let others = all.iter().filter(|o| s.pid != 0 && o.pid == s.pid).count();
        let memory = procs::Proc::open(s.pid)
            .filter(|_| s.pid != 0)
            .and_then(|p| p.memory())
            .map(|m| (m.0, others.saturating_sub(1)));
        out.push(Found {
            i,
            display: s.display.clone(),
            state: s.state,
            start: services::config(c.name).ok().and_then(|c| c.start),
            memory,
        });
    }
    Ok(out)
}

impl BackgroundPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            found: None,
            changing: None,
            worker: Worker::new(win),
        };
        p.refresh();
        p
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(r) => self.found = Some(r),
                Msg::Changed(n) => {
                    self.changing = None;
                    note = n;
                }
            }
        }
        note
    }
}

fn mb(b: u64) -> String {
    format!("{:.0} MB", (b as f64 / 1_048_576.0).max(1.0))
}

/// "Running · 24 MB · starts with Windows".
fn state_line(f: &Found) -> (String, Tone) {
    let off = f.start == Some(StartType::Disabled);
    let mut s = match (f.state, off) {
        (State::Running, _) => "Running".to_string(),
        (State::Stopped, true) => return ("Off".into(), Tone::Plain),
        (State::Stopped, false) => "Not running".to_string(),
        (other, _) => other.label().to_string(),
    };
    match f.memory {
        Some((b, 0)) => s.push_str(&format!(" \u{B7} {}", mb(b))),
        Some((b, 1)) => s.push_str(&format!(" \u{B7} {} with 1 other service", mb(b))),
        Some((b, n)) => s.push_str(&format!(" \u{B7} {} with {n} other services", mb(b))),
        None => {}
    }
    s.push_str(match f.start {
        Some(StartType::Automatic | StartType::AutomaticDelayed) => " \u{B7} starts with Windows",
        Some(StartType::Manual) => " \u{B7} starts when something asks for it",
        Some(StartType::Disabled) => " \u{B7} not started again",
        _ => "",
    });
    let tone = match f.state {
        State::Running => Tone::Good,
        _ => Tone::Plain,
    };
    (s, tone)
}

impl Source for BackgroundPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(Msg::Read(read())));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        self.changing.is_some()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let found = match &self.found {
            None => {
                return vec![Group::new(
                    "",
                    vec![Row::new('\u{E895}', "Reading\u{2026}", "")],
                )];
            }
            Some(Err(e)) => {
                let row = Row::new('\u{E783}', "Windows' services can't be read", e.clone());
                return vec![Group::new("", vec![row.tone(Tone::Danger)])];
            }
            Some(Ok(v)) => v,
        };
        let on = |f: &&Found| f.start != Some(StartType::Disabled);
        let used: u64 = found.iter().filter_map(|f| Some(f.memory?.0)).sum();
        let running = found.iter().filter(|f| f.state == State::Running).count();
        let about = format!(
            "What Windows keeps running that CrowShell has its own of, or that few people need: \
             {running} of these run and have {}; {} are off. Turning one off stops it, and \
             Windows no longer starts it; turning it on sets it back to how it was. Windows \
             asks for an administrator.",
            mb(used),
            found.len() - found.iter().filter(on).count(),
        );
        let mut groups = vec![Group::default().about(about)];
        for (why, title, glyph) in [
            (Replaced, "CrowShell has its own", '\u{E8F7}'),
            (Rare, "Few people need", '\u{E912}'),
            (Reports, "Reports about this PC", '\u{E9D9}'),
        ] {
            let rows: Vec<Row> = found
                .iter()
                .filter(|f| CANDIDATES[f.i].why == why)
                .map(|f| {
                    let c = &CANDIDATES[f.i];
                    let (mut line, mut tone) = state_line(f);
                    if self.changing == Some(f.i) {
                        (line, tone) = ("Waiting for Windows\u{2026}".into(), Tone::Warning);
                    }
                    Row::new(glyph, &f.display, line)
                        .tone(tone)
                        .detail(c.about)
                        .switched(on(&f), f.i)
                })
                .collect();
            if !rows.is_empty() {
                groups.push(Group::new(title, rows));
            }
        }
        groups
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        let Some(Ok(found)) = &self.found else {
            return None;
        };
        let f = found.iter().find(|f| f.i == id)?;
        let name = CANDIDATES[id].name;
        let (display, start) = (f.display.clone(), f.start);
        let to = match start {
            // On again, as it was.
            Some(StartType::Disabled) => Before::load().start(name),
            Some(now) => {
                if let Err(e) = Before::remember(name, now) {
                    return Some((format!("Not turned off: can't save how it was: {e}"), true));
                }
                StartType::Disabled
            }
            None => return Some((format!("Windows doesn't say how {display} starts"), true)),
        };
        self.changing = Some(id);
        self.worker.then(move |r| {
            let done = change(name, to);
            let note = match &done {
                Ok(()) if to == StartType::Disabled => (format!("{display} is off"), false),
                Ok(()) => (format!("{display} is on"), false),
                Err(e) if elevated::cancelled(e) => ("Nothing was changed".into(), false),
                Err(e) => (format!("{display}: {}", e.message()), true),
            };
            r.send(Msg::Read(read()));
            r.send(Msg::Changed(Some(note)));
        });
        None
    }
}

// --- Changing one -----------------------------------------------------------------------------

/// How start types are written, in the file and on the command line.
const WORDS: [(StartType, &str); 4] = [
    (StartType::Automatic, "automatic"),
    (StartType::AutomaticDelayed, "automatic-delayed"),
    (StartType::Manual, "manual"),
    (StartType::Disabled, "off"),
];

fn word(s: StartType) -> &'static str {
    let found = WORDS.iter().find(|w| w.0 == s);
    found.map_or("manual", |w| w.1)
}

fn parse(w: &str) -> Option<StartType> {
    WORDS.iter().find(|x| x.1 == w).map(|x| x.0)
}

/// Sets a service's start type, and stops or starts it, as an administrator.
pub fn change(name: &str, to: StartType) -> crow_win32::Result<()> {
    if elevated::already() {
        return apply(name, to);
    }
    let args = format!("--service {name} {}", word(to));
    elevated::error_of(elevated::run(&elevated::this()?, &args)?)
}

fn apply(name: &str, to: StartType) -> crow_win32::Result<()> {
    services::set_start(name, to)?;
    match to {
        StartType::Disabled => services::stop(name),
        StartType::Automatic | StartType::AutomaticDelayed => services::start(name),
        _ => Ok(()),
    }
}

/// `--service NAME off|manual|automatic|automatic-delayed`, run elevated by [`change`]: the
/// exit code.
pub fn command(name: &str, to: &str) -> u32 {
    let c = CANDIDATES.iter().find(|c| c.name == name);
    match (c, parse(to)) {
        (Some(c), Some(to)) => elevated::code_of(&apply(c.name, to)),
        _ => 87, // ERROR_INVALID_PARAMETER
    }
}

/// How services started before they were turned off here.
#[derive(Default, Debug, PartialEq)]
struct Before(HashMap<String, StartType>);

impl Before {
    fn path() -> Option<PathBuf> {
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
        Some(dir.join("services-before"))
    }

    fn parse(text: &str) -> Self {
        let line = |l: &str| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_string(), parse(v.trim())?))
        };
        Self(text.lines().filter_map(line).collect())
    }

    fn to_text(&self) -> String {
        let mut v: Vec<_> = self.0.iter().collect();
        v.sort_by_key(|x| x.0);
        v.iter()
            .map(|(k, s)| format!("{k} = {}\n", word(**s)))
            .collect()
    }

    fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    fn remember(name: &str, start: StartType) -> std::io::Result<()> {
        let path = Self::path().ok_or_else(|| std::io::Error::other("no folder for it"))?;
        let mut b = Self::load();
        b.0.insert(name.into(), start);
        std::fs::write(path, b.to_text())
    }

    /// How to turn it on: as it was, or as Windows sets it up.
    fn start(&self, name: &str) -> StartType {
        let usual = || {
            let c = CANDIDATES.iter().find(|c| c.name == name);
            c.map_or(StartType::Manual, |c| c.usual)
        };
        self.0.get(name).copied().unwrap_or_else(usual)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Antivirus, firewall, SmartScreen, sign-in, updates and what they stand on.
    const NEVER: [&str; 27] = [
        "WinDefend",
        "WdNisSvc",
        "Sense",
        "SecurityHealthService",
        "wscsvc",
        "mpssvc",
        "BFE",
        "webthreatdefsvc",
        "webthreatdefusersvc",
        "SgrmBroker",
        "MDCoreSvc",
        "wuauserv",
        "UsoSvc",
        "WaaSMedicSvc",
        "BITS",
        "CryptSvc",
        "TrustedInstaller",
        "AppIDSvc",
        "EventLog",
        "SamSs",
        "VaultSvc",
        "KeyIso",
        "WbioSrvc",
        "NgcSvc",
        "NgcCtnrSvc",
        "RpcSs",
        "wlidsvc",
    ];

    #[test]
    fn what_keeps_the_pc_safe_is_not_offered() {
        for (i, c) in CANDIDATES.iter().enumerate() {
            assert!(!NEVER.iter().any(|n| n.eq_ignore_ascii_case(c.name)));
            assert!(CANDIDATES[..i].iter().all(|o| o.name != c.name));
            assert!(c.about.len() < 110, "{} is too long to show", c.name);
            assert_ne!(c.usual, StartType::Disabled);
        }
        // Nothing but a candidate is touched, whatever the command line says.
        assert_eq!(command("WinDefend", "off"), 87);
        assert_eq!(command("WSearch", "anything"), 87);
    }

    #[test]
    fn remembers_how_they_started() {
        let b = Before::parse("SysMain = automatic\nFax = manual\nX = ?\n");
        assert_eq!(b.start("SysMain"), StartType::Automatic);
        assert_eq!(b.start("Fax"), StartType::Manual);
        assert_eq!(b.start("WSearch"), StartType::AutomaticDelayed);
        assert_eq!(Before::parse(&b.to_text()), b);
        for (s, w) in WORDS {
            assert_eq!(parse(word(s)), Some(s));
            assert_eq!(word(s), w);
        }
    }
}
