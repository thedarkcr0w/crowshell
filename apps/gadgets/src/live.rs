//! What the meters show of the PC. One timer (the host's) and one reading for all of them: who
//! wants something says so ([`Live::want`]) and is told ([`crate::gadget::Gadget::fresh`]) as
//! often as it asked. Only what a gadget that can be seen wants is read; nothing is while the
//! display is off, the PC is locked, or windows cover them all.
//!
//! The reading is done on a thread ([`crate::sources`]), as a driver may keep whoever asks
//! waiting.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crow_peripherals::Info;
use crow_win32::Win;

use crate::host::{self, Shared};
use crate::sources::Sources;

/// What can be wanted ([`Want::bits`]).
pub mod bits {
    pub const CPU: u32 = 1;
    /// Each logical processor's load.
    pub const CORES: u32 = 1 << 1;
    /// How fast the processor runs.
    pub const CLOCK: u32 = 1 << 2;
    pub const CPU_POWER: u32 = 1 << 3;
    pub const GPU: u32 = 1 << 4;
    pub const MEMORY: u32 = 1 << 5;
    /// What each drive reads and writes.
    pub const DISKS: u32 = 1 << 6;
    /// How full the drives are.
    pub const SPACE: u32 = 1 << 7;
    /// How warm the drives without moving parts are: the others are left to sleep.
    pub const DISK_HEAT: u32 = 1 << 8;
    pub const NETWORK: u32 = 1 << 9;
    /// What went through the network today, as Windows counts it.
    pub const TODAY: u32 = 1 << 10;
    /// The way to the router and back. Never further.
    pub const PING: u32 = 1 << 11;
    /// The processor's temperature, and what else the board says is warm.
    pub const HEAT: u32 = 1 << 12;
    /// The board's fans: takes the firmware longer.
    pub const FANS: u32 = 1 << 13;
    pub const PROGRAMS: u32 = 1 << 14;
    pub const PROGRAMS_GPU: u32 = 1 << 15;
    pub const PROGRAMS_DISK: u32 = 1 << 16;
    pub const BATTERIES: u32 = 1 << 17;
    /// What doesn't change: names and sizes.
    pub const PC: u32 = 1 << 18;

    /// What is the difference of two readings.
    pub const RATES: u32 =
        CPU | CORES | CLOCK | CPU_POWER | GPU | DISKS | NETWORK | PROGRAMS | PROGRAMS_GPU;
}

/// The host's timer.
pub const TIMER: usize = 60;
/// While nobody sees any of them, it is looked this often whether that changed; mostly the
/// host is told before.
const COVERED_MS: u32 = 10_000;
/// How often it is looked whether windows cover them.
const LOOK: Duration = Duration::from_millis(3500);
/// The second reading, which the first rates need.
const FIRST_MS: u32 = 700;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Want {
    pub bits: u32,
    pub every_ms: u32,
}

/// The PC's memory, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    pub used: u64,
    pub total: u64,
    pub cached: u64,
    /// Promised to programs, and how much can be.
    pub committed: u64,
    pub limit: u64,
}

/// A graphics card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub name: String,
    /// Percent.
    pub load: Option<f32>,
    /// Its memory, in bytes.
    pub used: Option<u64>,
    pub total: u64,
    pub celsius: Option<f32>,
    pub rpm: Option<u32>,
    /// Percent of the power it is made for, and watts if that is known.
    pub power: Option<f32>,
    pub watts: Option<f32>,
    pub mhz: Option<f32>,
    pub memory_mhz: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    pub letter: char,
    /// What its owner calls it.
    pub label: String,
    /// Bytes per second.
    pub read: f64,
    pub written: f64,
    /// Percent of the time it has something to do.
    pub busy: f32,
    /// (free, all) bytes.
    pub space: Option<(u64, u64)>,
    pub celsius: Option<f32>,
}

/// A network adapter that is connected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    pub name: String,
    /// Bytes per second.
    pub down: f64,
    pub up: f64,
    /// Bytes since it connected.
    pub received: u64,
    pub sent: u64,
    /// Bits per second at most.
    pub speed: u64,
    pub ip: Option<String>,
}

