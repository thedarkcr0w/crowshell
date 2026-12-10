//! The processes that keep the fans as the settings say.
//!
//! `crowshell-settings --fans` ([`run`]) is a watchdog: it starts `--fans-keep` ([`keep`]),
//! which does the work, and hears from it at every step. One per session. Both end when
//! everything is automatic; at sign-in the dock starts them only if something is not.
//!
//! What happens when:
//! - the settings change: the keeper reads them again, and gives back what is automatic now;
//! - the PC goes to sleep, or the user signs out: everything is given back first (a hidden
//!   window hears of it); after waking it is set again;
//! - the keeper crashes or hangs: the watchdog notices within [`SILENCE`], ends it, gives
//!   everything back and starts it again, three times at most. What hangs may be the board's
//!   firmware, which would hang the watchdog as well: it only has another process give the fans
//!   back (`--fans-back`, [`BACK`]), and ends that after [`GIVING`];
//! - the watchdog is killed: the keeper notices at its next step, gives everything back and
//!   ends;
//! - both are killed: the fans stay at the speed they had, until the dock's supervisor, which
//!   asks [`stranded`] every ten seconds, or the dock at its next start, starts [`run`]
//!   again. Without either, until the PC is started again or `crowshell-settings --fans-off`
//!   is run ([`off`]). A curve's fans can't follow the heat meanwhile; the hardware's own
//!   protection (clocks, then power off) is what is left, as with every program of its kind.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crow_win32::process::Only;
use crow_win32::signal::{Signal, wait_any};
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, msg};

use crate::backend;
use crate::config::Config;
use crate::keeper::{self, Keeper, Report};
use crate::ledger::Ledger;

/// The arguments of `crowshell-settings` that run this.
pub const ARGUMENT: &str = "--fans";
pub const KEEP: &str = "--fans-keep";
/// Gives every fan back, now.
pub const OFF: &str = "--fans-off";
/// Gives every fan back for the watchdog.
pub const BACK: &str = "--fans-back";
/// Prints the fans; only reads.
pub const LIST: &str = "--fans-list";

/// Held by the watchdog.
const ONE: &str = "Local\\CrowShell.Fans";
/// Raised when the settings file changed.
const CHANGED: &str = "Local\\CrowShell.Fans.Changed";
/// Raised when everything should be given back.
const QUIT: &str = "Local\\CrowShell.Fans.Quit";
/// Raised by the keeper at every step.
const BEAT: &str = "Local\\CrowShell.Fans.Beat";

const TICK: Duration = Duration::from_secs(2);
/// How often to look whether a fan can be set by now, when none can.
const IDLE: Duration = Duration::from_secs(60);
/// A keeper that says nothing for so long hangs. Looking for fans takes a few seconds.
const SILENCE: Duration = Duration::from_secs(20);
/// How long giving the fans back may take: looking for them, and a busy chip.
const GIVING: Duration = Duration::from_secs(30);
/// How often the watchdog looks whether the keeper still runs, when it hears nothing.
const LISTEN: Duration = Duration::from_secs(5);
/// How often fans and temperatures that are missing are looked for.
const AGAIN: Duration = Duration::from_secs(30);
/// After the PC woke up, until the drivers are back.
const SETTLE: Duration = Duration::from_secs(5);
/// How long Windows waits at most for us when it goes to sleep, or the user signs out.
const PARTING: Duration = Duration::from_millis(1800);
const CRASHES: usize = 3;

/// Something is to be kept: the worker should run.
pub fn wanted() -> bool {
    Config::load().wants()
}

/// The worker runs (also one with administrator rights, seen from a program without).
pub fn running() -> bool {
    Only::one(ONE, 0).is_none()
}

/// Fans are set, and there is no worker that looks after them.
pub fn stranded() -> bool {
    Ledger::any() && !running()
}

/// The worker should be started.
pub fn needed() -> bool {
    (wanted() || Ledger::any()) && !running()
}

