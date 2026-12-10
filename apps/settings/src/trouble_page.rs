//! Settings > Troubleshooting: what Windows' troubleshooters did (they are gone from Windows),
//! done ourselves. A check only looks, and says what it found; each fix is a button of its
//! own. What needs an administrator is done by this program run elevated (`job.rs`).
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/repair-a-windows-image>
//! - <https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/sfc>
//! - <https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/chkdsk>
//! - <https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/chkdsk-method-in-class-win32-logicaldisk>
//! - <https://learn.microsoft.com/en-us/troubleshoot/windows-client/networking/internet-explorer-edge-open-connect-corporate-public-network>

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crow_win32::adapters::{self, Adapter, Kind};
use crow_win32::hw::wmi::Wmi;
use crow_win32::services::{self, StartType, State};
use crow_win32::wmido::Arg;
use crow_win32::{
    Win, bluetooth, elevated, files, hw, printers, procs, shell, sound, startup, vpn,
};

use crate::backup::size_text;
use crate::job::{self, Teller};
use crate::page::{Armed, Group, Note, Reply, Row, Source, Tone, Worker, button};
use crate::*;

/// Case `c`'s "Check" (or "Stop"), and its `i`th finding's button: `FIX + 100 * c + i`.
const CHECK: usize = 1;
const MEMORY: usize = 80;
const FIX: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Case {
    Internet,
    Sound,
    Printing,
    Bluetooth,
    Update,
    Store,
    Search,
    Icons,
    Files,
    Disk,
    Slow,
}

impl Case {
    const ALL: [Case; 11] = [
        Case::Internet,
        Case::Sound,
        Case::Printing,
        Case::Bluetooth,
        Case::Update,
        Case::Store,
        Case::Search,
        Case::Icons,
        Case::Files,
        Case::Disk,
        Case::Slow,
    ];

