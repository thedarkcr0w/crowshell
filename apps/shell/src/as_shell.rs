//! `crowshell --shell`: what Windows starts in place of Explorer when the user chose so in
//! Settings ("Start CrowShell when I sign in: instantly", ADR-0006). It is the supervisor
//! ([`crate::supervise`]) with a way out: whatever goes wrong, Explorer is started, and it is
//! Explorer again at the next sign-in, too. That happens
//!
//! - in Windows' safe mode, and when a program of CrowShell's is missing,
//! - when Shift is held while Windows signs in,
//! - when no dock answers within [`DOCK_TIME`], or it crashed [`crate::MAX_CRASHES`] times
//!   within [`crate::CRASH_WINDOW`].

use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crow_win32::msg::{VK_SHIFT, WM_CLOSE};
use crow_win32::signal::{self, Signal};
use crow_win32::{Hwnd, computer, msg, session, shell, signin, taskbar};

/// How long the dock may take until it answers.
const DOCK_TIME: Duration = Duration::from_secs(20);
/// How long Windows' welcome may stay on until the dock and the desktop are there.
const SEEN_TIME: Duration = Duration::from_secs(3);
/// How long after Windows' welcome Shift is looked for, and how long it must be held.
const SHIFT_TIME: Duration = Duration::from_secs(5);
const SHIFT_HELD: Duration = Duration::from_millis(500);
/// How long Windows' welcome may take until then.
const WELCOME_TIME: Duration = Duration::from_secs(90);
const LOOK: Duration = Duration::from_millis(50);

/// The event raised when CrowShell's desktop is seen.
pub const DESKTOP_SHOWN: &str = "Local\\CrowShell.Desktop.Shown";

/// How the supervisor was started.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    /// By Explorer, or by the user.
    Beside,
    /// By the task at sign-in: Explorer is about to come.
    Early,
    /// In place of Explorer.
    Shell,
}

/// Explorer takes CrowShell's place.
static GIVEN_UP: AtomicBool = AtomicBool::new(false);

/// Whether Explorer takes CrowShell's place: the supervisor has nothing left to do.
pub fn given_up() -> bool {
    GIVEN_UP.load(Ordering::SeqCst)
}

/// Why CrowShell should not even try, as the shell.
pub fn refusal() -> Option<&'static str> {
    if computer::started() != computer::Start::Normal {
        return Some("Windows is in safe mode.");
    }
    let here = std::env::current_exe().ok()?;
    if !here.with_file_name("crowshell-files.exe").is_file() {
        return Some("A program of CrowShell's is missing.");
    }
    None
}

