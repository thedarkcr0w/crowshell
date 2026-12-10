//! The lights of graphics cards: ASUS's, whose chip ([`super::ene`]) is reached through NVIDIA's
//! driver (`crow_win32::cardlights`: only cards that are known exactly, never a search).
//!
//! - A card is left alone until the user says yes to it ([`crate::Config::allow`]).
//! - The card is first spoken to when its lights are to show something, and only by the
//!   lighting process: finding it ([`find`]) says nothing to it.
//! - The chip is recognized before anything is set, each time.
//! - What doesn't work is tried twice, then left alone, and said ([`Status`]), until the user
//!   wants it tried again. A process that dies leaves the lights as they are.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crow_win32::cardlights::{self, CardId, CardLights};
use crow_win32::signal::Signal;
use crow_win32::sysinfo;

use super::ene::{Bus, Chip, MOST, Trouble};
use super::{Lights, Result};
use crate::config::Config;
use crate::{Info, Kind, Rgb};

/// Raised when a card's [`Status`] changed.
pub const CHANGED: &str = "Local\\CrowShell.Lighting.Cards";

/// The shortest time between two colors: at most twenty a second.
const PACE: Duration = Duration::from_millis(50);
/// Between two frames of a moving effect.
const FRAME: Duration = Duration::from_millis(60);
/// Before trying again what didn't work.
const AGAIN: Duration = Duration::from_secs(1);

/// Programs that set the same lights; two at once would talk over each other.
const RIVALS: [(&str, &str); 3] = [
    ("openrgb.exe", "OpenRGB"),
    ("lightingservice.exe", "ASUS's LightingService (Aura)"),
    ("signalrgb.exe", "SignalRGB"),
];

/// A card whose lights can be set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub ids: CardId,
    /// Names it in the settings file.
    pub id: String,
    pub name: String,
}

/// How it went with a card, from the lighting process to whoever shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// The chip, and how many lights it has.
    Works(String, usize),
    /// It isn't the chip it should be.
    Refused(String),
    /// It didn't work, twice.
    Failed(String),
}

impl Status {
    /// Why it is left alone.
    pub fn trouble(&self) -> Option<&str> {
        match self {
            Status::Works(..) => None,
            Status::Refused(why) | Status::Failed(why) => Some(why),
        }
    }

    fn to_text(&self) -> String {
        match self {
            Status::Works(chip, n) => format!("works, {n}, {chip}"),
            Status::Refused(why) => format!("refused, {why}"),
            Status::Failed(why) => format!("failed, {why}"),
        }
    }

    fn parse(s: &str) -> Option<Self> {
        let (what, rest) = s.split_once(',')?;
        let rest = rest.trim().to_string();
        match what.trim() {
            "works" => {
                let (n, chip) = rest.split_once(',')?;
                let n = n.trim().parse().ok().filter(|n| (1..=MOST).contains(n))?;
                Some(Status::Works(chip.trim().into(), n))
            }
            "refused" => Some(Status::Refused(rest)),
            "failed" => Some(Status::Failed(rest)),
            _ => None,
        }
    }
}

type Statuses = BTreeMap<String, Status>;

fn path() -> Option<PathBuf> {
    Some(Config::path()?.with_file_name("lighting-cards"))
}

fn parse(text: &str) -> Statuses {
    text.lines()
        .filter_map(|l| {
            let (id, s) = l.split_once('=')?;
            Some((id.trim().to_string(), Status::parse(s.trim())?))
        })
        .collect()
}

fn to_text(all: &Statuses) -> String {
    all.iter()
        .map(|(id, s)| format!("{id} = {}\n", s.to_text()))
        .collect()
}

/// How it went with the cards.
pub fn statuses() -> Statuses {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse(&t))
        .unwrap_or_default()
}