    fn look(self) -> (char, &'static str, &'static str) {
        match self {
            Case::Internet => (
                '\u{E774}',
                "The internet doesn't work",
                "Finds where it stops: cable, router, addresses or website",
            ),
            Case::Sound => (
                '\u{E767}',
                "There is no sound",
                "Which device plays, whether it is muted, Windows' sound service",
            ),
            Case::Printing => (
                '\u{E749}',
                "Nothing is printed",
                "Windows' print service, the printers, and what is stuck",
            ),
            Case::Bluetooth => (
                '\u{E702}',
                "Bluetooth doesn't work",
                "The radio, and Windows' Bluetooth service",
            ),
            Case::Update => (
                '\u{E895}',
                "Windows doesn't update",
                "Its services, and what it has downloaded",
            ),
            Case::Store => (
                '\u{E719}',
                "Store apps don't install or start",
                "Their services, and what the Store keeps",
            ),
            Case::Search => (
                '\u{E721}',
                "Search finds too little",
                "Windows' index of files",
            ),
            Case::Icons => (
                '\u{E8B9}',
                "Icons or thumbnails are wrong",
                "Pictures Windows keeps, to draw them faster",
            ),
            Case::Files => (
                '\u{E90F}',
                "Windows' own files",
                "Looks for damaged ones. Takes a few minutes",
            ),
            Case::Disk => (
                '\u{EDA2}',
                "Drives",
                "Looks for errors in their file systems. Takes some minutes",
            ),
            Case::Slow => (
                '\u{E9D9}',
                "This PC is slow",
                "What uses the most now, what starts by itself, free space",
            ),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Fix {
    Go(usize),
    Renew,
    Forget,
    ResetNetwork,
    SignIn,
    Unmute(String),
    Louder(String),
    /// Restarts the services of a case, or turns them on.
    Services(&'static str, bool),
    ClearPrinting,
    RadioOn,
    ClearUpdates,
    ClearStore,
    ClearPictures,
    /// `sfc` and `DISM`.
    RepairFiles,
    RepairImage,
    /// Repairs a drive, at the next start if it is in use.
    RepairDisk(char),
    Tasks,
}

impl Fix {
    fn label(&self) -> &'static str {
        match self {
            Fix::Go(SEC_WIFI) => "Wi-Fi",
            Fix::Go(SEC_NETWORK) => "Network",
            Fix::Go(SEC_VPN) => "VPN & proxy",
            Fix::Go(SEC_SOUND) => "Sound",
            Fix::Go(SEC_PRINTERS) => "Printers",
            Fix::Go(SEC_BLUETOOTH) => "Bluetooth",
            Fix::Go(SEC_UPDATE) => "Windows Update",
            Fix::Go(SEC_STARTUP) => "Startup apps",
            Fix::Go(SEC_STORAGE) => "Storage",
            Fix::Go(_) => "Open",
            Fix::Renew => "Get new ones",
            Fix::Forget => "Forget addresses",
            Fix::ResetNetwork => "Reset networking",
            Fix::SignIn => "Sign in",
            Fix::Unmute(_) => "Unmute",
            Fix::Louder(_) => "Turn up",
            Fix::Services(_, false) => "Restart it",
            Fix::Services(_, true) => "Turn it on",
            Fix::ClearPrinting => "Clear the queue",
            Fix::RadioOn => "Turn on",
            Fix::ClearUpdates => "Clear downloads",
            Fix::ClearStore | Fix::ClearPictures => "Clear",
            Fix::RepairFiles => "Repair files",
            Fix::RepairImage => "Repair Windows",
            Fix::RepairDisk(_) => "Repair",
            Fix::Tasks => "Open Tasks",
        }
    }

    /// It takes a second click.
    fn serious(&self) -> bool {
        matches!(
            self,
            Fix::ResetNetwork | Fix::ClearPrinting | Fix::ClearUpdates | Fix::RepairDisk(_)
        )
    }
}

#[derive(Clone, Debug)]
struct Finding {
    tone: Tone,
    title: String,
    sub: String,
    fix: Vec<Fix>,
}

fn good(title: &str, sub: impl Into<String>) -> Finding {
    Finding {
        tone: Tone::Good,
        title: title.into(),
        sub: sub.into(),
        fix: Vec::new(),
    }
}

fn maybe(title: &str, sub: impl Into<String>, fix: &[Fix]) -> Finding {
    Finding {
        tone: Tone::Warning,
        title: title.into(),
        sub: sub.into(),
        fix: fix.to_vec(),
    }
}

fn bad(title: &str, sub: impl Into<String>, fix: &[Fix]) -> Finding {
    Finding {
        tone: Tone::Danger,
        ..maybe(title, sub, fix)
    }
}

/// What might help although nothing was found.
fn also(title: &str, sub: impl Into<String>, fix: &[Fix]) -> Finding {
    Finding {
        tone: Tone::Plain,
        ..maybe(title, sub, fix)
    }
}

enum Msg {
    /// It begins: what was found before is old.
    Begin,
    Doing(String),
    Found(Finding),
    Done(Note),
}

type Tell<'a> = &'a Reply<Msg>;

fn doing(r: Tell<'_>, what: &str) {
    r.send(Msg::Doing(what.into()));
}

fn found(r: Tell<'_>, f: Finding) {
    r.send(Msg::Found(f));
}

struct Open {
    worker: Worker<Msg>,
    doing: Option<String>,
    found: Vec<Finding>,
    stop: Arc<AtomicBool>,
}

pub struct TroublePage {
    cases: Vec<Open>,
    armed: Armed,
}

impl TroublePage {
    pub fn new(win: Option<Win>) -> Self {
        let open = || Open {
            worker: Worker::new(win),
            doing: None,
            found: Vec::new(),
            stop: Arc::default(),
        };
        let mut p = Self {
            cases: Case::ALL.iter().map(|_| open()).collect(),
            armed: Armed::default(),
        };
        // CROWSHELL_SNAPSHOT_TROUBLE=0,1: a snapshot with what these find.
        let shown = std::env::var("CROWSHELL_SNAPSHOT_TROUBLE").unwrap_or_default();
        if win.is_none() {
            for c in shown.split(',').filter_map(|c| c.parse::<usize>().ok()) {
                if let Some(&case) = Case::ALL.get(c) {
                    p.start(c, move |r, stop| {
                        check(case, r, stop);
                        r.send(Msg::Done(None));
                    });
                }
            }
        }
        p
    }

    /// Starts something of a case's, if nothing of it runs.
    fn start(&mut self, c: usize, f: impl FnOnce(Tell<'_>, &AtomicBool) + Send + 'static) {
        let o = &mut self.cases[c];
        if o.worker.busy() {
            return;
        }
        o.stop = Arc::default();
        o.doing = Some("Looking\u{2026}".into());
        let stop = o.stop.clone();
        o.worker.run(move |r| f(r, &stop));
    }

    /// As [`Self::start`], for what changes something: it is done to its end.
    fn repair(&mut self, c: usize, f: impl FnOnce(Tell<'_>, &AtomicBool) + Send + 'static) {
        let o = &mut self.cases[c];
        if o.worker.busy() {
            return;
        }
        o.stop = Arc::default();
        o.doing = Some("Repairing\u{2026}".into());
        let stop = o.stop.clone();
        o.worker.then(move |r| f(r, &stop));
    }

    fn fix(&mut self, c: usize, fix: Fix, win: Win) -> Note {
        match fix {
            Fix::Go(s) => crate::go(win, s),
            Fix::Tasks => return crate::open_ours("crowshell-tasks.exe"),
            Fix::SignIn => {
                let r = shell::open("http://www.msftconnecttest.com/redirect");
                return r
                    .err()
                    .map(|e| (format!("Can't open it: {}", e.message()), true));
            }
            fix => {
                let case = Case::ALL[c];
                self.repair(c, move |r, stop| {
                    let note = mend(&fix, r, stop);
                    let worked = note.as_ref().is_none_or(|n| !n.1);
                    // What was wrong may be right now. (Windows' files and drives take minutes.)
                    if worked && !matches!(case, Case::Files | Case::Disk | Case::Icons) {
                        r.send(Msg::Begin);
                        check(case, r, stop);
                    }
                    r.send(Msg::Done(note));
                });
            }
        }
        None
    }
}

impl Source for TroublePage {
    fn woke(&mut self) -> Note {
        let mut note = None;
        for o in &mut self.cases {
            for m in o.worker.take() {
                match m {
                    Msg::Begin => o.found.clear(),
                    Msg::Doing(t) => o.doing = Some(t),
                    Msg::Found(f) => o.found.push(f),
                    Msg::Done(n) => {
                        o.doing = None;
                        note = n.or(note);
                    }
                }
            }
        }
        note
    }

    fn busy(&self) -> bool {
        self.cases.iter().any(|o| o.worker.busy())
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut rows = Vec::new();
        for (c, (case, o)) in Case::ALL.into_iter().zip(&self.cases).enumerate() {
            let (glyph, title, sub) = case.look();
            let row = match &o.doing {
                Some(d) => Row::new(glyph, title, d.clone())
                    .tone(Tone::Warning)
                    .with(vec![button("Stop", CHECK + c)]),
                None if o.found.is_empty() => {
                    Row::new(glyph, title, sub).with(vec![button("Check", CHECK + c)])
                }
                None => Row::new(glyph, title, sub).with(vec![button("Check again", CHECK + c)]),
            };
            rows.push(row);
            let mut id = FIX + 100 * c;
            for f in &o.found {
                let glyph = match f.tone {
                    Tone::Good => '\u{E73E}',
                    Tone::Plain => '\u{E946}',
                    _ => '\u{E7BA}',
                };
                let mut buttons = Vec::new();
                for fix in &f.fix {
                    // Nothing is mended while something else runs.
                    if o.doing.is_none() {
                        buttons.push(match fix.serious() {
                            true => self.armed.button(fix.label(), id),
                            false => button(fix.label(), id),
                        });
                    }
                    id += 1;
                }
                // Set in from the one it is of.
                let sub = match f.sub.as_str() {
                    "" => String::new(),
                    t => format!("      {t}"),
                };
                rows.push(
                    Row::new(glyph, format!("     {}", f.title), sub)
                        .tone(f.tone)
                        .with(buttons),
                );
            }
        }
        rows.push(
            Row::new(
                '\u{EEA0}',
                "The PC crashes for no reason",
                "A test of its memory, before Windows starts",
            )
            .with(vec![button("Memory test", MEMORY)]),
        );
        let about = "A check only looks. What it finds can be mended with a click of its own.";
        vec![Group::new("", rows).about(about)]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            MEMORY => crate::go(win, SEC_RECOVERY),
            id if id >= FIX => {
                let (c, i) = ((id - FIX) / 100, (id - FIX) % 100);
                let mut all = self.cases.get(c)?.found.iter().flat_map(|f| &f.fix);
                let fix = all.nth(i).cloned()?;
                if !fix.serious() || self.armed.click(id, win) {
                    return self.fix(c, fix, win);
                }
            }
            id => {
                let c = id.checked_sub(CHECK)?;
                let o = self.cases.get_mut(c)?;
                if o.doing.is_some() {
                    o.stop.store(true, Ordering::Relaxed);
                    o.doing = Some("Stopping\u{2026}".into());
                    return None;
                }
                let case = Case::ALL[c];
                self.start(c, move |r, stop| {
                    r.send(Msg::Begin);
                    check(case, r, stop);
                    r.send(Msg::Done(None));
                });
            }
        }
        None
    }
}

// --- Checks: they only look -------------------------------------------------------------------

fn check(c: Case, r: Tell<'_>, stop: &AtomicBool) {
    match c {
        Case::Internet => internet(r, stop),
        Case::Sound => no_sound(r),
        Case::Printing => printing(r),
        Case::Bluetooth => bluetooth(r),
        Case::Update => updates(r),
        Case::Store => store(r),
        Case::Search => search(r),
        Case::Icons => pictures(r),
        Case::Files => windows_files(r, stop),
        Case::Disk => drives(r, stop),
        Case::Slow => slow(r, stop),
    }
}

/// What is wrong with a service, if something is. `runs`: it should be running.
fn service(name: &str, is: &str, runs: bool, group: &'static str) -> Option<Finding> {
    let all = services::list().unwrap_or_default();
    let Some(s) = all.iter().find(|s| s.name.eq_ignore_ascii_case(name)) else {
        return Some(bad(
            &format!("{is} is missing"),
            "It is not on this Windows",
            &[],
        ));
    };
    let start = services::config(name).ok().and_then(|c| c.start);
    if start == Some(StartType::Disabled) {
        return Some(bad(
            &format!("{is} is turned off"),
            "It may never start",
            &[Fix::Services(group, true)],
        ));
    }
    if runs && s.state != State::Running {
        return Some(bad(
            &format!("{is} is not running"),
            s.state.label(),
            &[Fix::Services(group, false)],
        ));
    }
    None
}

// --- Internet ---

const TEST_HOST: &str = "www.msftconnecttest.com";

/// Where Windows itself looks whether there is internet (NCSI).
fn web(addr: SocketAddr) -> Result<bool, String> {
    let limit = Duration::from_secs(5);
    let ask = || -> std::io::Result<String> {
        let mut s = TcpStream::connect_timeout(&addr, limit)?;
        s.set_read_timeout(Some(limit))?;
        s.set_write_timeout(Some(limit))?;
        let get = format!(
            "GET /connecttest.txt HTTP/1.1\r\nHost: {TEST_HOST}\r\nConnection: close\r\n\r\n"
        );
        s.write_all(get.as_bytes())?;
        let mut text = Vec::new();
        s.take(8192).read_to_end(&mut text)?;
        Ok(String::from_utf8_lossy(&text).into_owned())
    };
    ask().map(|t| is_the_test(&t)).map_err(|e| e.to_string())
}

/// What comes back is the test page itself, not a page to sign in on (pure; unit tested).
fn is_the_test(answer: &str) -> bool {
    let ok = answer.lines().next().is_some_and(|l| l.contains(" 200"));
    ok && answer.contains("Microsoft Connect Test")
}

/// The addresses of a website, if they come in time.
fn resolve(host: &'static str) -> Option<Vec<SocketAddr>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("settings-dns".into())
        .spawn(move || {
            let found: Option<Vec<_>> = (host, 80).to_socket_addrs().ok().map(Iterator::collect);
            let _ = tx.send(found);
        })
        .ok()?;
    rx.recv_timeout(Duration::from_secs(6)).ok()?
}

/// An address Windows gave itself because nobody else did.
fn made_up(a: &Adapter) -> bool {
    !a.ipv4.is_empty() && a.ipv4.iter().all(Ipv4Addr::is_link_local)
}

fn internet(r: Tell<'_>, stop: &AtomicBool) {
    let stopped = || stop.load(Ordering::Relaxed);
    doing(r, "Looking at the adapters\u{2026}");
    let all = adapters::list();
    let up: Vec<&Adapter> = all
        .iter()
        .filter(|a| a.up && !a.gateways.is_empty())
        .collect();
    let Some(a) = up.first() else {
        if let Some(a) = all.iter().find(|a| a.up && made_up(a)) {
            let sub = "The router gave it no address. Turning the router off and on may help";
            return found(
                r,
                bad(&format!("{} has no address", a.name), sub, &[Fix::Renew]),
            );
        }
        let wifi = all.iter().any(|a| a.kind == Kind::WiFi);
        let sub = match wifi {
            true => "Plug a cable in, or connect to a Wi-Fi network",
            false => "Plug a cable in. If one is, try another one, or another socket",
        };
        let fix: &[Fix] = match wifi {
            true => &[Fix::Go(SEC_WIFI)],
            false => &[],
        };
        return found(r, bad("No network is connected", sub, fix));
    };
    found(
        r,
        good(&format!("{} is connected", a.name), joined(&a.ipv4)),
    );
    doing(r, "Asking the router\u{2026}");
    let router = a.gateways.iter().find_map(|g| match g {
        IpAddr::V4(g) => Some(*g),
        IpAddr::V6(_) => None,
    });
    let answers = router.and_then(|g| (0..3).find_map(|_| hw::net::ping(g, 1000)));
    if stopped() {
        return;
    }
    doing(r, "Asking the internet\u{2026}");
    let outside = || {
        [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)]
            .into_iter()
            .any(|ip| {
                hw::net::ping(ip, 1500).is_some()
                    || TcpStream::connect_timeout(
                        &SocketAddr::from((ip, 443)),
                        Duration::from_secs(3),
                    )
                    .is_ok()
            })
    };
    let outside = outside();
    match (answers, router, outside) {
        (Some(ms), Some(g), _) => {
            found(r, good("The router answers", format!("{g}, in {ms:.0} ms")));
        }
        (None, Some(g), false) => found(
            r,
            bad(
                "The router doesn't answer",
                format!("{g}. Turn it off and on, or look whether it is this PC's cable"),
                &[Fix::Renew],
            ),
        ),
        // Some never answer, and work.
        _ => {}
    }
    if !outside {
        found(
            r,
            bad(
                "The internet doesn't answer",
                "The router is there but leads nowhere: its line, or the provider",
                &[Fix::ResetNetwork],
            ),
        );
    } else {
        found(r, good("The internet answers", ""));
    }
    if stopped() {
        return;
    }
    doing(r, "Asking for a website's address\u{2026}");
    let Some(addr) = resolve(TEST_HOST).and_then(|v| {
        let v4 = v.iter().find(|a| a.is_ipv4()).copied();
        v4.or_else(|| v.first().copied())
    }) else {
        let sub = "Who knows them (DNS) doesn't answer. Another one can be chosen";
        let fix = [Fix::Forget, Fix::Go(SEC_NETWORK)];
        return found(r, bad("Addresses of websites aren't found", sub, &fix));
    };
    found(r, good("Addresses of websites are found", ""));
    doing(r, "Opening a website\u{2026}");
    let proxy = vpn::proxy().is_ok_and(|p| p.on);
    match web(addr) {
        Ok(true) => found(r, good("Websites open", "")),
        Ok(false) => found(
            r,
            maybe(
                "This network wants you to sign in",
                "As in hotels and cafes: it shows a page of its own first",
                &[Fix::SignIn],
            ),
        ),
        Err(e) => found(
            r,
            bad(
                "Websites don't open",
                format!("{e}. A firewall, or a VPN, may be in the way"),
                &[Fix::Go(SEC_VPN), Fix::ResetNetwork],
            ),
        ),
    }
    if proxy {
        found(
            r,
            maybe(
                "A proxy is set",
                "Apps ask it for websites. Without it running, nothing opens",
                &[Fix::Go(SEC_VPN)],
            ),
        );
    }
    let sub = "When one site doesn't open though others do";
    found(r, also("Only one website?", sub, &[Fix::Forget]));
}

fn joined<T: ToString>(v: &[T]) -> String {
    v.iter().map(T::to_string).collect::<Vec<_>>().join(", ")
}

// --- Devices ---

fn no_sound(r: Tell<'_>) {
    let mut fine = true;
    for (name, is) in [
        ("Audiosrv", "Windows' sound service"),
        ("AudioEndpointBuilder", "The service that finds speakers"),
    ] {
        if let Some(f) = service(name, is, true, "sound") {
            fine = false;
            found(r, f);
        }
    }
    let list = sound::devices().unwrap_or_default();
    let out: Vec<_> = list.iter().filter(|d| d.output).collect();
    let Some(d) = out.iter().find(|d| d.default).or(out.first()) else {
        let sub = "Nothing to play with is plugged in, or it is turned off in Manage, Devices";
        return found(
            r,
            bad("No speakers or headphones", sub, &[Fix::Go(SEC_SOUND)]),
        );
    };
    found(
        r,
        also(
            &format!("It plays on {}", d.name),
            "If you expect it elsewhere, choose that one",
            &[Fix::Go(SEC_SOUND)],
        ),
    );
    match d.volume {
        Some((_, true)) => {
            fine = false;
            let fix = [Fix::Unmute(d.id.clone())];
            found(r, bad("It is muted", d.name.clone(), &fix));
        }
        Some((l, _)) if l < 0.05 => {
            fine = false;
            let fix = [Fix::Louder(d.id.clone())];
            found(r, bad("It is turned down", d.name.clone(), &fix));
        }
        Some((l, _)) => found(r, good("The volume is up", format!("{:.0}%", l * 100.0))),
        None => {}
    }
    let muted: Vec<String> = sound::sessions()
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.muted || s.level < 0.05)
        .map(|s| s.name)
        .collect();
    if !muted.is_empty() {
        let sub = muted.join(", ");
        found(r, maybe("Apps that are muted", sub, &[Fix::Go(SEC_SOUND)]));
    }
    if fine {
        let sub = "Stops for a moment what plays. Helps when all seems right";
        let fix = [Fix::Services("sound", false)];
        found(r, also("Windows' sound service runs", sub, &fix));
    }
}

fn printing(r: Tell<'_>) {
    if let Some(f) = service("Spooler", "Windows' print service", true, "print") {
        return found(r, f);
    }
    found(r, good("Windows' print service runs", ""));
    match printers::list() {
        Err(e) => found(
            r,
            bad(
                "The printers can't be read",
                e.message(),
                &[Fix::Services("print", false)],
            ),
        ),
        Ok(v) if v.is_empty() => {
            let sub = "Add one first";
            found(r, bad("There is no printer", sub, &[Fix::Go(SEC_PRINTERS)]));
        }
        Ok(v) => {
            let printer = v.iter().find(|p| p.default);
            match printer {
                Some(p) => found(
                    r,
                    also(
                        &format!("It prints on {}", p.name),
                        "If you expect another one, choose that",
                        &[Fix::Go(SEC_PRINTERS)],
                    ),
                ),
                None => found(
                    r,
                    maybe(
                        "No printer is the usual one",
                        "Choose one",
                        &[Fix::Go(SEC_PRINTERS)],
                    ),
                ),
            }
            for p in &v {
                if let Some(t) = p.trouble {
                    found(r, bad(&p.name, t, &[Fix::Go(SEC_PRINTERS)]));
                }
            }
            let jobs: u32 = v.iter().map(|p| p.jobs).sum();
            if jobs > 0 {
                let sub = "Clearing deletes what waits to be printed, on all printers";
                let title = match jobs {
                    1 => "One document waits".to_string(),
                    n => format!("{n} documents wait"),
                };
                found(r, maybe(&title, sub, &[Fix::ClearPrinting]));
            } else {
                found(r, good("Nothing is stuck", ""));
            }
        }
    }
}

fn bluetooth(r: Tell<'_>) {
    match bluetooth::radio_on() {
        Ok(None) => {
            let sub =
                "This PC has none, or it is turned off in the firmware, or in Manage, Devices";
            return found(r, bad("No Bluetooth radio", sub, &[]));
        }
        Ok(Some(false)) => found(r, bad("Bluetooth is off", "", &[Fix::RadioOn])),
        Ok(Some(true)) => found(r, good("Bluetooth is on", "")),
        Err(e) => found(r, maybe("Windows doesn't say", e.message(), &[])),
    }
    match service("bthserv", "Windows' Bluetooth service", true, "bluetooth") {
        Some(f) => found(r, f),
        None => {
            let sub = "Helps when a device doesn't connect any more";
            let fix = [Fix::Services("bluetooth", false), Fix::Go(SEC_BLUETOOTH)];
            found(r, also("Windows' Bluetooth service runs", sub, &fix));
        }
    }
}

// --- Windows ---

fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
}

fn downloads() -> PathBuf {
    root().join("SoftwareDistribution").join("Download")
}

fn updates(r: Tell<'_>) {
    let mut fine = true;
    for (name, is) in [
        ("wuauserv", "Windows Update"),
        ("BITS", "The service that downloads"),
        ("CryptSvc", "The service that checks signatures"),
    ] {
        if let Some(f) = service(name, is, name == "CryptSvc", "update") {
            fine = false;
            found(r, f);
        }
    }
    if fine {
        found(r, good("Its services may run", ""));
    }
    if let Some((free, _)) = files::free_space(&root().to_string_lossy()) {
        match free {
            f if f < 10 << 30 => found(
                r,
                bad(
                    "There is little room",
                    format!("{} free; updates need some 10 GB", size_text(f)),
                    &[Fix::Go(SEC_STORAGE)],
                ),
            ),
            f => found(r, good("There is room", format!("{} free", size_text(f)))),
        }
    }
    let size = crate::backup::folder_size(&downloads());
    let sub = format!(
        "{}. Clearing them has Windows download again what it needs",
        size_text(size)
    );
    found(
        r,
        also(
            "What it downloaded",
            sub,
            &[Fix::ClearUpdates, Fix::Go(SEC_UPDATE)],
        ),
    );
}

fn store_cache() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let dir = local
        .join("Packages")
        .join("Microsoft.WindowsStore_8wekyb3d8bbwe")
        .join("LocalCache");
    dir.is_dir().then_some(dir)
}