/// A temperature. Its id lasts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heat {
    pub id: String,
    pub name: String,
    pub celsius: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub id: String,
    pub name: String,
    pub rpm: u32,
    /// How fast it is told to turn.
    pub percent: Option<u8>,
}

/// A program: all processes of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub name: Arc<str>,
    pub path: Arc<str>,
    /// Percent of all the processor can do.
    pub cpu: f32,
    pub memory: u64,
    pub gpu: f32,
    /// Bytes per second read and written, files and connections alike.
    pub disk: f64,
}

/// What is always so.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pc {
    pub name: String,
    pub windows: String,
    pub cpu: String,
    pub gpu: String,
    pub board: String,
}

/// A reading. What wasn't wanted, or isn't known, is empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    /// Percent.
    pub cpu: Option<f32>,
    pub cores: Vec<f32>,
    pub mhz: Option<f32>,
    pub cpu_watts: Option<f32>,
    pub memory: Option<Memory>,
    pub gpu: Option<Card>,
    pub disks: Vec<Disk>,
    pub nets: Vec<Net>,
    /// Bytes received and sent today.
    pub today: Option<(u64, u64)>,
    /// Milliseconds to the router and back; `Some(None)`: it doesn't answer.
    pub ping: Option<Option<f64>>,
    pub heat: Vec<Heat>,
    pub fans: Vec<Turn>,
    pub programs: Vec<Program>,
    /// `None` until they were asked.
    pub batteries: Option<Vec<Info>>,
    pub pc: Pc,
    /// Seconds since Windows started.
    pub uptime: u64,
}

/// The id of the processor's own temperature.
pub const CPU_HEAT: &str = "cpu";

impl Now {
    /// How warm the processor is.
    pub fn cpu_celsius(&self) -> Option<f32> {
        let cpu = self.heat.iter().find(|h| h.id == CPU_HEAT);
        cpu.map(|h| h.celsius)
    }
}

struct Wanting {
    win: Win,
    want: Want,
    /// When it was told last.
    told: Option<Instant>,
}

type Answer = Arc<Mutex<Option<(Now, bool)>>>;

#[derive(Default)]
pub struct Live {
    all: RefCell<BTreeMap<u32, Wanting>>,
    covered: RefCell<BTreeSet<u32>>,
    looked: Cell<Option<Instant>>,
    pub locked: Cell<bool>,
    worker: RefCell<Option<Sender<u32>>>,
    answer: Answer,
    /// Who the reading that is being made is for.
    asking: RefCell<Vec<u32>>,
    busy: Cell<bool>,
    /// What the timer is set to.
    interval: Cell<u32>,
    now: RefCell<Rc<Now>>,
}

impl Live {
    /// Gadget `id` wants to be told, from now on.
    pub fn want(&self, shared: &Shared, id: u32, win: Win, want: Want) {
        let w = Wanting {
            win,
            want,
            told: None,
        };
        self.all.borrow_mut().insert(id, w);
        self.look_again(shared);
    }

    pub fn forget(&self, id: u32) {
        self.all.borrow_mut().remove(&id);
        self.covered.borrow_mut().remove(&id);
        if self.all.borrow().is_empty() {
            // Its threads end with it; the timer at its next tick.
            *self.worker.borrow_mut() = None;
            self.busy.set(false);
        }
    }

    /// The last reading.
    pub fn now(&self) -> Rc<Now> {
        self.now.borrow().clone()
    }

    /// Whether they can be seen may have changed.
    pub fn look_again(&self, shared: &Shared) {
        self.looked.set(None);
        if let Some(h) = shared.host.get()
            && !self.all.borrow().is_empty()
        {
            h.post(host::LIVE_LOOK, 0, 0);
        }
    }

    fn arm(&self, host: Win, ms: u32) {
        if self.interval.replace(ms) != ms {
            host.set_loose_timer(TIMER, ms, ms / 8);
        }
    }

    fn stop(&self, host: Win) {
        if self.interval.replace(0) != 0 {
            host.kill_timer(TIMER);
        }
    }

