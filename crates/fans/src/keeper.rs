//! Keeping the fans as the settings say, one step after the other: what [`worker`](crate::worker)
//! does, without the process around it.

use std::collections::HashMap;

use crate::backend::{Backend, Wanted};
use crate::config::{Config, Plan};
use crate::curve::Ramp;
use crate::ledger::Ledger;
use crate::{Can, Now, Temp};

/// Steps a curve goes on without its temperature before the fan is given back.
const BLIND: u32 = 3;
/// Failures in a row before a fan is given back, and left alone until something changes.
const FAILS: u32 = 3;
/// Times someone else may take a fan over before they may have it.
const LOST: u32 = 5;
/// Degrees under its limit a part has to cool to before its heat is over.
const COOLED: f32 = 6.0;

pub const BLIND_TEXT: &str = "Its temperature can't be read: automatic until it can";
pub const MUTE_TEXT: &str = "It can't be read: automatic until it can";
pub const HOT_TEXT: &str = "Too hot: full speed until it cools down";
pub const LOST_TEXT: &str = "The board or another program keeps setting it: left alone";

/// What is known about one fan.
#[derive(Default)]
struct Slot {
    plan: Plan,
    /// The speed it was set to.
    set: Option<u8>,
    ramp: Ramp,
    blind: u32,
    fails: u32,
    lost: u32,
    /// Left alone: why.
    broken: Option<String>,
}

/// What came of a step.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    /// Fans that are set by us now.
    pub set: usize,
    /// What the user should know: a fan's id, and what is wrong.
    pub troubles: Vec<(String, String)>,
    /// Looking for fans and temperatures again may help.
    pub missing: bool,
    /// A fan with a plan can be set at all.
    pub busy: bool,
}

#[derive(Default)]
pub struct Keeper {
    slots: HashMap<String, Slot>,
    /// Temperatures past their limit.
    hot: Vec<String>,
}

impl Keeper {
    /// The PC slept, or other fans were found: everything is set again, and may work now.
    pub fn forget(&mut self) {
        self.slots.clear();
        self.hot.clear();
    }

    pub fn step(
        &mut self,
        config: &Config,
        backends: &mut [Box<dyn Backend>],
        ledger: &mut Ledger,
    ) -> Report {
        let mut report = Report::default();
        let mut temps: Vec<Temp> = Vec::new();
        let mut nows: Vec<Option<Vec<Now>>> = Vec::new();
        let wanted = wanted(config, backends);
        for b in backends.iter_mut() {
            match b.read_wanted(&wanted) {
                Ok(r) => {
                    temps.extend(r.temps);
                    nows.push(Some(r.fans));
                }
                Err(_) => {
                    report.missing = true;
                    nows.push(None);
                }
            }
        }
        self.feel(&temps);
        for (b, now) in backends.iter_mut().zip(&nows) {
            for i in 0..b.fans().len() {
                let now = now.as_ref().and_then(|n| n.get(i)).copied();
                self.step_fan(config, b.as_mut(), i, now, &temps, ledger, &mut report);
            }
        }
        report.set = ledger.ids().len();
        report
    }

    /// Notes which parts are too hot.
    fn feel(&mut self, temps: &[Temp]) {
        for t in temps {
            let (Some(v), Some(limit)) = (t.value, t.limit) else {
                continue;
            };
            let was = self.hot.contains(&t.id);
            if v >= limit && !was {
                self.hot.push(t.id.clone());
            } else if v < limit - COOLED {
                self.hot.retain(|h| *h != t.id);
            }
        }
        // One that can't be read any more has not said that it cooled down: it stays hot.
    }