fn store(r: Tell<'_>) {
    let mut fine = true;
    for (name, is) in [
        ("AppXSvc", "The service for Store apps"),
        ("ClipSVC", "The service for their licences"),
        ("InstallService", "The service that installs them"),
    ] {
        if let Some(f) = service(name, is, false, "store") {
            fine = false;
            found(r, f);
        }
    }
    if fine {
        found(r, good("Their services may run", ""));
    }
    match store_cache() {
        Some(d) => {
            let size = crate::backup::folder_size(&d);
            let sub = format!("{}. The Store gets it again", size_text(size));
            found(r, also("What the Store keeps", sub, &[Fix::ClearStore]));
        }
        None => found(r, maybe("The Store is not on this PC", "", &[])),
    }
}

fn search(r: Tell<'_>) {
    match service("WSearch", "Windows' search service", true, "search") {
        Some(mut f) => {
            f.tone = Tone::Warning; // many do without it
            f.sub = "CrowShell's own search works without it, by name only".into();
            found(r, f);
        }
        None => {
            let sub = "It goes on where it was. Helps when new files aren't found";
            let fix = [Fix::Services("search", false)];
            found(r, also("Windows' search service runs", sub, &fix));
        }
    }
}

/// The files Windows keeps icons and thumbnails in.
fn picture_files() -> Vec<PathBuf> {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return Vec::new();
    };
    let dir = local.join(r"Microsoft\Windows\Explorer");
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| is_picture_file(&e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    v.extend(Some(local.join("IconCache.db")).filter(|f| f.is_file()));
    v
}

