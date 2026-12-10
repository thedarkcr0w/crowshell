//! The process that keeps the lights as the settings say: `crowshell-settings --lighting`,
//! which calls [`run`]. One per session; it ends by itself when lighting is turned off.
//!
//! - At sign-in, the dock starts it if [`wanted`].
//! - Settings saves [`Config`] and [`tell`]s the running worker, or [`start`]s one.
//!
//! It uses no processor time unless an effect moves that a device can't show by itself: then
//! it sends up to thirty frames a second. It applies everything again after the PC sleeps and
//! when a device is plugged in. A process of its own, so a driver or a program that hangs or
//! misbehaves never reaches the dock.

use std::time::{Duration, Instant};

use crow_win32::process::Only;
use crow_win32::signal::{DeviceWatch, KeyWatch, Signal, wait_any};

use crate::Rgb;
use crate::backend::{self, Lights};
use crate::config::Config;
use crate::effect::{Effect, Look};

/// The argument of `crowshell-settings` that runs the worker.
pub const ARGUMENT: &str = "--lighting";

const ONE: &str = "Local\\CrowShell.Lighting";
/// Raised when the settings file changed.
const CHANGED: &str = "Local\\CrowShell.Lighting.Changed";
/// Raised when devices should be looked for again.
const RESCAN: &str = "Local\\CrowShell.Lighting.Rescan";

/// Devices are looked for again this long after the start: the programs that control some of
/// them (OpenRGB, Synapse) start at sign-in too.
const LATER: [Duration; 2] = [Duration::from_secs(20), Duration::from_secs(90)];
/// How long devices get to settle after they were plugged in or the PC woke up.
const SETTLE: Duration = Duration::from_millis(1500);

/// Lighting is on: the worker should run.
pub fn wanted() -> bool {
    Config::load().on
}

/// Tells the worker that the saved settings changed; whether there is one.
pub fn tell() -> bool {
    Signal::raise_named(CHANGED)
}

/// Starts the worker. `program` is `crowshell-settings.exe`.
pub fn start(program: &str) -> crow_win32::Result<()> {
    crow_win32::shell::run(program, ARGUMENT)
}

/// Has the worker look for devices again, if it runs.
pub fn rescan() {
    Signal::raise_named(RESCAN);
}

/// The worker. Returns when lighting is turned off (or another worker runs already).
pub fn run() -> crow_win32::Result<()> {
    if !wanted() {
        return Ok(());
    }
    // One that is ending (lighting off, then on again) gets a moment.
    let Some(_one) = Only::one(ONE, 3000) else {
        return Ok(());
    };
    let changed = Signal::named(CHANGED)?;
    let rescan = Signal::named(RESCAN)?;
    let _watch = DeviceWatch::new(Signal::named(RESCAN)?);
    let accent_watch = KeyWatch::new(r"Software\Microsoft\Windows\DWM");
    let mut signals = vec![&changed, &rescan];
    signals.extend(accent_watch.as_ref().map(|w| &w.changed));

    backend::cards::start_over();
    let start = Instant::now();
    let mut later = LATER.iter().map(|d| start + *d).peekable();
    let mut config = Config::load();
    loop {
        let mut slots: Vec<Slot> = backend::find().into_iter().map(Slot::new).collect();
        'apply: loop {
            let accent = accent();
            let wake = loop {
                let now = Instant::now();
                let due = slots
                    .iter_mut()
                    .filter_map(|s| s.step(config.look(s.lights.info()), accent, now - start, now))
                    .chain(later.peek().copied())
                    .min();
                let limit = due.map(|d| d.saturating_duration_since(Instant::now()));
                match wait_any(&signals, limit) {
                    None if later.peek().is_some_and(|l| *l <= Instant::now()) => {
                        later.next();
                        break Wake::Rescan(Duration::ZERO);
                    }
                    None => continue,
                    Some(0) => break Wake::Changed,
                    Some(1) => break Wake::Rescan(SETTLE),
                    Some(_) => break Wake::Accent,
                }
            };
            match wake {
                Wake::Accent => {
                    if let Some(w) = &accent_watch {
                        w.arm();
                    }
                }
                Wake::Changed => {
                    config = Config::load();
                    if !config.on {
                        slots.iter_mut().for_each(Slot::let_go);
                        return Ok(());
                    }
                }
                Wake::Rescan(settle) => {
                    std::thread::sleep(settle);
                    wait_any(&[&rescan], Some(Duration::ZERO));
                    break 'apply;
                }
            }
        }
    }
}

enum Wake {
    Changed,
    Rescan(Duration),
    Accent,
}