    #[allow(clippy::too_many_arguments)]
    fn step_fan(
        &mut self,
        config: &Config,
        b: &mut dyn Backend,
        i: usize,
        now: Option<Now>,
        temps: &[Temp],
        ledger: &mut Ledger,
        report: &mut Report,
    ) {
        let fan = b.fans()[i].clone();
        let plan = config.plan(&fan.id);
        let slot = self.slots.entry(fan.id.clone()).or_default();
        if slot.plan != plan {
            // Another speed is no reason to jump, or to forget that it can't be set.
            let same = matches!((&slot.plan, &plan), (Plan::Curve(a), Plan::Curve(b)) if a.source == b.source);
            *slot = Slot {
                ramp: match same {
                    true => slot.ramp.clone(),
                    false => Ramp::default(),
                },
                set: slot.set,
                plan: plan.clone(),
                ..Slot::default()
            };
        }
        let mut trouble = |text: &str| report.troubles.push((fan.id.clone(), text.into()));
        let mut want = match (&fan.can, &plan) {
            (_, Plan::Automatic) => None,
            (Can::Admin | Can::No(_), _) => None,
            (Can::Yes, _) if slot.broken.is_some() => None,
            (Can::Yes, Plan::Fixed(p)) => {
                // Nor is a fan kept at a speed that nobody sees.
                slot.blind = if now.is_none() { slot.blind + 1 } else { 0 };
                if slot.blind >= BLIND {
                    trouble(MUTE_TEXT);
                }
                (slot.blind < BLIND).then_some(*p)
            }
            (Can::Yes, Plan::Curve(c)) => {
                let t = temps.iter().find(|t| t.id == c.source);
                match t.and_then(|t| t.value) {
                    Some(t) => {
                        slot.blind = 0;
                        Some(slot.ramp.next(c, t))
                    }
                    None => {
                        slot.blind += 1;
                        report.missing = true;
                        if slot.blind >= BLIND {
                            trouble(BLIND_TEXT);
                        }
                        slot.set.filter(|_| slot.blind < BLIND)
                    }
                }
            }
        };
        if let Some(why) = &slot.broken {
            trouble(why);
        }
        report.busy |= fan.can == Can::Yes && plan != Plan::Automatic;
        if want.is_some() && !self.hot.is_empty() {
            want = Some(100);
            trouble(HOT_TEXT);
        }
        let held = ledger.before(&fan.id).is_some();
        let Some(want) = want.map(|p| config.clamp(&fan, p)) else {
            if held {
                slot.set = None;
                slot.ramp = Ramp::default();
                match b.give_back(i) {
                    Ok(()) => ledger.strike(&fan.id),
                    Err(e) => trouble(&format!("It can't be given back yet: {e}")),
                }
            }
            return;
        };
        // Set by us, and not any more.
        let taken = slot.set.is_some() && now.is_some_and(|n| n.manual == Some(false));
        if taken {
            slot.lost += 1;
            if slot.lost >= LOST {
                slot.broken = Some(LOST_TEXT.into());
                return; // given back by the next step
            }
        }
        if slot.set == Some(want) && !taken {
            return;
        }
        let r = match held {
            true => Ok(()),
            false => b
                .before(i)
                .and_then(|before| ledger.note(&fan.id, &before).map_err(|e| e.to_string())),
        };
        match r.and_then(|()| b.set(i, want)) {
            Ok(()) => {
                slot.set = Some(want);
                slot.fails = 0;
            }
            Err(e) => {
                slot.fails += 1;
                report.missing = true;
                if slot.fails >= FAILS {
                    slot.broken = Some(format!("It can't be set: {e}"));
                }
            }
        }
    }
}

/// What has to be read for the fans that are kept.
fn wanted(config: &Config, backends: &[Box<dyn Backend>]) -> Wanted {
    let mut w = Wanted::default();
    for fan in backends.iter().flat_map(|b| b.fans()) {
        let plan = config.plan(&fan.id);
        if fan.can != Can::Yes || plan == Plan::Automatic {
            continue;
        }
        w.fans.push(fan.id.clone());
        if let Plan::Curve(c) = plan
            && !w.temp(&c.source)
        {
            w.temps.push(c.source);
        }
    }
    w
}

/// Has the fans of `ledger` adopted by `backends`: another process set them.
pub fn adopt(backends: &mut [Box<dyn Backend>], ledger: &Ledger) {
    for b in backends {
        for i in 0..b.fans().len() {
            if let Some(before) = ledger.before(&b.fans()[i].id) {
                b.adopt(i, before);
            }
        }
    }
}

/// Gives back the fans of `ledger` that are theirs.
pub fn give_back_of(backends: &mut [Box<dyn Backend>], ledger: &mut Ledger) {
    for b in backends {
        for i in 0..b.fans().len() {
            let id = b.fans()[i].id.clone();
            if ledger.before(&id).is_none() {
                continue;
            }
            // What does not work at once may the second time: another program had the chip.
            if b.give_back(i).or_else(|_| b.give_back(i)).is_ok() {
                ledger.strike(&id);
            }
        }
    }
}