fn keep(change: impl FnOnce(&mut Statuses)) {
    let before = statuses();
    let mut all = before.clone();
    change(&mut all);
    let Some(p) = path().filter(|_| all != before) else {
        return;
    };
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, to_text(&all)).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
    Signal::raise_named(CHANGED);
}

/// The user wants a card tried again.
pub fn try_again(id: &str) {
    keep(|all| _ = all.remove(id));
}

/// The lighting process starts: what failed the last time may work now. A chip that was
/// refused stays the same chip.
pub fn start_over() {
    keep(|all| all.retain(|_, s| !matches!(s, Status::Failed(_))));
}

/// The graphics cards of this PC whose lights can be set. Asks DXGI only.
pub fn connected() -> Vec<Card> {
    let mut out: Vec<Card> = Vec::new();
    for g in sysinfo::gpus() {
        // One card shows up once per driver path.
        if let Some(c) = card(CardId::new(g.device, g.subsystem), &g.name)
            && !out.contains(&c)
        {
            out.push(c);
        }
    }
    out
}

/// Pure; unit tested.
fn card(ids: CardId, name: &str) -> Option<Card> {
    let series = cardlights::known(ids)?;
    let CardId {
        vendor,
        device,
        subvendor,
        subdevice,
    } = ids;
    Some(Card {
        ids,
        id: format!("gpu-{vendor:04x}-{device:04x}-{subvendor:04x}-{subdevice:04x}"),
        name: format!("ASUS {series} {}", name.trim_start_matches("NVIDIA ")),
    })
}

/// A program that runs and sets the same lights. `running` are lower case.
pub fn rival(running: &[String]) -> Option<&'static str> {
    RIVALS
        .iter()
        .find(|(exe, _)| running.iter().any(|r| r == exe))
        .map(|(_, name)| *name)
}

/// What is known of a card whose lights the user wants set.
fn info(card: &Card, status: Option<&Status>) -> Info {
    let lights = match status {
        Some(Status::Works(_, n)) => positions(*n),
        _ => Vec::new(),
    };
    Info {
        id: card.id.clone(),
        name: card.name.clone(),
        kind: Kind::Gpu,
        lights,
        via: "NVIDIA's driver (I2C)",
        note: "Nothing is saved in the card: after a restart CrowShell sets it again".into(),
        windows_too: false,
        consent: true,
    }
}

/// The first light is at the right end (as SignalRGB has it).
fn positions(n: usize) -> Vec<f32> {
    (0..n).map(|i| (n - 1 - i) as f32 / n as f32).collect()
}

/// The cards the user said yes to, which work as far as is known. Says nothing to them.
pub fn find(running: &[String]) -> Vec<Box<dyn Lights>> {
    let config = Config::load();
    if !config.any_allowed() || rival(running).is_some() {
        return Vec::new();
    }
    let statuses = statuses();
    connected()
        .into_iter()
        .filter(|c| config.allowed(&c.id))
        .filter(|c| !statuses.get(&c.id).is_some_and(|s| s.trouble().is_some()))
        .map(|c| {
            let ids = c.ids;
            Box::new(Driven {
                info: info(&c, statuses.get(&c.id)),
                open: Box::new(move || CardLights::open(ids)),
                tell: Box::new(move |s| keep(|all| _ = all.insert(c.id.clone(), s))),
                wait: std::thread::sleep,
                chip: None,
                stopped: None,
                last: None,
            }) as Box<dyn Lights>
        })
        .collect()
}

/// A card's lights as the lighting process drives them.
struct Driven<B> {
    info: Info,
    open: Box<dyn FnMut() -> Result<B>>,
    /// Says how it went.
    tell: Box<dyn FnMut(Status)>,
    wait: fn(Duration),
    chip: Option<Chip<B>>,
    /// Why nothing more is sent.
    stopped: Option<String>,
    last: Option<Instant>,
}