/// Tells the worker that the saved settings changed; whether there is one.
pub fn tell() -> bool {
    Signal::raise_named(CHANGED) || running()
}

/// Has the worker give everything back and end, if there is one. The settings stay.
pub fn quit() {
    Signal::raise_named(QUIT);
}

/// Starts the worker. `program` is `crowshell-settings.exe`.
pub fn start(program: &str) -> crow_win32::Result<()> {
    crow_win32::shell::run(program, ARGUMENT)
}

/// What the worker has to say: a fan's id, and what is wrong with it.
pub fn troubles() -> Vec<(String, String)> {
    let text = troubles_file().and_then(|f| std::fs::read_to_string(f).ok());
    text.unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(id, t)| (id.trim().to_string(), t.trim().to_string()))
        .collect()
}

fn troubles_file() -> Option<PathBuf> {
    Some(crate::folder()?.join("fans-trouble"))
}

fn say(troubles: &[(String, String)]) {
    let Some(file) = troubles_file() else { return };
    if troubles.is_empty() {
        let _ = std::fs::remove_file(file);
        return;
    }
    let lines = troubles.iter().map(|(id, t)| format!("{id} = {t}\n"));
    let _ = crate::write(&file, &lines.collect::<String>());
}

/// Gives back what the note says is set, whoever set it; whether nothing is left. It may hang
/// when the hardware does: the watchdog has [`BACK`] do it.
pub fn give_back_all() -> bool {
    let mut ledger = Ledger::open();
    if ledger.is_empty() {
        return true;
    }
    let _com = crow_win32::com::init_mta();
    // Those of the graphics card before anything on the board is asked, which may hang.
    let mut graphics = backend::graphics();
    keeper::adopt(&mut graphics, &ledger);
    keeper::give_back_of(&mut graphics, &mut ledger);
    drop(graphics);
    if ledger.is_empty() {
        return true;
    }
    let mut found = backend::find(Config::load().board);
    keeper::adopt(&mut found.backends, &ledger);
    keeper::give_back(&mut found.backends, &mut ledger)
}

/// Has another process give everything back, and doesn't wait for it for ever.
fn have_given_back(program: &Path) -> bool {
    if Ledger::open().is_empty() {
        return true;
    }
    let child = Command::new(program).arg(BACK).spawn();
    child.is_ok_and(|mut child| done(&mut child, GIVING))
}

/// Waits until a process ends, or else ends it; whether it did what it should.
fn done(child: &mut Child, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                end(child);
                return false;
            }
        }
    }
}

/// `--fans-off`: gives everything back and ends the worker; whether it worked.
pub fn off() -> bool {
    quit();
    let one = Only::one(ONE, 8000);
    let ok = give_back_all();
    drop(one);
    ok
}

/// The watchdog. Returns when everything is automatic (or another one runs already).
pub fn run() -> crow_win32::Result<()> {
    let Some(_one) = Only::one(ONE, 8000) else {
        return Ok(());
    };
    let Ok(program) = std::env::current_exe() else {
        return Err(crow_win32::Error::empty());
    };
    // One that is ending got its moment above. Left by one that was killed:
    if !wanted() {
        have_given_back(&program);
        say(&[]);
        return Ok(());
    }
    let beat = Signal::named(BEAT)?;
    // Held here too, so that one raised while the keeper hangs is not forgotten with it.
    let quit = Signal::named(QUIT)?;
    let mut kept = Vec::new();
    for crash in 1..=CRASHES {
        let child = Command::new(&program).arg(KEEP).spawn();
        match child {
            Ok(mut child) => {
                if watch(&mut child, &beat) {
                    return Ok(());
                }
            }
            Err(e) => eprintln!("fans: {e}"),
        }
        kept.extend(Ledger::open().ids());
        let given = have_given_back(&program);
        eprintln!("fans: the keeper ended ({crash}); everything was given back: {given}");
        if !wanted() || wait_any(&[&quit], Some(Duration::ZERO)).is_some() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    // Every fan on its own, rather than nothing said at all.
    let text = "The fans' keeper keeps failing: automatic until the next sign-in";
    let config = Config::load();
    let mut fans = fans_there(config.board).unwrap_or(kept);
    fans.sort();
    fans.dedup();
    say(&fans
        .into_iter()
        .filter(|id| config.plan(id) != crate::Plan::Automatic)
        .map(|id| (id, text.to_string()))
        .collect::<Vec<_>>());
    Ok(())
}

/// The ids of all fans; `None` when looking for them hangs.
fn fans_there(with_board: bool) -> Option<Vec<String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    // Left behind when it hangs; the process ends soon after.
    let look = move || {
        let _com = crow_win32::com::init_mta();
        let all = backend::find(with_board).backends;
        let fans = all.iter().flat_map(|b| b.fans());
        let _ = tx.send(fans.map(|f| f.id.clone()).collect());
    };
    let named = std::thread::Builder::new().name("fans-there".into());
    named.spawn(look).ok()?;
    rx.recv_timeout(SILENCE).ok()
}