/// Gives back every fan of `ledger`; whether none is left.
pub fn give_back(backends: &mut [Box<dyn Backend>], ledger: &mut Ledger) -> bool {
    give_back_of(backends, ledger);
    // LibreHardwareMonitor gives its fans back when it ends, and is not there.
    for id in ledger.ids() {
        if id.starts_with("lhm-") {
            ledger.strike(&id);
        }
    }
    ledger.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Result;
    use crate::curve::{Curve, Preset};
    use crate::{Fan, Reading};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct World {
        temp: Option<f32>,
        speeds: Vec<Option<u8>>,
        sets: usize,
        mute: bool,
        refuses: bool,
        overrules: bool,
    }

    struct Fake {
        fans: Vec<Fan>,
        world: Rc<RefCell<World>>,
    }

    impl Backend for Fake {
        fn fans(&self) -> &[Fan] {
            &self.fans
        }
        fn read(&mut self) -> Result<Reading> {
            let w = self.world.borrow();
            if w.mute {
                return Err("mute".into());
            }
            Ok(Reading {
                fans: w
                    .speeds
                    .iter()
                    .map(|s| Now {
                        rpm: None,
                        percent: *s,
                        manual: Some(s.is_some() && !w.overrules),
                    })
                    .collect(),
                temps: vec![Temp {
                    id: "cpu".into(),
                    name: "CPU".into(),
                    value: w.temp,
                    limit: Some(94.0),
                }],
            })
        }
        fn set(&mut self, i: usize, percent: u8) -> Result<()> {
            let mut w = self.world.borrow_mut();
            if w.refuses {
                return Err("no".into());
            }
            w.sets += 1;
            w.speeds[i] = Some(percent);
            Ok(())
        }
        fn give_back(&mut self, i: usize) -> Result<()> {
            self.world.borrow_mut().speeds[i] = None;
            Ok(())
        }
        fn before(&mut self, i: usize) -> Result<String> {
            Ok(format!("was {i}"))
        }
    }

    struct Bench {
        keeper: Keeper,
        config: Config,
        backends: Vec<Box<dyn Backend>>,
        ledger: Ledger,
        world: Rc<RefCell<World>>,
    }

    impl Bench {
        /// Fans a and b, which can be set, and c, which can't.
        fn new() -> Self {
            let world = Rc::new(RefCell::new(World {
                temp: Some(50.0),
                speeds: vec![None; 3],
                ..World::default()
            }));
            let fan = |id: &str, can| Fan {
                id: id.into(),
                name: id.into(),
                via: "",
                can,
                floor: 25,
                may_stop: false,
            };
            let fake = Fake {
                fans: vec![
                    fan("a", Can::Yes),
                    fan("b", Can::Yes),
                    fan("c", Can::No("no".into())),
                ],
                world: world.clone(),
            };
            Self {
                keeper: Keeper::default(),
                config: Config::parse("on = true"),
                backends: vec![Box::new(fake)],
                ledger: Ledger::in_memory(),
                world,
            }
        }

        fn step(&mut self) -> Report {
            self.keeper
                .step(&self.config, &mut self.backends, &mut self.ledger)
        }

        fn speeds(&self) -> Vec<Option<u8>> {
            self.world.borrow().speeds.clone()
        }

        fn curve(&mut self, fan: &str) {
            let c = Curve::new("cpu", Preset::Balanced);
            self.config.change(fan, |f| f.plan = Some(Plan::Curve(c)));
        }
    }

    #[test]
    fn automatic_fans_are_not_touched() {
        let mut b = Bench::new();
        for _ in 0..5 {
            assert_eq!(b.step(), Report::default());
        }
        assert_eq!(b.world.borrow().sets, 0);
        // Not even when it is hot.
        b.world.borrow_mut().temp = Some(99.0);
        assert_eq!(b.step(), Report::default());
        assert_eq!(b.speeds(), [None; 3]);
    }

    #[test]
    fn speeds_are_set_once_and_above_the_floor() {
        let mut b = Bench::new();
        b.config.all = Plan::Fixed(10);
        for _ in 0..5 {
            let r = b.step();
            assert_eq!((r.set, r.busy), (2, true));
        }
        assert_eq!(b.speeds(), [Some(25), Some(25), None]);
        assert_eq!(b.world.borrow().sets, 2);
        assert_eq!(b.ledger.before("a"), Some("was 0"));
        b.config.all = Plan::Automatic;
        assert_eq!(b.step().set, 0);
        assert_eq!(b.speeds(), [None; 3]);
        assert!(b.ledger.is_empty());
    }

    #[test]
    fn switching_off_gives_everything_back() {
        let mut b = Bench::new();
        b.config.all = Plan::Fixed(50);
        b.step();
        b.config.on = false;
        b.step();
        assert_eq!(b.speeds(), [None; 3]);
    }

    #[test]
    fn curves_follow_their_temperature() {
        let mut b = Bench::new();
        b.curve("a");
        b.step();
        assert_eq!(b.speeds(), [Some(40), None, None]);
        b.world.borrow_mut().temp = Some(65.0);
        b.step();
        b.step();
        assert_eq!(b.speeds()[0], Some(60));
    }

    #[test]
    fn without_its_temperature_a_fan_is_given_back() {
        let mut b = Bench::new();
        b.curve("a");
        b.step();
        b.world.borrow_mut().temp = None;
        b.step();
        let r = b.step();
        assert_eq!(b.speeds()[0], Some(40), "for a moment it goes on");
        assert!(r.missing && r.troubles.is_empty());
        let r = b.step();
        assert_eq!(b.speeds()[0], None);
        assert_eq!(r.troubles, [("a".to_string(), BLIND_TEXT.to_string())]);
        assert!(b.ledger.is_empty());
        // Back again.
        b.world.borrow_mut().temp = Some(50.0);
        assert!(b.step().troubles.is_empty());
        assert_eq!(b.speeds()[0], Some(40));
        // The same when nothing at all can be read, and for a fixed speed.
        b.config.change("b", |f| f.plan = Some(Plan::Fixed(50)));
        b.step();
        assert_eq!(b.speeds()[1], Some(50));
        b.world.borrow_mut().mute = true;
        (0..3).for_each(|_| drop(b.step()));
        assert_eq!(b.speeds(), [None; 3]);
    }

    #[test]
    fn a_curve_with_no_temperature_never_starts() {
        let mut b = Bench::new();
        b.curve("a");
        b.world.borrow_mut().temp = None;
        (0..5).for_each(|_| drop(b.step()));
        assert_eq!(b.world.borrow().sets, 0);
    }

    #[test]
    fn heat_means_full_speed() {
        let mut b = Bench::new();
        b.config.change("a", |f| f.plan = Some(Plan::Fixed(30)));
        b.step();
        b.world.borrow_mut().temp = Some(94.0);
        let r = b.step();
        assert_eq!(b.speeds(), [Some(100), None, None]);
        assert_eq!(r.troubles[0].1, HOT_TEXT);
        b.world.borrow_mut().temp = Some(90.0);
        b.step();
        assert_eq!(b.speeds()[0], Some(100), "not cool yet");
        b.world.borrow_mut().temp = Some(80.0);
        assert!(b.step().troubles.is_empty());
        assert_eq!(b.speeds()[0], Some(30));
    }

    #[test]
    fn fans_that_refuse_are_left_alone() {
        let mut b = Bench::new();
        b.config.change("a", |f| f.plan = Some(Plan::Fixed(50)));
        b.world.borrow_mut().refuses = true;
        (0..4).for_each(|_| drop(b.step()));
        let r = b.step();
        assert_eq!(r.troubles[0].1, "It can't be set: no");
        assert!(b.ledger.is_empty(), "given back");
        b.world.borrow_mut().refuses = false;
        b.step();
        assert_eq!(b.speeds()[0], None);
        // Until something else is wanted.
        b.config.change("a", |f| f.plan = Some(Plan::Fixed(60)));
        b.step();
        assert_eq!(b.speeds()[0], Some(60));
    }

    #[test]
    fn who_keeps_taking_a_fan_gets_it() {
        let mut b = Bench::new();
        b.config.change("a", |f| f.plan = Some(Plan::Fixed(50)));
        b.world.borrow_mut().overrules = true;
        (0..8).for_each(|_| drop(b.step()));
        let r = b.step();
        assert_eq!(r.troubles[0].1, LOST_TEXT);
        assert_eq!(b.speeds()[0], None);
        assert_eq!(b.world.borrow().sets, 5);
    }

    #[test]
    fn only_what_is_kept_has_to_be_read() {
        let mut b = Bench::new();
        assert_eq!(wanted(&b.config, &b.backends), Wanted::default());
        b.curve("a");
        // One that can't be set anyway.
        b.curve("c");
        let w = wanted(&b.config, &b.backends);
        assert_eq!((w.fans, w.temps), (vec!["a".into()], vec!["cpu".into()]));
    }

    #[test]
    fn somebody_elses_are_left_for_them() {
        let mut b = Bench::new();
        b.config.all = Plan::Fixed(50);
        b.step();
        b.ledger.note("lhm-x", "").unwrap();
        give_back_of(&mut b.backends, &mut b.ledger);
        assert_eq!(b.speeds(), [None; 3]);
        assert_eq!(b.ledger.ids(), ["lhm-x"], "not theirs");
    }

    /// This PC's fans and temperatures, read for real; what would be set is not passed on.
    struct Pretend {
        real: Box<dyn Backend>,
        everything: bool,
    }

    impl Backend for Pretend {
        fn fans(&self) -> &[Fan] {
            self.real.fans()
        }
        fn read(&mut self) -> Result<Reading> {
            let mut r = self.real.read()?;
            r.fans.iter_mut().for_each(|f| f.manual = Some(true));
            Ok(r)
        }
        fn read_wanted(&mut self, w: &Wanted) -> Result<Reading> {
            if self.everything {
                return self.read();
            }
            let mut r = self.real.read_wanted(w)?;
            r.fans.iter_mut().for_each(|f| f.manual = Some(true));
            Ok(r)
        }
        fn set(&mut self, _: usize, _: u8) -> Result<()> {
            Ok(())
        }
        fn give_back(&mut self, _: usize) -> Result<()> {
            Ok(())
        }
    }

    /// What keeping every fan of this PC costs, were they set. `CROWSHELL_STEPS`: how many.
    #[test]
    #[ignore = "reads this PC's hardware for minutes; sets nothing"]
    fn what_a_step_costs() {
        use std::time::{Duration, Instant};
        let _com = crow_win32::com::init_mta();
        let steps = std::env::var("CROWSHELL_STEPS");
        let steps: u32 = steps.ok().and_then(|s| s.parse().ok()).unwrap_or(30);
        // Processor time in ms: ours, WMI's, that of all services, and of the kernel's threads.
        let cpu = || {
            let mut t = [0.0f64; 4];
            for p in crow_win32::procs::snapshot().unwrap() {
                let Some(s) = crow_win32::procs::stats(p.pid) else {
                    continue;
                };
                let ms = s.cpu_time as f64 / 10_000.0;
                match p.exe.to_lowercase().as_str() {
                    _ if p.pid == std::process::id() => t[0] += ms,
                    "wmiprvse.exe" => t[1] += ms,
                    "svchost.exe" => t[2] += ms,
                    "system" => t[3] += ms,
                    _ => {}
                }
            }
            t
        };
        for (what, reads, everything) in [
            ("nothing", false, false),
            ("everything read", true, true),
            ("only what is wanted", true, false),
        ] {
            let found = crate::backend::find(false).backends.into_iter();
            let mut backends: Vec<Box<dyn Backend>> = found
                .map(|real| Box::new(Pretend { real, everything }) as Box<dyn Backend>)
                .collect();
            let mut config = Config::parse("on = true");
            for id in backends.iter().flat_map(|b| b.fans()).map(|f| &f.id) {
                let source = match id.starts_with("gpu") {
                    true => "gpu0-core",
                    false => "ite-8696-temp2",
                };
                let c = Curve::new(source, Preset::Balanced);
                config.change(id, |f| f.plan = Some(Plan::Curve(c)));
            }
            let mut keeper = Keeper::default();
            let mut ledger = Ledger::in_memory();
            let (start, was) = (Instant::now(), cpu());
            let mut times = Vec::new();
            let mut last = Report::default();
            for _ in 0..steps {
                let t = Instant::now();
                if reads {
                    last = keeper.step(&config, &mut backends, &mut ledger);
                }
                times.push(t.elapsed());
                std::thread::sleep(Duration::from_secs(2));
            }
            let secs = start.elapsed().as_secs_f64();
            let now = cpu();
            times.sort();
            let percent = |i: usize| (now[i] - was[i]) / secs / 10.0;
            eprintln!(
                "{what}: a step {:?} (at most {:?}); of one processor {:.2} % us, {:.2} % WMI, \
                 {:.2} % services, {:.2} % kernel; {last:?}",
                times[times.len() / 2],
                times.last().unwrap(),
                percent(0),
                percent(1),
                percent(2),
                percent(3),
            );
        }
    }

    #[test]
    fn another_process_gives_back() {
        let mut b = Bench::new();
        b.config.all = Plan::Fixed(50);
        b.step();
        b.ledger.note("lhm-x", "").unwrap();
        b.ledger.note("gone", "").unwrap();
        adopt(&mut b.backends, &b.ledger);
        assert!(!give_back(&mut b.backends, &mut b.ledger));
        assert_eq!(b.speeds(), [None; 3]);
        assert_eq!(b.ledger.ids(), ["gone"]);
    }
}