fn is_picture_file(name: &str) -> bool {
    let n = name.to_lowercase();
    (n.starts_with("thumbcache_") || n.starts_with("iconcache_")) && n.ends_with(".db")
}

fn pictures(r: Tell<'_>) {
    let v = picture_files();
    let size: u64 = v
        .iter()
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum();
    let sub = format!(
        "{}. Windows draws them again when they are needed",
        size_text(size)
    );
    let fix = [Fix::ClearPictures];
    found(r, also("Icons and thumbnails it keeps", sub, &fix));
}

/// Runs a job that prints percentages: the last line it said without one.
fn long(
    r: Tell<'_>,
    stop: &AtomicBool,
    what: &str,
    args: &[&str],
    words: &str,
) -> Result<String, crow_win32::Error> {
    doing(r, words);
    let mut said = String::new();
    job::run(what, args, stop, |l| match job::percent(l) {
        Some(p) => doing(r, &format!("{words} {p:.0}%")),
        None if l.trim().len() > 20 => said = l.trim().to_string(),
        None => {}
    })?;
    Ok(said)
}

fn windows_files(r: Tell<'_>, stop: &AtomicBool) {
    let fix = [Fix::RepairFiles, Fix::RepairImage];
    match long(
        r,
        stop,
        "files-look",
        &[],
        "Looking at Windows' files\u{2026}",
    ) {
        Ok(t) => {
            let sub = match t.is_empty() {
                true => "Windows says nothing about it".into(),
                false => t,
            };
            found(r, also("Windows says", sub, &fix));
        }
        Err(e) if elevated::cancelled(&e) => {}
        Err(e) => found(r, maybe("They couldn't be checked", e.message(), &fix)),
    }
}