    /// Notes which of them windows cover.
    fn look(&self, shared: &Shared, host: Win) {
        self.looked.set(Some(Instant::now()));
        let mut covered = BTreeSet::new();
        if !shared.hidden {
            let all = self.all.borrow();
            let bodies = shared.bodies.borrow();
            let places: Vec<_> = all
                .iter()
                .filter_map(|(id, w)| Some((*id, (w.win.hwnd(), *bodies.get(id)?))))
                .collect();
            let wins: Vec<_> = places.iter().map(|(_, w)| *w).collect();
            // A window of Aero-glass hides nothing.
            let glass = crow_render::glass::get().is_some();
            let hides = crow_win32::toplevel::covered_each(&wins, |h| {
                glass && h.class_name().starts_with("CrowShell.")
            });
            let hidden = places.iter().zip(hides).filter(|(_, c)| *c);
            covered.extend(hidden.map(|((id, _), _)| *id));
        }
        let before = self.covered.replace(covered);
        let covered = self.covered.borrow();
        if before != *covered {
            // The host listens for what may uncover them.
            let mut paused = shared.paused.borrow_mut();
            paused.retain(|id| !before.contains(id));
            paused.extend(covered.iter());
            drop(paused);
            host.post(host::PAUSED, 0, 0);
        }
    }

    /// The timer went off, or it is time to look again.
    pub fn tick(&self, shared: &Shared, host: Win) {
        let nobody = self.all.borrow().is_empty();
        if nobody || self.locked.get() || !shared.display_on.get() {
            return self.stop(host);
        }
        if self.looked.get().is_none_or(|t| t.elapsed() >= LOOK) {
            self.look(shared, host);
        }
        let covered = self.covered.borrow();
        let all = self.all.borrow();
        let seen = || all.iter().filter(|(id, _)| !covered.contains(id));
        let Some(every) = seen().map(|(_, w)| w.want.every_ms).min() else {
            self.looked.set(None);
            return self.arm(host, COVERED_MS);
        };
        self.arm(host, every);
        if self.busy.get() {
            return;
        }
        let (mut ids, mut bits) = (Vec::new(), 0);
        for (id, w) in seen() {
            let rest = Duration::from_millis(u64::from(w.want.every_ms - every / 2));
            if w.told.is_none_or(|t| t.elapsed() >= rest) {
                ids.push(*id);
                bits |= w.want.bits;
            }
        }
        if !ids.is_empty() {
            self.asking.replace(ids);
            self.ask(host, bits);
        }
    }

    fn ask(&self, host: Win, bits: u32) {
        let mut worker = self.worker.borrow_mut();
        if worker.is_none() {
            let (tx, rx) = channel::<u32>();
            let answer = self.answer.clone();
            let work = move || {
                let mut sources = Sources::default();
                for bits in rx {
                    let a = sources.read(bits);
                    if let Ok(mut slot) = answer.lock() {
                        *slot = Some(a);
                    }
                    host.post(host::LIVE, 0, 0);
                }
            };
            let spawned = std::thread::Builder::new().name("meters".into());
            match spawned.spawn(work) {
                Ok(_) => *worker = Some(tx),
                Err(e) => eprintln!("meters: {e}"),
            }
        }
        let sent = worker.as_ref().is_some_and(|w| w.send(bits).is_ok());
        self.busy.set(sent);
    }

    /// The reading is there.
    pub fn answered(&self, host: Win) {
        self.busy.set(false);
        let answer = self.answer.lock().ok().and_then(|mut a| a.take());
        let Some((now, whole)) = answer else { return };
        if !whole {
            // Only where rates start from: the next one soon.
            return self.arm(host, FIRST_MS);
        }
        *self.now.borrow_mut() = Rc::new(now);
        let mut all = self.all.borrow_mut();
        for id in self.asking.take() {
            if let Some(w) = all.get_mut(&id) {
                w.told = Some(Instant::now());
                w.win.post(crate::frame::FRESH, 0, 0);
            }
        }
    }
}