impl<B: Bus> Driven<B> {
    fn chip(&mut self) -> std::result::Result<&mut Chip<B>, Trouble> {
        if self.chip.is_none() {
            let bus = (self.open)().map_err(Trouble::Bus)?;
            let chip = Chip::recognize(bus)?;
            self.info.lights = positions(chip.lights());
            (self.tell)(Status::Works(chip.name().into(), chip.lights()));
            self.chip = Some(chip);
        }
        Ok(self.chip.as_mut().expect("just made"))
    }

    /// Does something with the chip; what doesn't work gets a second try, from the start.
    fn with(&mut self, act: impl Fn(&mut Chip<B>) -> Result<()>) -> Result<()> {
        if let Some(why) = &self.stopped {
            return Err(why.clone());
        }
        let once = |me: &mut Self| me.chip().and_then(|c| act(c).map_err(Trouble::Bus));
        let mut r = once(self);
        if let Err(Trouble::Bus(_)) = r {
            self.chip = None;
            (self.wait)(AGAIN);
            r = once(self);
        }
        r.map_err(|trouble| {
            self.chip = None;
            let why = trouble.to_string();
            (self.tell)(match trouble {
                Trouble::NotIt(why) => Status::Refused(why),
                Trouble::Bus(why) => Status::Failed(why),
            });
            self.stopped = Some(why.clone());
            why
        })
    }
}

impl<B: Bus> Lights for Driven<B> {
    fn info(&self) -> &Info {
        &self.info
    }

    fn info_mut(&mut self) -> &mut Info {
        &mut self.info
    }

    fn prepare(&mut self) -> Result<()> {
        self.with(|_| Ok(()))
    }

    fn show(&mut self, colors: &[Rgb]) -> Result<()> {
        if let Some(early) = self.last.and_then(|t| PACE.checked_sub(t.elapsed())) {
            (self.wait)(early);
        }
        self.last = Some(Instant::now());
        self.with(|chip| chip.show(colors))
    }

    fn release(&mut self) -> Result<()> {
        // A chip that was not spoken to is not ours to give back.
        match &mut self.chip {
            Some(chip) => chip.release(),
            None => Ok(()),
        }
    }

