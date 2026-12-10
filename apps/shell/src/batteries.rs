//! How full the batteries of mice, keyboards and headsets are: for the quick settings, which
//! ask when they open, for the dock, where the user wants them shown (`bar.rs`), and to say
//! once when one gets empty.
//!
//! Asking takes libraries and device handles that the dock has no use for otherwise, so it
//! starts itself as `crowshell --batteries`, which prints them and ends. Looking for an empty
//! one is a one-shot timer of some minutes; it waits while nobody is at the PC (a mouse at
//! rest is left asleep) and while something fills the screen.

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use crow_peripherals::batteries::{self, EMPTY, LOW, Warned};
use crow_peripherals::{Info, Kind};
use crow_win32::Win;
use crow_win32::msg::WM_APP;

use crate::App;

pub const HELPER: &str = "--batteries";
/// The dock's look for empty ones is done.
pub const LOOKED: u32 = WM_APP + 146;
pub const TIMER: usize = 25;

/// `CREATE_NO_WINDOW`: no console of its own (debug builds are console programs).
const NO_WINDOW: u32 = 0x0800_0000;
/// A device that doesn't answer keeps the helper no longer than this.
const PATIENCE: Duration = Duration::from_secs(8);

const FIRST_MS: u32 = 3 * 60_000;
/// The first time when they are shown on the dock.
const SHOWN_MS: u32 = 5_000;
const OFTEN_MS: u32 = 10 * 60_000;
/// Nothing here has a battery: it may be plugged in later.
const SELDOM_MS: u32 = 30 * 60_000;
/// Nobody is at the PC after so long without a key or a movement.
const AWAY: Duration = Duration::from_secs(3 * 60);

/// What the helper does.
pub fn helper() -> i32 {
    let _ = std::thread::Builder::new()
        .name("patience".into())
        .spawn(|| {
            std::thread::sleep(PATIENCE);
            crow_win32::process::exit_now(1);
        });
    let _com = crow_win32::com::init_mta();
    print!("{}", batteries::write(&batteries::read()));
    0
}

/// Asks on a thread of its own; nothing is said when it can't be asked.
pub fn ask(then: impl FnOnce(Vec<Info>) + Send + 'static) {
    let work = move || {
        let run = || {
            Command::new(std::env::current_exe()?)
                .arg(HELPER)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(NO_WINDOW)
                .output()
        };
        match run() {
            Ok(o) if o.status.success() => {
                then(batteries::parse(&String::from_utf8_lossy(&o.stdout)));
            }
            Ok(o) => eprintln!("batteries: not read ({})", o.status),
            Err(e) => eprintln!("batteries: {e}"),
        }
    };
    let spawned = std::thread::Builder::new()
        .name("batteries".into())
        .spawn(work);
    if let Err(e) = spawned {
        eprintln!("batteries: {e}");
    }
}

pub fn glyph(k: Kind) -> &'static str {
    match k {
        Kind::Mouse => "\u{E962}",
        Kind::Keyboard => "\u{E92E}",
        Kind::Headset => "\u{E95B}",
        Kind::Controller => "\u{E7FC}",
        Kind::Battery => "\u{E83F}",
        Kind::Other => "\u{E772}",
    }
}

/// A battery is (nearly) empty and isn't being charged: 2 and 1, else 0.
pub fn low(i: &Info) -> u8 {
    match i.battery {
        Some(b) if !b.charging && b.percent <= EMPTY => 2,
        Some(b) if !b.charging && b.percent <= LOW => 1,
        _ => 0,
    }
}

#[derive(Default)]
pub struct Watch {
    warned: Warned,
    found: std::sync::Arc<std::sync::Mutex<Option<Vec<Info>>>>,
}

impl App {
    /// The dock was made.
    pub(crate) fn watch_batteries(&mut self, win: Win) {
        if self.measure.is_none() {
            let shown = self.shows_batteries();
            win.set_timer(TIMER, if shown { SHOWN_MS } else { FIRST_MS });
        }
    }

    /// The timer went off.
    pub(crate) fn look_for_empty_batteries(&mut self, win: Win) {
        win.kill_timer(TIMER);
        win.set_timer(TIMER, OFTEN_MS);
        let away = crow_win32::input::idle().is_none_or(|t| t > AWAY);
        let wanted = self.settings.battery_banners || self.shows_batteries();
        if !wanted || away || !self.fullscreen.is_empty() {
            return;
        }
        self.dock.more.asked = Some(std::time::Instant::now());
        let found = self.batteries.found.clone();
        ask(move |all| {
            if let Ok(mut f) = found.lock() {
                *f = Some(all);
            }
            win.post(LOOKED, 0, 0);
        });
    }

    pub(crate) fn batteries_looked(&mut self, win: Win) {
        let found = self.batteries.found.lock().ok().and_then(|mut f| f.take());
        let Some(all) = found else { return };
        if all.is_empty() {
            win.kill_timer(TIMER);
            win.set_timer(TIMER, SELDOM_MS);
        }
        self.show_batteries(win, &all);
        if !self.settings.battery_banners {
            return;
        }
        if !self.fullscreen.is_empty() || self.settings.quiet_now() {
            return; // said at the next look
        }
        // This PC's own battery is in the dock's hands elsewhere.
        for i in self.batteries.warned.news(&all) {
            let Some(b) = i.battery else { continue };
            let about = if b.roughly { "about " } else { "" };
            self.device_banner(
                win,
                "Batteries",
                format!("{} is nearly empty", i.name),
                format!("Its battery has {about}{} % left", b.percent),
                Some("crowshell-settings.exe mouse".into()),
            );
        }
    }
}