fn drives(r: Tell<'_>, stop: &AtomicBool) {
    let letters: Vec<char> = files::drives()
        .into_iter()
        .filter(|d| files::is_on_fixed_drive(&d.root) && d.total.is_some())
        .filter_map(|d| d.root.chars().next())
        .collect();
    for d in letters {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let words = format!("Looking at drive {d}:\u{2026}");
        let r2 = long(r, stop, "disk-look", &[&d.to_string()], &words);
        let name = format!("Drive {d}:");
        match r2 {
            Ok(_) => found(r, good(&name, "No errors")),
            Err(e) if elevated::cancelled(&e) => return,
            // "Incorrect function", as the job says of errors that were found.
            Err(e) if e.code().0 as u32 & 0xFFFF == ERRORS => {
                let sub = "It has errors, or not all of it could be read. Repairing a drive \
                           in use waits for the next start";
                found(r, bad(&name, sub, &[Fix::RepairDisk(d)]));
            }
            Err(e) => found(
                r,
                maybe(
                    &name,
                    format!("It couldn't be checked: {}", e.message()),
                    &[Fix::RepairDisk(d)],
                ),
            ),
        }
    }
}

/// What the drive job ends with when there are errors: ERROR_DISK_CORRUPT.
const ERRORS: u32 = 1393;