fn accent() -> Rgb {
    crow_win32::personalize::theme()
        .accent
        .map_or(Look::default().color, |(r, g, b)| Rgb(r, g, b))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Not ours.
    Left,
    /// Shows something by itself, or a still color.
    Still(Look),
    /// Needs frames.
    Moving(Look),
    /// It failed; left alone until the next change.
    Failed(Look),
}

/// One device and what it shows now.
struct Slot {
    lights: Box<dyn Lights>,
    state: State,
    last: Vec<Rgb>,
    /// The next frame, and the next time it wants to hear from us.
    next: Instant,
    keep: Option<Instant>,
}

impl Slot {
    fn new(lights: Box<dyn Lights>) -> Self {
        Self {
            lights,
            state: State::Left,
            last: Vec::new(),
            next: Instant::now(),
            keep: None,
        }
    }

    /// Does what is due; when something is due next.
    fn step(
        &mut self,
        want: Option<Look>,
        accent: Rgb,
        t: Duration,
        now: Instant,
    ) -> Option<Instant> {
        let Some(look) = want.map(|l| l.resolved(accent)) else {
            self.let_go();
            return None;
        };
        let same = match self.state {
            State::Still(l) | State::Moving(l) | State::Failed(l) => l == look,
            State::Left => false,
        };
        if !same {
            self.last.clear();
            self.next = now;
            self.keep = self.lights.keep_every().map(|d| now + d);
            self.state = match self.begin(look) {
                Ok(s) => s,
                Err(e) => self.failed(look, &e),
            };
        }
        if let State::Moving(look) = self.state
            && self.next <= now
        {
            let frame = self.lights.frame().unwrap_or(Duration::from_secs(1));
            self.next = now + frame;
            if let Err(e) = self.frame(look, t.as_secs_f32()) {
                self.state = self.failed(look, &e);
            }
        }
        if let (Some(k), Some(every)) = (self.keep, self.lights.keep_every())
            && k <= now
        {
            self.keep = Some(now + every);
            if let Err(e) = self.lights.keep() {
                self.state = self.failed(look, &e);
            }
        }
        match self.state {
            State::Moving(_) => Some(self.keep.map_or(self.next, |k| k.min(self.next))),
            State::Still(_) => self.keep,
            State::Left | State::Failed(_) => None,
        }
    }

    fn failed(&self, look: Look, why: &str) -> State {
        eprintln!("{}: {why}", self.lights.info().name);
        State::Failed(look)
    }

    fn begin(&mut self, look: Look) -> backend::Result<State> {
        self.lights.prepare()?;
        if look.effect.moves() {
            if self.lights.run(look)? {
                return Ok(State::Still(look));
            }
            if self.lights.frame().is_some() {
                return Ok(State::Moving(look));
            }
        }
        let still = match look.effect {
            Effect::Breathing | Effect::Wave => Effect::Solid,
            e => e,
        };
        let shown = Look {
            effect: still,
            ..look
        };
        let colors = shown.colors_at(0.0, &self.lights.info().lights);
        self.lights.show(&colors)?;
        Ok(State::Still(look))
    }

    fn frame(&mut self, look: Look, t: f32) -> backend::Result<()> {
        let colors = look.colors_at(t, &self.lights.info().lights);
        if colors != self.last {
            self.lights.show(&colors)?;
            self.last = colors;
        }
        Ok(())
    }

    /// Gives the lights back, if they are ours.
    fn let_go(&mut self) {
        if self.state != State::Left {
            let _ = self.lights.release();
            self.state = State::Left;
        }
    }
}