/// Somebody else is the shell of this session already (Windows starts its shell again when it
/// ends): nothing to do, and ending would be taken for a crash.
pub fn wait_for_the_end() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// A dock of CrowShell's is there already (Windows started its shell again): waits for it.
pub fn wait_for_dock() {
    let mut dock = None;
    while let Some(h) = Hwnd::find_by_class(crate::CLASS) {
        dock = h.process_id();
        std::thread::sleep(Duration::from_secs(2));
    }
    // One that the user quit starts Explorer before it ends, when its window is gone already.
    let since = Instant::now();
    while dock.is_some_and(|pid| crow_win32::process::image_path(pid).is_ok())
        && since.elapsed() < DOCK_TIME
    {
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// CrowShell's desktop, with its wallpaper: before the dock, because it is larger. It gives up
/// by itself when there is one.
pub fn start_desktop() -> Option<Child> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe().ok()?;
    std::process::Command::new(exe.with_file_name("crowshell-files.exe"))
        .arg("--desktop")
        .creation_flags(crate::ABOVE_NORMAL)
        .spawn()
        .inspect_err(|e| eprintln!("supervisor: no desktop: {e}"))
        .ok()
}

/// What to wait for before the rest of the sign-in goes on: made before the dock and the
/// desktop are started, which raise it.
pub struct Seen([Option<Signal>; 2]);

impl Seen {
    pub fn new(desktop: bool) -> Self {
        let named = |n| Signal::named(n).ok();
        Self([
            named(crate::SHOWN),
            desktop.then(|| named(DESKTOP_SHOWN)).flatten(),
        ])
    }

    /// Waits until everything is there to be seen, but not for long.
    pub fn wait(&self) {
        let until = Instant::now() + SEEN_TIME;
        for s in self.0.iter().flatten() {
            let left = until.saturating_duration_since(Instant::now());
            signal::wait_any(&[s], Some(left));
        }
    }
}

/// Tells Windows that the desktop is there, so that its welcome goes: what Explorer does then.
/// The event's name is a convention of Windows' that other shells rely on, too, and not
/// documented; where there is no such event nothing happens, and Windows' welcome goes by
/// itself after some seconds.
pub fn welcome_is_over() {
    Signal::raise_named("ShellDesktopSwitchEvent");
}

/// Looks after the start, on threads of its own: Shift, and whether the dock comes.
pub fn watch() {
    let shift = || {
        let start = Instant::now();
        let (mut seen, mut held) = (Duration::ZERO, Duration::ZERO);
        // Nobody hears a key while Windows' welcome is still on, which may take its time.
        while seen < SHIFT_TIME && start.elapsed() < WELCOME_TIME {
            std::thread::sleep(LOOK);
            if !session::on_screen() {
                continue;
            }
            seen += LOOK;
            held = if msg::key_held(VK_SHIFT) {
                held + LOOK
            } else {
                Duration::ZERO
            };
            if held >= SHIFT_HELD {
                return give_up("You held Shift while signing in.");
            }
        }
    };
    let dock = || {
        std::thread::sleep(DOCK_TIME);
        let ping = msg::register(crate::PING);
        // More than once: it may be starting again after a crash.
        let there = (0..5).any(|i| {
            std::thread::sleep(Duration::from_secs(if i == 0 { 0 } else { 2 }));
            let dock = Hwnd::find_by_class(crate::CLASS);
            dock.is_some_and(|h| h.ask(ping, 3000) == Some(crate::ALIVE))
        });
        if !there && taskbar::primary().is_none() {
            give_up("CrowShell's dock did not start.");
        }
    };
    for f in [Box::new(shift) as Box<dyn FnOnce() + Send>, Box::new(dock)] {
        if let Err(e) = std::thread::Builder::new().spawn(f) {
            eprintln!("supervisor: {e}");
        }
    }
}

/// Explorer in CrowShell's place, now and from now on; tells the user, and why.
pub fn give_up(why: &str) {
    // Windows ends the dock then, and starts no other: there is nothing wrong with it.
    if session::ending() {
        return eprintln!("supervisor: {why} But the user signs out");
    }
    if GIVEN_UP.swap(true, Ordering::SeqCst) {
        return;
    }
    eprintln!("supervisor: {why} Explorer takes over");
    if let Err(e) = signin::give_back() {
        eprintln!("supervisor: CrowShell stays the shell: {e}");
    }
    // What is left of CrowShell, whose windows would keep Explorer from being the shell.
    let classes = [crate::CLASS, "CrowShell.Desktop"];
    for h in classes.iter().filter_map(|c| Hwnd::find_by_class(c)) {
        h.post(WM_CLOSE, 0, 0);
    }
    let since = Instant::now();
    while crate::own_desktop() || Hwnd::find_by_class(crate::CLASS).is_some() {
        if since.elapsed() > Duration::from_secs(3) {
            // It doesn't listen.
            for h in classes.iter().filter_map(|c| Hwnd::find_by_class(c)) {
                if let Some(pid) = h.process_id() {
                    let _ = crow_win32::procs::terminate(pid);
                }
            }
            std::thread::sleep(Duration::from_millis(300));
            break;
        }
        std::thread::sleep(LOOK);
    }
    let _com = crow_win32::com::init_sta();
    if let Err(e) = shell::start_explorer() {
        eprintln!("supervisor: {e}");
        let dir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let _ = std::process::Command::new(format!(r"{dir}\explorer.exe")).spawn();
    }
    let since = Instant::now();
    while taskbar::primary().is_none() && since.elapsed() < DOCK_TIME {
        std::thread::sleep(Duration::from_millis(200));
    }
    crate::stock_taskbar::repair();
    shell::message(
        "CrowShell",
        &format!(
            "{why}\n\nWindows' own desktop is back, and stays the next time you sign in. \
             CrowShell's is in CrowShell Settings, Dock, when you want it again."
        ),
    );
}