fn slow(r: Tell<'_>, stop: &AtomicBool) {
    doing(r, "Watching what runs\u{2026}");
    let look = || -> Vec<(u32, String, procs::Stats)> {
        let all = procs::snapshot().unwrap_or_default();
        all.into_iter()
            .filter_map(|e| Some((e.pid, e.exe.clone(), procs::stats(e.pid)?)))
            .collect()
    };
    let (before, all_before) = (look(), procs::system_times());
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(300));
        if stop.load(Ordering::Relaxed) {
            return;
        }
    }
    let (after, all_after) = (look(), procs::system_times());
    if let (Some((i0, b0)), Some((i1, b1))) = (all_before, all_after) {
        let total = ((i1 + b1).saturating_sub(i0 + b0)).max(1) as f64;
        let busy = b1.saturating_sub(b0) as f64 / total * 100.0;
        let mut top: Vec<(f64, &str)> = after
            .iter()
            .filter_map(|(pid, name, s)| {
                let b = before.iter().find(|b| b.0 == *pid && b.1 == *name)?;
                let used = s.cpu_time.saturating_sub(b.2.cpu_time) as f64;
                Some((used / total * 100.0, name.as_str()))
            })
            .collect();
        top.sort_by(|a, b| b.0.total_cmp(&a.0));
        let most: Vec<String> = top
            .iter()
            .take(3)
            .filter(|t| t.0 >= 1.0)
            .map(|(p, n)| format!("{n} {p:.0}%"))
            .collect();
        let sub = match most.is_empty() {
            true => "No program uses much of it".to_string(),
            false => most.join(", "),
        };
        let title = format!("The processor is {busy:.0}% busy");
        found(
            r,
            match busy {
                b if b > 80.0 => bad(&title, sub, &[Fix::Tasks]),
                b if b > 40.0 => maybe(&title, sub, &[Fix::Tasks]),
                _ => good(&title, sub),
            },
        );
    }
    if let Some(m) = procs::memory() {
        let used = (m.total - m.available) as f64 / m.total.max(1) as f64 * 100.0;
        let most = after.iter().max_by_key(|a| a.2.private);
        let sub = match most {
            Some((_, n, s)) => format!("{n} has the most: {}", size_text(s.private)),
            None => String::new(),
        };
        let title = format!("Memory is {used:.0}% full");
        found(
            r,
            match used {
                u if u > 90.0 => bad(&title, sub, &[Fix::Tasks]),
                u if u > 75.0 => maybe(&title, sub, &[Fix::Tasks]),
                _ => good(&title, sub),
            },
        );
    }
    let root = root();
    if let Some((free, total)) = files::free_space(&root.to_string_lossy()) {
        let sub = format!("{} of {}", size_text(free), size_text(total));
        let little = free < 15 << 30 || free < total / 20;
        found(
            r,
            match little {
                true => bad(
                    "Windows' drive is nearly full",
                    sub,
                    &[Fix::Go(SEC_STORAGE)],
                ),
                false => good("There is room on Windows' drive", sub),
            },
        );
    }
    let n = startup::list().iter().filter(|e| e.enabled).count();
    let title = match n {
        1 => "One app starts by itself".to_string(),
        n => format!("{n} apps start by themselves"),
    };
    found(
        r,
        match n {
            0..=9 => good(&title, ""),
            _ => maybe(
                &title,
                "Fewer make signing in faster",
                &[Fix::Go(SEC_STARTUP)],
            ),
        },
    );
    let days = procs::uptime_ms() / 86_400_000;
    if days >= 14 {
        let sub = "Restarting gives back what programs forgot to";
        found(r, maybe(&format!("On for {days} days"), sub, &[]));
    }
}