/// A look as devices get it, with Windows' accent color filled in.
pub fn resolved(look: Look) -> Look {
    look.resolved(accent())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Info, Kind};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct Log {
        shown: Vec<Vec<Rgb>>,
        ran: usize,
        released: usize,
        kept: usize,
    }

    struct Fake {
        info: Info,
        log: Rc<RefCell<Log>>,
        runs: bool,
        frame: Option<Duration>,
        keep: Option<Duration>,
        broken: bool,
    }

    impl Lights for Fake {
        fn info(&self) -> &Info {
            &self.info
        }
        fn info_mut(&mut self) -> &mut Info {
            &mut self.info
        }
        fn run(&mut self, _: Look) -> backend::Result<bool> {
            self.log.borrow_mut().ran += self.runs as usize;
            Ok(self.runs)
        }
        fn show(&mut self, c: &[Rgb]) -> backend::Result<()> {
            self.log.borrow_mut().shown.push(c.to_vec());
            if self.broken {
                return Err("broken".into());
            }
            Ok(())
        }
        fn release(&mut self) -> backend::Result<()> {
            self.log.borrow_mut().released += 1;
            Ok(())
        }
        fn frame(&self) -> Option<Duration> {
            self.frame
        }
        fn keep_every(&self) -> Option<Duration> {
            self.keep
        }
        fn keep(&mut self) -> backend::Result<()> {
            self.log.borrow_mut().kept += 1;
            Ok(())
        }
    }

    fn slot(change: impl FnOnce(&mut Fake)) -> (Slot, Rc<RefCell<Log>>) {
        let log = Rc::new(RefCell::new(Log::default()));
        let mut f = Fake {
            info: Info {
                id: "fake".into(),
                name: "Fake".into(),
                kind: Kind::Other,
                lights: vec![0.0, 0.5],
                via: "",
                note: String::new(),
                windows_too: false,
                consent: false,
            },
            log: log.clone(),
            runs: false,
            frame: Some(Duration::from_millis(33)),
            keep: None,
            broken: false,
        };
        change(&mut f);
        (Slot::new(Box::new(f)), log)
    }

    fn look(effect: Effect) -> Option<Look> {
        Some(Look {
            effect,
            color: Rgb(100, 0, 0),
            ..Look::default()
        })
    }

    /// Steps `n` times, `ms` apart; the last time due.
    fn go(s: &mut Slot, want: Option<Look>, n: u64, ms: u64) -> Option<Duration> {
        let base = Instant::now();
        let mut due = None;
        for i in 0..n {
            let t = Duration::from_millis(i * ms);
            let d = s.step(want, Rgb(0, 0, 9), t, base + t);
            due = d.map(|d| d - (base + t));
        }
        due
    }

    #[test]
    fn still_looks_are_sent_once() {
        let (mut s, log) = slot(|_| ());
        assert_eq!(go(&mut s, look(Effect::Solid), 5, 33), None);
        assert_eq!(log.borrow().shown, [vec![Rgb(100, 0, 0); 2]]);
        assert_eq!(go(&mut s, look(Effect::Accent), 5, 33), None);
        assert_eq!(log.borrow().shown.len(), 2);
        assert_eq!(log.borrow().shown[1], [Rgb(0, 0, 9); 2]);
        go(&mut s, None, 3, 33);
        assert_eq!(log.borrow().released, 1);
    }

    #[test]
    fn moving_looks_are_sent_frame_by_frame() {
        let (mut s, log) = slot(|_| ());
        let due = go(&mut s, look(Effect::Rainbow), 5, 40);
        assert_eq!(due, Some(Duration::from_millis(33)));
        assert_eq!(log.borrow().shown.len(), 5);
        assert_eq!(log.borrow().shown[0][0], Rgb(255, 0, 0));
        assert_ne!(log.borrow().shown[1], log.borrow().shown[4]);
        // Not before its time.
        let (mut s, log) = slot(|_| ());
        go(&mut s, look(Effect::Rainbow), 5, 10);
        assert_eq!(log.borrow().shown.len(), 2);
    }

    #[test]
    fn devices_that_can_do_it_themselves_get_no_frames() {
        let (mut s, log) = slot(|f| f.runs = true);
        assert_eq!(go(&mut s, look(Effect::Cycle), 5, 40), None);
        assert_eq!((log.borrow().ran, log.borrow().shown.len()), (1, 0));
    }

    #[test]
    fn slow_devices_get_a_still_color() {
        let (mut s, log) = slot(|f| f.frame = None);
        assert_eq!(go(&mut s, look(Effect::Breathing), 5, 40), None);
        assert_eq!(log.borrow().shown, [vec![Rgb(100, 0, 0); 2]]);
    }

    #[test]
    fn broken_devices_are_left_alone() {
        let (mut s, log) = slot(|f| f.broken = true);
        assert_eq!(go(&mut s, look(Effect::Wave), 5, 40), None);
        assert_eq!(log.borrow().shown.len(), 1);
        // Until something else is wanted.
        go(&mut s, look(Effect::Solid), 2, 40);
        assert_eq!(log.borrow().shown.len(), 2);
    }

    #[test]
    fn sessions_are_kept() {
        let (mut s, log) = slot(|f| f.keep = Some(Duration::from_secs(5)));
        let due = go(&mut s, look(Effect::Solid), 12, 1000);
        assert_eq!(log.borrow().kept, 2);
        assert!(due.is_some_and(|d| d <= Duration::from_secs(5)));
    }

    #[test]
    fn untouched_devices_get_nothing() {
        let (mut s, log) = slot(|_| ());
        assert_eq!(go(&mut s, None, 3, 40), None);
        assert_eq!((log.borrow().shown.len(), log.borrow().released), (0, 0));
    }
}