/// Waits until the keeper ends; whether it did so by itself, and properly.
fn watch(child: &mut Child, beat: &Signal) -> bool {
    let mut heard = Instant::now();
    loop {
        if wait_any(&[beat], Some(LISTEN)).is_some() {
            heard = Instant::now();
        }
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if heard.elapsed() < SILENCE => {}
            _ => {
                end(child);
                return false;
            }
        }
    }
}

/// Ends a process that hangs. One that can't end at once, because a driver has not let go of
/// it, is not waited for.
fn end(child: &mut Child) {
    let _ = child.kill();
    for _ in 0..20 {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// When the settings file was written.
fn stamp() -> Option<SystemTime> {
    std::fs::metadata(Config::path()?).ok()?.modified().ok()
}

/// `--fans-keep`: the keeper. Ends when everything is automatic.
pub fn keep() -> crow_win32::Result<()> {
    // Started by hand: the watchdog has to be there.
    if !running() {
        return Ok(());
    }
    let _com = crow_win32::com::init_mta();
    let beat = Signal::named(BEAT)?;
    let changed = Signal::named(CHANGED)?;
    let quit = Signal::named(QUIT)?;
    let parting = Parting::listen()?;
    let signals = [&changed, &quit, &parting.away, &parting.back, &parting.end];
    let mut config = Config::load();
    let mut stamped = stamp();
    let mut keeper = Keeper::default();
    let mut ledger = Ledger::open();
    let mut said: Option<Vec<(String, String)>> = None;
    loop {
        let mut backends = backend::find(Config::load().board).backends;
        keeper::adopt(&mut backends, &ledger);
        let looked = Instant::now();
        loop {
            beat.raise();
            if !running() {
                // The watchdog is gone.
                keeper::give_back(&mut backends, &mut ledger);
                say(&[]);
                return Ok(());
            }
            let Report {
                troubles,
                missing,
                busy,
                ..
            } = keeper.step(&config, &mut backends, &mut ledger);
            if said.as_ref() != Some(&troubles) {
                say(&troubles);
                said = Some(troubles);
            }
            let limit = if busy { TICK } else { IDLE };
            let woken = rest(&signals, limit, &beat);
            // A program without administrator rights can't raise events of ours.
            let written = stamp();
            let settings = written != stamped || woken == Some(0);
            match woken {
                Some(1) | Some(4) => {
                    keeper::give_back(&mut backends, &mut ledger);
                    say(&[]);
                    parting.done.raise();
                    return Ok(());
                }
                Some(2) => {
                    keeper::give_back(&mut backends, &mut ledger);
                    parting.done.raise();
                    // Asleep; should it not come to that, not for ever.
                    let over = rest(&signals[3..], Duration::from_secs(120), &beat);
                    if over == Some(1) || rest(&signals[1..2], SETTLE, &beat).is_some() {
                        return Ok(());
                    }
                    keeper.forget();
                    break;
                }
                _ => {}
            }
            if settings {
                stamped = written;
                config = Config::load();
                if !config.wants() {
                    keeper::give_back(&mut backends, &mut ledger);
                    say(&[]);
                    return Ok(());
                }
            }
            if (missing || !busy) && looked.elapsed() > AGAIN {
                break;
            }
        }
    }
}

/// Waits for a signal, saying meanwhile that all is well.
fn rest(signals: &[&Signal], limit: Duration, beat: &Signal) -> Option<usize> {
    let until = Instant::now() + limit;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match wait_any(signals, Some(left.min(LISTEN))) {
            None if left > LISTEN => beat.raise(),
            woken => return woken,
        }
    }
}

/// Hears that the PC goes to sleep or wakes up, or that the user signs out: a hidden window,
/// on a thread of its own.
struct Parting {
    away: Arc<Signal>,
    back: Arc<Signal>,
    end: Arc<Signal>,
    /// Raised by the keeper when it is ready for either.
    done: Arc<Signal>,
}

struct Ear(Arc<Signal>, Arc<Signal>, Arc<Signal>, Arc<Signal>);

// <https://learn.microsoft.com/en-us/windows/win32/power/wm-powerbroadcast>
const PBT_APMSUSPEND: usize = 4;
const PBT_APMRESUMEAUTOMATIC: usize = 18;

impl WindowHandler for Ear {
    fn on_message(&mut self, _: Win, m: Msg) -> Option<isize> {
        let Ear(away, back, end, done) = self;
        let tell = |of: &Signal| {
            wait_any(&[done], Some(Duration::ZERO)); // of the last time
            of.raise();
            wait_any(&[done], Some(PARTING));
        };
        match (m.id, m.wparam) {
            (msg::WM_POWERBROADCAST, PBT_APMSUSPEND) => {
                tell(away);
                Some(1)
            }
            (msg::WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC) => {
                back.raise();
                Some(1)
            }
            (msg::WM_ENDSESSION, w) if w != 0 => {
                tell(end);
                Some(0)
            }
            _ => None,
        }
    }
}

impl Parting {
    fn listen() -> crow_win32::Result<Self> {
        let new = || Signal::new().map(Arc::new);
        let p = Self {
            away: new()?,
            back: new()?,
            end: new()?,
            done: new()?,
        };
        let ear = Ear(
            p.away.clone(),
            p.back.clone(),
            p.end.clone(),
            p.done.clone(),
        );
        let _ = std::thread::Builder::new()
            .name("fans-parting".into())
            .spawn(move || {
                let made = WindowClass::register("CrowShell.Fans").and_then(|class| {
                    let options = WindowOptions {
                        title: "CrowShell fans".into(),
                        kind: Default::default(),
                        width_dips: 1.0,
                        height_dips: 1.0,
                        no_redirection_bitmap: false,
                    };
                    let window = Window::create(&class, &options, Box::new(ear))?;
                    msg::run_message_loop();
                    drop(window);
                    Ok(())
                });
                if let Err(e) = made {
                    eprintln!("fans: can't hear of sleep: {e}");
                }
            });
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(program: &str, args: &[&str]) -> Child {
        let root = std::env::var("SystemRoot").unwrap();
        Command::new(format!(r"{root}\System32\{program}"))
            .args(args)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn what_hangs_is_ended() {
        let start = Instant::now();
        let mut hangs = system("ping.exe", &["-n", "60", "127.0.0.1"]);
        assert!(!done(&mut hangs, Duration::from_millis(200)));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(hangs.try_wait().unwrap().is_some(), "gone");
        let long = Duration::from_secs(20);
        assert!(done(&mut system("cmd.exe", &["/c", "exit 0"]), long));
        assert!(!done(&mut system("cmd.exe", &["/c", "exit 3"]), long));
    }
}