// --- Fixes ------------------------------------------------------------------------------------

/// Deletes what is in a folder, as far as it isn't in use: how much is left.
fn empty(dir: &Path) -> usize {
    let mut left = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let link = e.file_type().is_ok_and(|t| t.is_symlink());
        let gone = match e.file_type().is_ok_and(|t| t.is_dir()) && !link {
            true => std::fs::remove_dir_all(&p), // doesn't follow links
            false => std::fs::remove_file(&p),
        };
        left += gone.is_err() as usize;
    }
    left
}

fn left_note(left: usize) -> Note {
    Some(match left {
        0 => ("They were cleared".into(), false),
        n => (format!("Cleared, except for {n} that are in use"), false),
    })
}

fn mend(fix: &Fix, r: Tell<'_>, stop: &AtomicBool) -> Note {
    let admin = |what: &str, args: &[&str], good: &str| {
        job::note(job::run(what, args, stop, |_| ()), good, "It didn't work")
    };
    let said = |e: crow_win32::Result<()>, good: &str| job::note(e, good, "It didn't work");
    let quiet = |exe: &str, args: &str| elevated::error_of(job::done(exe, args));
    match fix {
        Fix::Renew => {
            doing(r, "Asking the router\u{2026}");
            said(quiet("ipconfig.exe", "/renew"), "The addresses are new")
        }
        Fix::Forget => said(quiet("ipconfig.exe", "/flushdns"), "They were forgotten"),
        Fix::ResetNetwork => admin(
            "reset-network",
            &[],
            "Networking was reset. Restart the PC to finish",
        ),
        Fix::Unmute(id) => said(sound::set_mute(id, false), "It is not muted any more"),
        Fix::Louder(id) => said(sound::set_level(id, 0.3), "It is louder"),
        Fix::Services(group, _) => admin("services", &[group], "It runs"),
        Fix::ClearPrinting => admin("clear-printing", &[], "The queue is empty"),
        Fix::RadioOn => said(bluetooth::set_radio(true), "Bluetooth is on"),
        Fix::ClearUpdates => admin("clear-updates", &[], "They were cleared"),
        Fix::ClearStore => left_note(store_cache().map_or(0, |d| empty(&d))),
        Fix::ClearPictures => {
            let failed = |f: &PathBuf| std::fs::remove_file(f).is_err();
            left_note(picture_files().iter().filter(|f| failed(f)).count())
        }
        Fix::RepairFiles | Fix::RepairImage => {
            let (what, words) = match fix {
                Fix::RepairFiles => ("files-repair", "Repairing Windows' files\u{2026}"),
                _ => ("image-repair", "Repairing Windows\u{2026}"),
            };
            match long(r, stop, what, &[], words) {
                Ok(t) => {
                    r.send(Msg::Begin);
                    found(
                        r,
                        also("Windows says", t, &[Fix::RepairFiles, Fix::RepairImage]),
                    );
                    Some(("It is done".into(), false))
                }
                Err(e) => job::note(Err(e), "", "It didn't work"),
            }
        }
        Fix::RepairDisk(d) => admin(
            "disk-repair",
            &[&d.to_string()],
            "It is repaired, or will be when the PC restarts",
        ),
        Fix::Go(_) | Fix::Tasks | Fix::SignIn => None,
    }
}

// --- As an administrator ----------------------------------------------------------------------

/// The services of a group, in the order they start, and how they usually start.
fn group(name: &str) -> &'static [(&'static str, StartType)] {
    use StartType::*;
    match name {
        "sound" => &[("AudioEndpointBuilder", Automatic), ("Audiosrv", Automatic)],
        "print" => &[("Spooler", Automatic)],
        "bluetooth" => &[("bthserv", Manual)],
        "update" => &[
            ("CryptSvc", Automatic),
            ("BITS", Manual),
            ("wuauserv", Manual),
        ],
        "search" => &[("WSearch", AutomaticDelayed)],
        "store" => &[
            ("AppXSvc", Manual),
            ("ClipSVC", Manual),
            ("InstallService", Manual),
        ],
        _ => &[],
    }
}

/// Stops and starts them, those that were turned off too.
fn restart_services(list: &[(&str, StartType)]) -> u32 {
    let mut r = Ok(());
    for (name, usual) in list {
        let off = services::config(name).is_ok_and(|c| c.start == Some(StartType::Disabled));
        if off && let Err(e) = services::set_start(name, *usual) {
            r = Err(e);
        }
    }
    // Those that need them stop too.
    let needed = list.iter().rev().flat_map(|(n, _)| services::needed_by(n));
    let others: Vec<String> = needed.collect();
    for (name, _) in list.iter().rev() {
        let _ = services::stop(name); // some may not be stopped, and need not
    }
    for (name, _) in list {
        if let Err(e) = services::start(name) {
            r = Err(e);
        }
    }
    for o in others.iter().rev() {
        let _ = services::start(o);
    }
    elevated::code_of(&r)
}