    fn frame(&self) -> Option<Duration> {
        Some(FRAME)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ene::fake::Fake;
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    const STRIX: CardId = CardId {
        vendor: 0x10DE,
        device: 0x2684,
        subvendor: 0x1043,
        subdevice: 0x889C,
    };

    thread_local! {
        static WAITED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }

    fn wait(d: Duration) {
        WAITED.set(WAITED.get() + d);
    }

    fn driven(f: &Fake) -> (Driven<Fake>, Rc<RefCell<Vec<Status>>>) {
        let said = Rc::new(RefCell::new(Vec::new()));
        let (bus, s) = (f.clone(), said.clone());
        let c = card(STRIX, "NVIDIA GeForce RTX 4090").unwrap();
        let d = Driven {
            info: info(&c, None),
            open: Box::new(move || Ok(bus.clone())),
            tell: Box::new(move |x| s.borrow_mut().push(x)),
            wait,
            chip: None,
            stopped: None,
            last: None,
        };
        (d, said)
    }

    #[test]
    fn this_pcs_card() {
        let c = card(STRIX, "NVIDIA GeForce RTX 4090").unwrap();
        assert_eq!(c.name, "ASUS ROG Strix GeForce RTX 4090");
        assert_eq!(c.id, "gpu-10de-2684-1043-889c");
        let msi = CardId {
            subvendor: 0x1462,
            ..STRIX
        };
        assert_eq!(card(msi, "NVIDIA GeForce RTX 4090"), None);
    }

    #[test]
    fn statuses_round_trip() {
        let mut all = Statuses::new();
        all.insert("a".into(), Status::Works("AUMA0-E6K5-0107".into(), 22));
        all.insert("b".into(), Status::Refused("no, not that one".into()));
        all.insert("c".into(), Status::Failed("it broke".into()));
        assert_eq!(parse(&to_text(&all)), all);
        assert!(parse("a = works, 99, x\nb = what\nc\n").is_empty());
    }

    #[test]
    fn nothing_is_said_until_it_is_shown_something() {
        let f = Fake::new("AUMA0-E6K5-0107", 22);
        let (mut d, said) = driven(&f);
        d.release().unwrap();
        assert_eq!((f.0.borrow().reads, f.0.borrow().writes.len()), (0, 0));
        assert!(d.info().lights.is_empty() && said.borrow().is_empty());
        d.prepare().unwrap();
        assert_eq!(d.info().lights.len(), 22);
        assert!(d.info().lights[0] > 0.9 && d.info().lights[21] == 0.0);
        assert_eq!(f.written(), []);
        assert_eq!(
            *said.borrow(),
            [Status::Works("AUMA0-E6K5-0107".into(), 22)]
        );
        d.show(&[Rgb(1, 2, 3); 22]).unwrap();
        assert_eq!(f.register(0x8100), Some(1));
    }

    #[test]
    fn a_strange_chip_is_refused_at_once() {
        let f = Fake::new("AUMA0-E6K5-4242", 22);
        let (mut d, said) = driven(&f);
        assert!(d.prepare().is_err());
        let reads = f.0.borrow().reads;
        // And not asked again.
        assert!(d.show(&[Rgb(1, 2, 3)]).is_err());
        assert_eq!(f.0.borrow().reads, reads);
        assert_eq!(f.written(), []);
        assert!(matches!(said.borrow().as_slice(), [Status::Refused(_)]));
    }

    #[test]
    fn what_fails_once_is_tried_again() {
        let f = Fake::new("AUMA0-E6K5-0107", 22);
        let (mut d, said) = driven(&f);
        let bus = f.clone();
        let mut first = true;
        d.open = Box::new(move || match std::mem::take(&mut first) {
            true => Err("not yet".into()),
            false => Ok(bus.clone()),
        });
        d.show(&[Rgb(1, 2, 3)]).unwrap();
        assert!(matches!(said.borrow().as_slice(), [Status::Works(..)]));
    }

    #[test]
    fn what_fails_twice_is_left_alone() {
        let f = Fake::new("AUMA0-E6K5-0107", 22);
        let (mut d, said) = driven(&f);
        d.show(&[Rgb(1, 2, 3)]).unwrap();
        f.0.borrow_mut().works_for = Some(0);
        assert_eq!(d.show(&[Rgb(4, 5, 6)]).unwrap_err(), "nothing answers");
        f.0.borrow_mut().works_for = None;
        let before = f.0.borrow().writes.len();
        assert!(d.show(&[Rgb(7, 8, 9)]).is_err());
        assert!(d.prepare().is_err() && d.release().is_ok());
        assert_eq!(f.0.borrow().writes.len(), before);
        let said = said.borrow();
        assert!(matches!(
            said.as_slice(),
            [Status::Works(..), Status::Failed(_)]
        ));
        assert_eq!(said[1].trouble(), Some("nothing answers"));
    }

    #[test]
    fn at_most_twenty_colors_a_second() {
        let f = Fake::new("AUMA0-E6K5-0107", 22);
        let (mut d, _) = driven(&f);
        WAITED.set(Duration::ZERO);
        for i in 0..5 {
            d.show(&[Rgb(i, 0, 0)]).unwrap();
        }
        assert!(WAITED.get() > 3 * PACE && WAITED.get() <= 4 * PACE);
        assert!(d.frame().unwrap() >= PACE);
    }

    #[test]
    fn programs_that_talk_over_it() {
        let run = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(rival(&run(&["explorer.exe", "goxlr-daemon.exe"])), None);
        assert!(rival(&run(&["lightingservice.exe"])).is_some());
        assert_eq!(rival(&run(&["x.exe", "openrgb.exe"])), Some("OpenRGB"));
    }
}