/// Runs a tool and tells what it prints: the exit code, or that it was stopped.
fn tool(exe: &str, args: &str, t: &mut Teller) -> Result<u32, u32> {
    let r = job::tool(exe, args, |l| {
        if let Some(l) = l {
            t.tell(l);
        }
        !t.stopped()
    });
    match r {
        Ok(Some(code)) => Ok(code),
        Ok(None) => Err(job::STOPPED),
        Err(_) => Err(job::FAILED),
    }
}

fn letter(s: &str) -> Option<char> {
    let mut c = s.chars();
    match (c.next(), c.next()) {
        (Some(d), None) if d.is_ascii_alphabetic() => Some(d.to_ascii_uppercase()),
        _ => None,
    }
}

/// This page's part of [`job::command`].
pub fn job(what: &str, args: &[&str], t: &mut Teller) -> Option<u32> {
    Some(match (what, args) {
        ("reset-network", []) => {
            let first = job::done("netsh.exe", "winsock reset");
            // It complains about one value it may not change, and has worked.
            let _ = job::done("netsh.exe", "int ip reset");
            first
        }
        ("services", [name]) => match group(name) {
            [] => job::WRONG,
            list => restart_services(list),
        },
        ("clear-printing", []) => {
            let others = services::needed_by("Spooler");
            let stopped = services::stop("Spooler");
            if stopped.is_ok() {
                empty(&root().join(r"System32\spool\PRINTERS"));
            }
            // Also when it would not stop in time.
            let started = services::start("Spooler");
            for o in others.iter().rev() {
                let _ = services::start(o);
            }
            elevated::code_of(&stopped.and(started))
        }
        ("clear-updates", []) => {
            let stopped = services::stop("wuauserv").and_then(|()| services::stop("BITS"));
            if stopped.is_ok() {
                empty(&downloads());
            }
            // The others start by themselves when they are needed.
            let started = services::start("wuauserv");
            elevated::code_of(&stopped.and(started))
        }
        // `sfc` says in words how it went; its exit code is not documented.
        ("files-look", []) => tool("sfc.exe", "/verifyonly", t).map_or_else(|e| e, |_| 0),
        ("files-repair", []) => tool("sfc.exe", "/scannow", t).map_or_else(|e| e, |_| 0),
        ("image-repair", []) => {
            match tool("Dism.exe", "/Online /Cleanup-Image /RestoreHealth", t) {
                // 3010: it worked, and wants a restart.
                Ok(0 | 3010) => 0,
                Ok(_) => job::FAILED,
                Err(e) => e,
            }
        }
        ("disk-look", [d]) => match letter(d) {
            Some(d) => match tool("chkdsk.exe", &format!("{d}: /scan"), t) {
                // 1: found and mended. Others: not mended, or not all of it was checked.
                Ok(0 | 1) => 0,
                Ok(_) => ERRORS,
                Err(e) => e,
            },
            None => job::WRONG,
        },
        ("disk-repair", [d]) => match letter(d) {
            Some(d) => {
                let path = format!("Win32_LogicalDisk.DeviceID=\"{d}:\"");
                let args = [
                    ("FixErrors", Arg::Flag(true)),
                    ("VigorousIndexCheck", Arg::Flag(true)),
                    ("SkipFolderCycle", Arg::Flag(false)),
                    ("ForceDismount", Arg::Flag(false)),
                    ("RecoverBadSectors", Arg::Flag(false)),
                    ("OkToRunAtBootUp", Arg::Flag(true)),
                ];
                match Wmi::connect(r"root\cimv2").and_then(|w| w.run_method(&path, "Chkdsk", &args))
                {
                    // 1: at the next start.
                    Ok(Some(0 | 1)) => 0,
                    Ok(_) => job::FAILED,
                    Err(e) => elevated::code_of(&Err(e)),
                }
            }
            None => job::WRONG,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_test_page() {
        assert!(is_the_test(
            "HTTP/1.1 200 OK\r\nContent-Length: 22\r\n\r\nMicrosoft Connect Test"
        ));
        assert!(!is_the_test(
            "HTTP/1.1 302 Found\r\nLocation: http://hotel/"
        ));
        assert!(!is_the_test(
            "HTTP/1.1 200 OK\r\n\r\n<html>Welcome to our hotel"
        ));
        assert!(!is_the_test(""));
    }

    #[test]
    fn ids_lead_back() {
        assert!(CHECK + Case::ALL.len() <= MEMORY && MEMORY < FIX);
        for c in Case::ALL {
            let (_, title, sub) = c.look();
            assert!(!title.is_empty() && !sub.is_empty());
        }
    }

    #[test]
    fn deletes_only_pictures() {
        assert!(is_picture_file("thumbcache_256.db") && is_picture_file("IconCache_16.db"));
        for n in ["thumbcache_256.dbx", "ExplorerStartupLog.etl", "other.db"] {
            assert!(!is_picture_file(n));
        }
    }

    #[test]
    fn takes_only_what_it_knows() {
        let mut t = Teller::nowhere();
        assert_eq!(job("services", &["WinDefend"], &mut t), Some(job::WRONG));
        assert_eq!(job("disk-look", &["C: /f"], &mut t), Some(job::WRONG));
        assert_eq!(job("disk-repair", &[""], &mut t), Some(job::WRONG));
        assert_eq!(job("unknown", &[], &mut t), None);
        assert!(!group("sound").is_empty());
    }

    #[test]
    fn empties_a_folder() {
        let d = std::env::temp_dir().join(format!("crowshell-empty-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("sub").join("a"), "a").unwrap();
        std::fs::write(d.join("b"), "b").unwrap();
        assert_eq!(empty(&d), 0);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir(&d).unwrap();
        assert_eq!(empty(&d), 0); // not there
    }
}
