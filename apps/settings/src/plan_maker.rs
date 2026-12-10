//! The power plan maker's doings: which plans there are, what is changed in them and taken
//! back, plans that are made, and the rules by which the dock uses them. [`crate::plans_page`]
//! draws it, and clicks end here.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_config::{NightSchedule, Settings};
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::hw::{pdh, shared};
use crow_win32::power::{self, Plan};
use crow_win32::powerplan::{self, GUID, Item, Kind, Section, Value};
use crow_win32::{Hwnd, Win};

use crate::page::{
    self, Armed, Form, Group, Note, Reply, Row, Source, TextBox, Typed, Worker, button, choice,
    primary,
};
use crate::plan_model::{self as model, Change, Filter, Key, PRESETS, PROCESSOR, Power, key};
use crate::power_more::{typed_value, value_text};

// What can be clicked.
pub const TAB: usize = 1;
pub const UNDO: usize = 8;
pub const PLAN: usize = 10;
pub const USE: usize = 70;
pub const RENAME: usize = 71;
pub const DUPLICATE: usize = 72;
pub const EXPORT: usize = 73;
pub const RESET: usize = 74;
pub const PUT_BACK: usize = 75;
pub const DELETE: usize = 76;
pub const SAVE_NAME: usize = 77;
pub const CANCEL: usize = 78;
pub const NAME: usize = 79;
pub const ABOUT: usize = 80;
pub const FIND: usize = 90;
pub const CHANGED: usize = 91;
pub const HIDDEN: usize = 92;
pub const ONLY_DIFFERENT: usize = 93;
pub const GROUP_ALL: usize = 99;
pub const GROUP: usize = 100;
/// A step down, a step up and writing the value, plugged in and on battery.
pub const DOWN: usize = 150;
pub const UP: usize = 152;
pub const WRITE: usize = 154;
pub const USUAL: usize = 156;
pub const HIDE: usize = 157;
pub const COPY_ID: usize = 158;
/// Choice `c`, plugged in; 100 more on battery.
pub const PICK: usize = 200;
/// From plan `a` to plan `b` of those compared: `+ 3 * a + b`.
pub const COPY_ONE: usize = 500;
pub const COPY_GROUP: usize = 510;
pub const COMPARE: usize = 600;
const BASE: usize = 700;
const BASE_PLAN: usize = 750;
const ULTIMATE: usize = 710;
const IMPORT: usize = 711;
const MAKE: usize = 712;
const USE_IT: usize = 713;
const NEW_NAME: usize = 714;
const NEW_ABOUT: usize = 715;
/// A line that only says something.
const NOTHING: usize = 799;
const SWITCH: usize = 800;
const RULE: usize = 801;
const ADD_APP: usize = 810;
const HOURS: usize = 811;
const SET_HOURS: usize = 812;
const APP: usize = 820;
const CHOOSE: usize = 850;
/// Line `n` of the table, and its values.
pub const ROW: usize = 1000;
pub const CELL: usize = 4000;

/// How often the processor is looked at, while it is seen.
const TICK_MS: u32 = 2000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Settings,
    Compare,
    New,
    Auto,
}

impl Tab {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Settings, "Edit"),
        (Self::Compare, "Compare"),
        (Self::New, "New plan"),
        (Self::Auto, "Automatic"),
    ];
}

/// A line of the table.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Line {
    /// A group, by its place among them.
    Head(usize),
    /// A setting: its group's place, and its own in it.
    Item(usize, usize),
}

/// A value being set with the keyboard.
pub enum Edit {
    /// Written: plugged in or on battery (1). `fresh`: what is typed takes the place of what
    /// is there.
    Range {
        side: usize,
        text: TextBox,
        fresh: bool,
    },
    /// Chosen among several.
    Choice { side: usize, at: usize },
}

/// What a new plan begins with.
#[derive(Clone, Copy, PartialEq)]
enum Base {
    Preset(usize),
    Plan(GUID),
    Ultimate,
}

/// How the processor does.
#[derive(Clone, Copy, Default, Debug)]
pub struct Readout {
    /// MHz: all cores on average, and the fastest.
    pub clock: Option<f64>,
    pub fastest: Option<f64>,
    /// Percent of its base speed.
    pub speed: Option<f64>,
    /// Parked, of how many.
    pub parked: Option<(usize, usize)>,
    pub watts: Option<f64>,
}

struct Live {
    ask: Sender<()>,
    rx: Receiver<Readout>,
}

/// Reads the processor each time it is asked, on a thread that ends with [`Live::ask`].
fn live(win: Option<Win>) -> Live {
    let (ask, asked) = channel::<()>();
    let (reply, rx) = page::reply(win);
    let spawned = std::thread::Builder::new()
        .name("power-live".into())
        .spawn(move || watch(&asked, &reply));
    if let Err(e) = spawned {
        eprintln!("the processor is not looked at: {e}");
    }
    Live { ask, rx }
}

fn watch(asked: &Receiver<()>, reply: &Reply<Readout>) {
    let Some(q) = pdh::Query::open() else {
        return;
    };
    let info = |of: &str, what: &str| q.add(&format!(r"\Processor Information({of})\{what}"));
    let clock = info("*", "Actual Frequency");
    let speed = info("_Total", "% Processor Performance");
    let parked = info("*", "Parking Status");
    let power = q.add(r"\Energy Meter(*)\Power");
    q.collect();
    // "0,3": not the totals.
    let each = |c: Option<pdh::Counter>| -> Vec<f64> {
        let all = c.map(|c| q.array(c)).unwrap_or_default();
        let one = |n: &str| n.contains(',') && !n.contains("_Total");
        all.into_iter()
            .filter(|(n, _)| one(n))
            .map(|(_, v)| v)
            .collect()
    };
    while asked.recv().is_ok() {
        q.collect();
        let clocks = each(clock);
        let parks = each(parked);
        let meters = power.map(|c| q.array(c)).unwrap_or_default();
        let package = meters
            .iter()
            .find(|(n, _)| n.ends_with("Package0_PKG"))
            .map(|(_, mw)| mw / 1000.0);
        let told = || {
            let all = shared::read_all();
            let is = |r: &&shared::Reading| {
                r.unit == "W" && r.name.to_lowercase().contains("cpu package power")
            };
            all.iter().find(is).map(|r| r.value)
        };
        reply.send(Readout {
            clock: (!clocks.is_empty()).then(|| clocks.iter().sum::<f64>() / clocks.len() as f64),
            fastest: clocks.iter().copied().reduce(f64::max),
            speed: speed.and_then(|c| q.value(c)),
            parked: (!parks.is_empty())
                .then(|| (parks.iter().filter(|p| **p >= 1.0).count(), parks.len())),
            watts: package.filter(|w| *w > 0.0).or_else(told),
        });
    }
}

enum Found {
    Read(GUID, Vec<Section>, String),
    /// Values were written.
    Wrote,
    /// What was written didn't take: read it again.
    Again(GUID),
    /// The plans may be others now.
    Plans,
    /// A plan was made.
    Made(GUID),
    AppPicked(PathBuf),
    Done(Note),
}

type Job = Box<dyn FnOnce(&Reply<Found>) + Send>;

#[derive(Clone, Copy, PartialEq)]
pub enum Naming {
    Rename,
    Copy,
}

pub struct Maker {
    power: Arc<dyn Power>,
    win: Option<Win>,
    worker: Worker<Found>,
    jobs: VecDeque<Job>,
    pub plans: Vec<Plan>,
    read: HashMap<GUID, (Vec<Section>, String)>,
    /// Being read.
    reading: HashSet<GUID>,
    /// What is still to be written is shown already: what is read meanwhile is old.
    writes: usize,
    /// Kept as they were before they were changed.
    kept: HashSet<GUID>,
    /// The plan that is shown.
    pub plan: Option<GUID>,
    pub tab: Tab,
    /// This PC has a battery: both sides of a setting count.
    pub battery: bool,
    pub filter: Filter,
    pub find: TextBox,
    pub selected: Option<Key>,
    pub edit: Option<Edit>,
    /// What was warned of once.
    risk: Option<(Key, usize, u32)>,
    pub undo: Vec<Change>,
    /// The plan can be put back as it was.
    pub back: bool,
    pub naming: Option<Naming>,
    pub form: Form<2>,
    pub armed: Armed,
    /// The plans that are compared, at most three.
    pub compared: Vec<GUID>,
    pub only_different: bool,
    base: Base,
    use_it: bool,
    new: Form<2>,
    /// The rule whose plans are shown to choose from.
    rule: Option<usize>,
    hours: Form<1>,
    live: Option<Live>,
    pub readout: Option<Readout>,
    /// The page's timer runs.
    timed: bool,
}

fn failed(what: &str, e: &crow_win32::Error) -> Note {
    Some((format!("{what}: {}", e.message()), true))
}

const RULES: [(char, &str, &str); 4] = [
    (
        '\u{E7FC}',
        "While something fills the screen",
        "A game, or a film (in a browser, too)",
    ),
    (
        '\u{E71D}',
        "While one of these apps runs",
        "It comes before the others",
    ),
    ('\u{E859}', "On battery", "While the PC isn't plugged in"),
    ('\u{E823}', "At times", "Such as 23:00-07:00"),
];

fn rule_of(r: &mut crow_config::power::Rules, i: usize) -> &mut String {
    match i {
        0 => &mut r.full_screen,
        1 => &mut r.apps_plan,
        2 => &mut r.battery,
        _ => &mut r.hours_plan,
    }
}

/// A value one step lower or higher.
fn bump(kind: &Kind, v: u32, up: bool) -> u32 {
    let Kind::Range {
        least,
        most,
        step,
        unit,
    } = kind
    else {
        return v;
    };
    let by = match unit.as_str() {
        "Seconds" => 60,
        _ if *most > 1000 => (v / 10).max(1),
        _ => 1,
    };
    let by = by.max(*step);
    let to = if up {
        v.saturating_add(by)
    } else {
        v.saturating_sub(by)
    };
    to.clamp(*least, (*most).max(*least))
}

impl Maker {
    pub fn new(win: Option<Win>) -> Self {
        Self::with(win, Arc::new(model::Windows), power::status().has_battery)
    }

    pub fn with(win: Option<Win>, power: Arc<dyn Power>, battery: bool) -> Self {
        let mut m = Self {
            power,
            win,
            worker: Worker::new(win),
            jobs: VecDeque::new(),
            plans: Vec::new(),
            read: HashMap::new(),
            reading: HashSet::new(),
            writes: 0,
            kept: HashSet::new(),
            plan: None,
            tab: Tab::Settings,
            battery,
            filter: Filter {
                hidden: true,
                ..Default::default()
            },
            find: TextBox::default(),
            selected: None,
            edit: None,
            risk: None,
            undo: Vec::new(),
            back: false,
            naming: None,
            form: Form::default(),
            armed: Armed::default(),
            compared: Vec::new(),
            only_different: true,
            base: Base::Preset(1),
            use_it: false,
            new: Form::default(),
            rule: None,
            hours: Form::default(),
            live: None,
            readout: None,
            timed: false,
        };
        m.look();
        m.fill_in();
        m
    }

    // --- What there is ---

    /// Which plans there are.
    fn look(&mut self) {
        self.plans = self.power.plans();
        let has = |g: &GUID| self.plans.iter().any(|p| p.guid == *g);
        self.compared.retain(&has);
        if !self.plan.as_ref().is_some_and(has) {
            self.plan = self.plans.iter().find(|p| p.active).map(|p| p.guid);
        }
        if self.compared.is_empty() {
            self.compared.extend(self.plan);
            let other = self.plans.iter().find(|p| Some(p.guid) != self.plan);
            self.compared.extend(other.map(|p| p.guid));
        }
        self.see_kept();
        self.read_what_shows();
    }

    fn see_kept(&mut self) {
        self.back = self.plan.is_some_and(|p| self.power.kept(&p).is_some());
    }

    fn job(&mut self, f: impl FnOnce(&Reply<Found>) + Send + 'static) {
        self.jobs.push_back(Box::new(f));
        self.pump();
    }

    /// One thing after the other.
    fn pump(&mut self) {
        if !self.worker.busy()
            && let Some(f) = self.jobs.pop_front()
        {
            self.worker.then(f);
        }
    }

    fn want(&mut self, plan: GUID) {
        if !self.read.contains_key(&plan) && self.reading.insert(plan) {
            self.read_again(plan);
        }
    }

    fn read_again(&mut self, plan: GUID) {
        let p = self.power.clone();
        self.job(move |r| r.send(Found::Read(plan, p.settings(&plan), p.about(&plan))));
    }

    fn read_what_shows(&mut self) {
        let mut all: Vec<GUID> = self.plan.into_iter().collect();
        match self.tab {
            Tab::Compare => all.extend(&self.compared),
            Tab::New => all.push(self.start()),
            _ => {}
        }
        all.into_iter().for_each(|p| self.want(p));
    }

    /// The plan ours are made of.
    fn start(&self) -> GUID {
        let balanced = self.plans.iter().any(|p| p.guid == power::BALANCED);
        match (balanced, self.plan) {
            (false, Some(p)) => p,
            _ => power::BALANCED,
        }
    }

    pub fn name_of(&self, plan: &GUID) -> &str {
        let p = self.plans.iter().find(|p| p.guid == *plan);
        p.map_or("Another plan", |p| &p.name)
    }

    /// The plan that is shown.
    pub fn shown(&self) -> Option<&Plan> {
        self.plans.iter().find(|p| Some(p.guid) == self.plan)
    }

    pub fn about(&self) -> &str {
        let of = self.plan.and_then(|p| self.read.get(&p));
        of.map_or("", |r| &r.1)
    }

    pub fn sections(&self) -> Option<&[Section]> {
        self.sections_of(&self.plan?)
    }

    pub fn sections_of(&self, plan: &GUID) -> Option<&[Section]> {
        self.read.get(plan).map(|r| r.0.as_slice())
    }

    /// The setting that is chosen.
    pub fn item(&self) -> Option<&Item> {
        model::find(self.sections()?, self.selected?)
    }

    /// What was read of the plans that are compared; `None` while they are.
    pub fn comparison(&self) -> Option<Vec<&[Section]>> {
        self.compared.iter().map(|p| self.sections_of(p)).collect()
    }

    /// The lines of the table.
    pub fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        let mut filter = self.filter.clone();
        filter.words = self.find.0.clone();
        let plans = match self.tab {
            Tab::Compare => {
                filter.changed = false;
                filter.group = None;
                let Some(p) = self.comparison() else {
                    return out;
                };
                p
            }
            _ => Vec::new(),
        };
        for (s, section) in self.sections().unwrap_or_default().iter().enumerate() {
            let lets = |i: &Item| {
                filter.lets(section, i, self.battery)
                    && (plans.is_empty()
                        || !self.only_different
                        || model::differs(&plans, key(i), self.battery))
            };
            let items = section.items.iter().enumerate();
            let items: Vec<Line> = items
                .filter(|(_, i)| lets(i))
                .map(|(i, _)| Line::Item(s, i))
                .collect();
            if items.is_empty() {
                continue;
            }
            if filter.group.is_none() {
                out.push(Line::Head(s));
            }
            out.extend(items);
        }
        out
    }

    pub fn at(&self, l: Line) -> Option<(&Section, &Item)> {
        let Line::Item(s, i) = l else {
            return None;
        };
        let section = self.sections()?.get(s)?;
        Some((section, section.items.get(i)?))
    }

    /// How many settings of a group there are to show, and how many aren't as Windows has
    /// them.
    pub fn count(&self, section: &Section) -> (usize, usize) {
        let mut f = self.filter.clone();
        f.group = None;
        f.words = self.find.0.clone();
        let items = section.items.iter();
        let shown: Vec<&Item> = items.filter(|i| f.lets(section, i, self.battery)).collect();
        let changed = shown.iter().filter(|i| model::changed(i, self.battery));
        (shown.len(), changed.count())
    }

    /// The processor is what it is about now.
    pub fn processor(&self) -> bool {
        self.tab == Tab::Settings
            && (self.filter.group == Some(PROCESSOR)
                || self.selected.is_some_and(|k| k.0 == PROCESSOR))
    }

    /// Looks at the processor as long as it is seen.
    pub fn attend(&mut self) {
        if !self.processor() {
            self.timed = false;
            return;
        }
        let win = self.win;
        let l = self.live.get_or_insert_with(|| live(win));
        if let Some(w) = win
            && !self.timed
        {
            w.set_timer(crate::TIMER_PAGE, TICK_MS);
            self.timed = true;
            let _ = l.ask.send(());
        }
    }

    // --- Changing ---

    /// Sets a side of the chosen setting, after a warning if it is worth one.
    fn set(&mut self, side: usize, value: u32) -> Note {
        let k = self.selected?;
        if let Some(w) = model::warning(k, side == 1, value)
            && self.risk != Some((k, side, value))
        {
            self.risk = Some((k, side, value));
            return Some((format!("{w} Do it again if that's what you want."), true));
        }
        self.risk = None;
        let plan = self.plan?;
        let what = model::short(self.item()?);
        let v = Value {
            group: k.0,
            id: k.1,
            battery: side == 1,
            value,
        };
        self.write(plan, what, vec![v])
    }

    /// Sets values of a plan; they can be taken back.
    fn write(&mut self, plan: GUID, what: String, values: Vec<Value>) -> Note {
        let name = self.name_of(&plan).to_string();
        let sections = &mut self.read.get_mut(&plan)?.0;
        let text = self
            .kept
            .insert(plan)
            .then(|| model::to_text(&name, sections));
        let before = model::put(sections, &values);
        if before == values {
            return None;
        }
        self.undo.push(Change { plan, what, before });
        self.back |= self.plan == Some(plan);
        self.send(plan, values, text);
        None
    }

    /// Writes values to Windows, after what there was is kept.
    fn send(&mut self, plan: GUID, values: Vec<Value>, keep: Option<String>) {
        let p = self.power.clone();
        self.writes += 1;
        self.job(move |r| {
            if let Some(t) = keep {
                p.keep(&plan, &t);
            }
            if let Err(e) = p.set(&plan, &values) {
                r.send(Found::Again(plan));
                r.send(Found::Done(failed("Not changed", &e)));
            }
            r.send(Found::Wrote);
        });
    }

    fn take_back(&mut self) -> Note {
        let Some(c) = self.undo.pop() else {
            return Some(("There is nothing to take back".into(), false));
        };
        self.edit = None;
        if let Some((sections, _)) = self.read.get_mut(&c.plan) {
            model::put(sections, &c.before);
        }
        self.send(c.plan, c.before, None);
        Some((format!("{} is as it was", c.what), false))
    }

    /// The plan is as it was before it was first changed here.
    fn put_back(&mut self) -> Note {
        let plan = self.plan?;
        let text = self.power.kept(&plan)?;
        let values = model::from_text(&text, self.sections()?);
        let n = values.len();
        self.write(plan, "All of the plan".into(), values);
        Some(match n {
            0 => ("It is as it was already".into(), false),
            _ => (
                "The plan is as it was before you changed it here".into(),
                false,
            ),
        })
    }

    fn activate(&mut self, plan: GUID) -> Note {
        let p = self.power.clone();
        for of in &mut self.plans {
            of.active = of.guid == plan;
        }
        self.job(move |r| {
            let done = p.activate(&plan).err();
            r.send(Found::Plans);
            r.send(Found::Done(done.and_then(|e| failed("Not changed", &e))));
        });
        None
    }

    fn save_name(&mut self) -> Note {
        let name = self.form.get(0).trim().to_string();
        if name.is_empty() {
            return Some(("It needs a name".into(), true));
        }
        let about = self.form.get(1).trim().to_string();
        let (plan, how) = (self.plan?, self.naming.take()?);
        self.form.clear();
        let p = self.power.clone();
        let renamed = about.clone();
        self.job(move |r| {
            let done = match how {
                Naming::Rename => p.name(&plan, &name, &about).map(|()| plan),
                Naming::Copy => p
                    .copy(&plan, &name)
                    .and_then(|g| p.name(&g, &name, &about).map(|()| g)),
            };
            r.send(match done {
                Ok(g) => Found::Made(g),
                Err(e) => Found::Done(failed("It didn't work", &e)),
            });
        });
        if how == Naming::Rename
            && let Some(read) = self.read.get_mut(&plan)
        {
            read.1 = renamed;
        }
        None
    }

    fn delete(&mut self, win: Win) -> Note {
        let plan = self.shown()?.clone();
        if plan.active {
            let why = "It is the one in use: use another one first";
            return Some((why.into(), true));
        }
        if !self.armed.click(DELETE, win) {
            return powerplan::of_windows(&plan.guid).then(|| {
                (
                    "This one came with Windows, and is gone for good".into(),
                    true,
                )
            });
        }
        let p = self.power.clone();
        self.job(move |r| {
            // In case it is missed.
            let file = model::folder().map(|f| f.join(model::file_name(&plan.name)));
            let kept = file.filter(|f| {
                let _ = std::fs::create_dir_all(f.with_file_name(""));
                let _ = std::fs::remove_file(f);
                p.export(&plan.guid, f).is_ok()
            });
            let done = p.delete(&plan.guid);
            p.forget(&plan.guid);
            r.send(Found::Plans);
            r.send(Found::Done(match (done, kept) {
                (Ok(()), Some(f)) => Some((format!("Gone. A copy is {}", f.display()), false)),
                (Ok(()), None) => Some(("The plan is gone".into(), false)),
                (Err(e), _) => failed("It stays", &e),
            }));
        });
        None
    }

    fn pick_file(what: Pick, title: &str, name: &str, kind: (&str, &str)) -> Option<PathBuf> {
        let picker = Picker {
            what,
            title: title.into(),
            filters: vec![(kind.0.into(), kind.1.into())],
            name: name.into(),
            ..Default::default()
        };
        filesapp::pick(&picker).ok()?.into_iter().next()
    }

    fn export(&mut self) -> Note {
        let plan = self.shown()?.clone();
        let p = self.power.clone();
        self.job(move |r| {
            let name = model::file_name(&plan.name);
            let kind = ("Power plans", "*.pow");
            let Some(f) = Self::pick_file(Pick::Save, "Save the power plan", &name, kind) else {
                return;
            };
            let f = f.with_extension("pow");
            r.send(Found::Done(match p.export(&plan.guid, &f) {
                Ok(()) => Some((format!("Saved as {}", f.display()), false)),
                Err(e) => failed("It was not saved", &e),
            }));
        });
        None
    }

    fn import(&mut self) -> Note {
        let p = self.power.clone();
        self.job(move |r| {
            let kind = ("Power plans", "*.pow");
            let Some(f) = Self::pick_file(Pick::File, "Power plan", "", kind) else {
                return;
            };
            r.send(match p.import(&f) {
                Ok(g) => Found::Made(g),
                Err(e) => Found::Done(failed("It is not a plan Windows takes", &e)),
            });
        });
        None
    }

    /// Makes the new plan.
    fn make(&mut self) -> Note {
        let name = self.new.get(0).trim().to_string();
        if name.is_empty() {
            return Some(("It needs a name".into(), true));
        }
        let about = self.new.get(1).trim().to_string();
        let start = self.start();
        let (from, values) = match self.base {
            Base::Plan(g) => (g, Vec::new()),
            Base::Ultimate => (powerplan::ULTIMATE, Vec::new()),
            Base::Preset(i) => {
                let Some(sections) = self.sections_of(&start) else {
                    return Some(("Still reading what there is to set".into(), false));
                };
                (start, PRESETS[i].write(sections))
            }
        };
        let (p, use_it) = (self.power.clone(), self.use_it);
        self.job(move |r| {
            let made = p.copy(&from, &name).and_then(|g| {
                p.name(&g, &name, &about)?;
                Ok(g)
            });
            let g = match made {
                Ok(g) => g,
                Err(e) => return r.send(Found::Done(failed("It was not made", &e))),
            };
            let mut note = Some((format!("\u{201C}{name}\u{201D} is made"), false));
            if let Err(e) = p.set(&g, &values) {
                note = failed("The plan is made, but not all could be set", &e);
            }
            if use_it && let Err(e) = p.activate(&g) {
                note = failed("The plan is made, but not used", &e);
            }
            r.send(Found::Made(g));
            r.send(Found::Done(note));
        });
        None
    }

    /// The name and description of what a new plan begins with.
    fn fill_in(&mut self) {
        let (name, about) = match self.base {
            Base::Preset(i) => (PRESETS[i].name.to_string(), PRESETS[i].about.to_string()),
            Base::Ultimate => (
                "Ultimate Performance".into(),
                "Windows' own for workstations".into(),
            ),
            Base::Plan(g) => (
                format!("{} 2", self.name_of(&g)),
                format!("Made of \u{201C}{}\u{201D}", self.name_of(&g)),
            ),
        };
        // Not one there is already.
        let taken = |n: &str| self.plans.iter().any(|p| p.name == n);
        let mut free = name.clone();
        let mut n = 2;
        while taken(&free) {
            free = format!("{name} {n}");
            n += 1;
        }
        self.new.text[0].0 = free;
        self.new.text[1].0 = about;
    }

    /// Copies values between the plans that are compared.
    fn copy_between(&mut self, pair: usize, all: bool) -> Note {
        let (a, b) = (*self.compared.get(pair / 3)?, *self.compared.get(pair % 3)?);
        let k = self.selected?;
        let (from, to) = (self.sections_of(&a)?, self.sections_of(&b)?);
        let of = |i: &Item| key(i) == k || all && i.group == k.0;
        let mut values = model::copying(from, to, of);
        if !self.battery {
            values.retain(|v| !v.battery);
        }
        let n = values.len();
        let what = format!("\u{201C}{}\u{201D}", self.name_of(&b));
        let said = format!("{what} has {n} of them now");
        let undo = self.undo.len();
        self.write(b, what, values)
            .or_else(|| (self.undo.len() > undo).then_some((said, false)))
    }

    // --- Editing with the keyboard ---

    /// Begins to set the chosen setting.
    pub fn open(&mut self, side: usize) {
        let side = side.min(usize::from(self.battery));
        let Some(i) = self.item() else { return };
        let now = if side == 1 { i.dc } else { i.ac };
        self.edit = Some(match &i.kind {
            Kind::Choices(_) => Edit::Choice {
                side,
                at: now as usize,
            },
            Kind::Range { .. } => Edit::Range {
                side,
                text: TextBox(value_text(i, now)),
                fresh: true,
            },
        });
    }

    /// Moves in what is edited, or steps its value; whether something is.
    pub fn nudge(&mut self, by: i32) -> bool {
        let Some(kind) = self.item().map(|i| i.kind.clone()) else {
            self.edit = None;
            return false;
        };
        match (&mut self.edit, &kind) {
            (Some(Edit::Choice { at, .. }), Kind::Choices(all)) => {
                let last = all.len().saturating_sub(1) as i32;
                *at = (*at as i32 + by).clamp(0, last) as usize;
                true
            }
            (Some(Edit::Range { text, fresh, .. }), Kind::Range { unit, .. }) => {
                *fresh = false;
                if let Some(v) = typed_value(&text.0, unit) {
                    // Up is more.
                    text.0 = crate::power_more::shown(bump(&kind, v, by < 0), unit);
                }
                true
            }
            _ => false,
        }
    }

    /// Sets what was edited.
    fn commit(&mut self) -> Note {
        let edit = self.edit.take()?;
        let (side, value) = match &edit {
            Edit::Choice { side, at } => (*side, *at as u32),
            Edit::Range { side, text, .. } => {
                let kind = self.item()?.kind.clone();
                match written(&kind, &text.0) {
                    Ok(v) => (*side, v),
                    Err(n) => {
                        self.edit = Some(edit);
                        return Some((n, true));
                    }
                }
            }
        };
        let note = self.set(side, value);
        if self.risk.is_some() {
            self.edit = Some(edit); // Enter again
        }
        note
    }

    // --- The lists ---

    fn new_groups(&self) -> Vec<Group> {
        let mut begin = Vec::new();
        for (i, p) in PRESETS.iter().enumerate() {
            let on = self.base == Base::Preset(i);
            let label = if on { "Chosen" } else { "Choose" };
            begin.push(Row::new(p.glyph, p.name, p.about).with(vec![choice(label, on, BASE + i)]));
        }
        let on = self.base == Base::Ultimate;
        let label = if on { "Chosen" } else { "Choose" };
        begin.push(
            Row::new(
                '\u{EC4A}',
                "Ultimate Performance",
                "Windows' own for workstations, which it hides",
            )
            .with(vec![choice(label, on, ULTIMATE)]),
        );
        for (n, some) in self.plans.chunks(3).enumerate() {
            let all = some.iter().enumerate().map(|(i, p)| {
                let on = self.base == Base::Plan(p.guid);
                choice(&p.name, on, BASE_PLAN + n * 3 + i)
            });
            let (title, sub) = match n {
                0 => ("One of yours", "A copy of it, to change"),
                _ => ("Or these", ""),
            };
            begin.push(Row::new('\u{E8C8}', title, sub).with(all.collect()));
        }
        begin.push(
            Row::new(
                '\u{E8E5}',
                "A file",
                "A plan that was saved as a .pow file, here or on another PC",
            )
            .with(vec![button("Open a file", IMPORT)]),
        );
        let make = vec![
            Row::new('\u{E8AC}', "Name", "")
                .field(self.new.field(0, "Name", NEW_NAME, 360.0))
                .with(vec![primary("Make it", MAKE)]),
            Row::new('\u{E8A5}', "Description", "").field(self.new.field(
                1,
                "What it is for",
                NEW_ABOUT,
                460.0,
            )),
            Row::new('\u{E945}', "Use it right away", "").switched(self.use_it, USE_IT),
        ];
        let mut out = vec![
            Group::new("The new plan", make),
            Group::new("What it begins with", begin),
        ];
        if let Base::Preset(p) = self.base {
            out.push(self.preset_group(p));
        }
        out
    }

    /// What a plan of ours sets.
    fn preset_group(&self, p: usize) -> Group {
        let start = self.start();
        let Some(sections) = self.sections_of(&start) else {
            return Group::new(
                "What it sets",
                vec![Row::pick("Reading\u{2026}", false, NOTHING)],
            );
        };
        let values = PRESETS[p].values(sections);
        let rows = values.iter().map(|(s, i, ac, dc)| {
            let mut t = format!("{}: {}", i.name, value_text(i, *ac));
            if self.battery {
                t = format!("{t}, on battery {}", value_text(i, *dc));
            }
            Row::pick(format!("{t}   \u{B7}   {}", s.name), false, NOTHING)
        });
        let about = format!(
            "The rest is as in \u{201C}{}\u{201D}, which it is a copy of. Every one of them can \
             be changed afterwards.",
            self.name_of(&start)
        );
        Group::new("What it sets", rows.collect()).about(about)
    }

    fn auto_groups(&self) -> Vec<Group> {
        let s = Settings::load();
        let mut r = s.power.clone();
        let name = |id: &str| match powerplan::parse_id(id) {
            None => "None".to_string(),
            Some(g) => self.name_of(&g).to_string(),
        };
        let mut out = vec![
            Group::new(
                "",
                vec![
                    Row::new(
                        '\u{E895}',
                        "Use plans by themselves",
                        "The dock does it, and goes back to the one you had afterwards",
                    )
                    .switched(r.on, SWITCH),
                ],
            )
            .about(
                "A plan you choose meanwhile stays. Where several apply, the one further up \
                 counts: apps, then the screen, then the battery, then the time.",
            ),
        ];
        for i in [1, 0, 2, 3] {
            if i == 2 && !self.battery && r.battery.is_empty() {
                continue;
            }
            let (glyph, title, sub) = RULES[i];
            let now = rule_of(&mut r, i).clone();
            let open = self.rule == Some(i);
            let mut rows =
                vec![Row::new(glyph, title, sub).with(vec![choice(name(&now), open, RULE + i)])];
            if open {
                let none = now.is_empty();
                rows.push(Row::pick("None", none, CHOOSE));
                for (n, p) in self.plans.iter().enumerate() {
                    let on = now == powerplan::id_text(&p.guid);
                    rows.push(Row::pick(&p.name, on, CHOOSE + 1 + n));
                }
            }
            if i == 1 {
                for (n, a) in r.apps.iter().enumerate() {
                    let file = a.rsplit('\\').next().unwrap_or(a);
                    rows.push(
                        Row::new('\u{E71D}', file, a)
                            .icon(Some(a.clone()))
                            .with(vec![button("Remove", APP + n)]),
                    );
                }
                rows.push(
                    Row::new('\u{E710}', "Another app", "Its program")
                        .with(vec![button("Choose", ADD_APP)]),
                );
            }
            if i == 3 {
                let set = r.hours.map_or("Not set".into(), NightSchedule::to_text);
                rows.push(
                    Row::new('\u{E787}', "Between", set)
                        .field(self.hours.field(0, "23:00-07:00", HOURS, 160.0))
                        .with(vec![primary("Set", SET_HOURS)]),
                );
            }
            out.push(Group::new("", rows));
        }
        out
    }

    /// Changes the rules and tells the dock.
    fn rules(&mut self, f: impl FnOnce(&mut crow_config::power::Rules)) -> Note {
        let mut s = Settings::load();
        f(&mut s.power);
        if let Err(e) = s.save() {
            return Some((format!("Couldn't save it: {e}"), true));
        }
        crate::tell_dock();
        None
    }

    fn set_hours(&mut self) -> Note {
        let t = self.hours.get(0).trim().replace(' ', "");
        let Some(h) = NightSchedule::parse(&t) else {
            return Some(("Write times such as 23:00-07:00".into(), true));
        };
        self.hours.clear();
        self.rules(|r| r.hours = Some(h))
    }

    fn turn(&mut self, tab: Tab) {
        self.tab = tab;
        self.edit = None;
        self.naming = None;
        self.form.clear();
        self.new.focus = None;
        self.hours.focus = None;
        self.rule = None;
        self.read_what_shows();
    }

    fn show(&mut self, plan: GUID) {
        self.plan = Some(plan);
        self.edit = None;
        self.naming = None;
        self.form.clear();
        self.see_kept();
        self.read_what_shows();
    }

    fn click_table(&mut self, n: usize, cell: bool) {
        let Some(l) = self.lines().get(n).copied() else {
            return;
        };
        let k = self.at(l).map(|(_, i)| key(i));
        let again = k == self.selected;
        self.edit = None;
        self.naming = None;
        self.selected = if again && !cell { None } else { k };
        if cell && self.tab == Tab::Settings {
            self.open(0);
        }
    }

    /// Everything that waits is done now (pictures and tests, without a window).
    pub fn settle(&mut self) -> Note {
        let mut note = None;
        while self.worker.busy() || !self.jobs.is_empty() {
            note = self.woke().or(note);
        }
        note
    }

    /// For a picture: how the processor does, waited for.
    pub fn look_at_the_processor(&mut self) {
        self.attend();
        let Some(l) = &self.live else { return };
        for _ in 0..2 {
            std::thread::sleep(std::time::Duration::from_millis(700));
            let _ = l.ask.send(());
            self.readout = l.rx.recv_timeout(std::time::Duration::from_secs(3)).ok();
        }
    }
}

/// A value of a range as it was written, or what to write.
fn written(kind: &Kind, text: &str) -> Result<u32, String> {
    let Kind::Range {
        least, most, unit, ..
    } = kind
    else {
        return Err(String::new());
    };
    let fits = |v: &u32| (*least..=*most).contains(v);
    typed_value(text, unit)
        .filter(fits)
        .ok_or_else(|| match (unit.as_str(), *most) {
            ("Seconds", _) => "Write a time such as 10 min, 2 h or never".into(),
            (_, u32::MAX) => "Write a number".into(),
            _ => format!("Write a number from {least} to {most}"),
        })
}

impl Source for Maker {
    fn window(&mut self, win: Win) {
        self.win = Some(win);
        self.worker.set_window(win);
    }

    fn refresh(&mut self) {
        self.look();
        // Another program may have changed them.
        for p in self.read.keys().copied().collect::<Vec<_>>() {
            self.read_again(p);
        }
        self.timed = false;
        self.attend();
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        if let Some(l) = &self.live
            && let Some(r) = l.rx.try_iter().last()
        {
            self.readout = Some(r);
        }
        for f in self.worker.take() {
            match f {
                Found::Read(plan, sections, about) => {
                    self.reading.remove(&plan);
                    if self.writes == 0 || !self.read.contains_key(&plan) {
                        self.read.insert(plan, (sections, about));
                    }
                }
                Found::Wrote => self.writes -= 1,
                Found::Again(plan) => self.read_again(plan),
                Found::Plans => self.look(),
                Found::Made(plan) => {
                    self.look();
                    self.read.remove(&plan);
                    self.tab = Tab::Settings;
                    self.show(plan);
                    self.selected = None;
                    self.fill_in();
                }
                Found::AppPicked(f) => {
                    let path = f.to_string_lossy().into_owned();
                    note = self.rules(|r| {
                        if !r.apps.iter().any(|a| a.eq_ignore_ascii_case(&path)) {
                            r.apps.push(path);
                        }
                    });
                }
                Found::Done(n) => note = n.or(note),
            }
        }
        self.pump();
        note
    }

    fn busy(&self) -> bool {
        !self.jobs.is_empty()
    }

    fn groups(&mut self) -> Vec<Group> {
        match self.tab {
            Tab::New => self.new_groups(),
            Tab::Auto => self.auto_groups(),
            _ => Vec::new(), // drawn by the page
        }
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let note = self.clicked(id, win);
        self.attend();
        note
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let used = self.type_char(c);
        self.attend();
        used
    }

    fn pasted(&mut self, text: &str) {
        if let Some(Edit::Range { text: t, fresh, .. }) = &mut self.edit {
            if std::mem::take(fresh) {
                t.0.clear();
            }
            t.paste(text);
        } else if self.naming.is_some() {
            self.form.pasted(text);
        } else if self.tab == Tab::New {
            self.new.pasted(text);
        } else if self.tab == Tab::Auto {
            self.hours.pasted(text);
        } else {
            self.find.paste(text);
        }
    }

    fn tick(&mut self) -> Note {
        let away = self.win.is_some_and(|w| Hwnd::is_minimized(w.hwnd()));
        if let Some(l) = &self.live
            && !away
        {
            let _ = l.ask.send(());
        }
        None
    }

    fn ticking(&self) -> bool {
        self.timed && self.processor()
    }
}

impl Maker {
    fn clicked(&mut self, id: usize, win: Win) -> Note {
        match id {
            id if id >= CELL => self.click_table(id - CELL, true),
            id if id >= ROW => self.click_table(id - ROW, false),
            id if id >= CHOOSE => {
                let i = self.rule.take()?;
                let plan = match id - CHOOSE {
                    0 => String::new(),
                    n => powerplan::id_text(&self.plans.get(n - 1)?.guid),
                };
                return self.rules(|r| *rule_of(r, i) = plan);
            }
            id if id >= APP => {
                return self.rules(|r| {
                    if id - APP < r.apps.len() {
                        r.apps.remove(id - APP);
                    }
                });
            }
            SWITCH => return self.rules(|r| r.on = !r.on),
            ADD_APP => self.job(|r| {
                let kind = ("Programs", "*.exe");
                if let Some(f) = Self::pick_file(Pick::File, "Choose an app", "", kind) {
                    r.send(Found::AppPicked(f));
                }
            }),
            HOURS => self.hours.focus = Some(0),
            SET_HOURS => return self.set_hours(),
            id if (RULE..RULE + 4).contains(&id) => {
                let i = id - RULE;
                self.rule = (self.rule != Some(i)).then_some(i);
            }
            id if (BASE_PLAN..NOTHING).contains(&id) => {
                self.base = Base::Plan(self.plans.get(id - BASE_PLAN)?.guid);
                self.fill_in();
            }
            id if (BASE..BASE + PRESETS.len()).contains(&id) => {
                self.base = Base::Preset(id - BASE);
                self.fill_in();
            }
            ULTIMATE => {
                self.base = Base::Ultimate;
                self.fill_in();
            }
            IMPORT => return self.import(),
            MAKE => return self.make(),
            USE_IT => self.use_it = !self.use_it,
            NEW_NAME => self.new.focus = Some(0),
            NEW_ABOUT => self.new.focus = Some(1),
            id if (COMPARE..BASE).contains(&id) => {
                let p = self.plans.get(id - COMPARE)?.guid;
                match self.compared.iter().position(|c| *c == p) {
                    Some(_) if self.compared.len() == 1 => {}
                    Some(i) => {
                        self.compared.remove(i);
                    }
                    None => {
                        if self.compared.len() == 3 {
                            self.compared.pop();
                        }
                        self.compared.push(p);
                    }
                }
                self.read_what_shows();
            }
            id if (COPY_GROUP..COPY_GROUP + 9).contains(&id) => {
                return self.copy_between(id - COPY_GROUP, true);
            }
            id if (COPY_ONE..COPY_ONE + 9).contains(&id) => {
                return self.copy_between(id - COPY_ONE, false);
            }
            id if (PICK..COPY_ONE).contains(&id) => {
                self.edit = None;
                let (side, c) = ((id - PICK) / 100, (id - PICK) % 100);
                return self.set(side, c as u32);
            }
            id if (DOWN..WRITE).contains(&id) => {
                let (up, side) = (id >= UP, (id - DOWN) % 2);
                let i = self.item()?;
                let now = if side == 1 { i.dc } else { i.ac };
                let to = bump(&i.kind, now, up);
                self.edit = None;
                return self.set(side, to);
            }
            WRITE => self.open(0),
            id if id == WRITE + 1 => self.open(1),
            USUAL => {
                let i = self.item()?;
                let ((ac, dc), k) = (i.usual?, key(i));
                let (plan, what) = (self.plan?, model::short(i));
                let values = [(false, ac), (true, dc)].map(|(battery, value)| Value {
                    group: k.0,
                    id: k.1,
                    battery,
                    value,
                });
                let sides = if self.battery { 2 } else { 1 };
                self.edit = None;
                return self.write(plan, what, values[..sides].to_vec());
            }
            HIDE => {
                let i = self.item()?;
                let (k, to, p) = (key(i), !i.hidden, self.power.clone());
                let plan = self.plan?;
                self.job(move |r| {
                    r.send(Found::Done(p.hide(k, to)));
                    r.send(Found::Again(plan));
                });
            }
            COPY_ID => {
                let id = powerplan::id_text(&self.selected?.1);
                return match crow_win32::clipboard::set_text(win, &id) {
                    Ok(()) => Some(("Copied".into(), false)),
                    Err(e) => failed("Not copied", &e),
                };
            }
            GROUP_ALL => self.filter.group = None,
            id if (GROUP..DOWN).contains(&id) => {
                let s = self.sections()?.get(id - GROUP)?;
                self.filter.group = s.items.first().map(|i| i.group);
                self.selected = None;
                self.edit = None;
            }
            FIND => {
                self.edit = None;
                self.form.focus = None;
            }
            CHANGED => self.filter.changed = !self.filter.changed,
            HIDDEN => self.filter.hidden = !self.filter.hidden,
            ONLY_DIFFERENT => self.only_different = !self.only_different,
            NAME => self.form.focus = Some(0),
            ABOUT => self.form.focus = Some(1),
            SAVE_NAME => return self.save_name(),
            CANCEL => {
                self.naming = None;
                self.form.clear();
            }
            RENAME | DUPLICATE => {
                let how = if id == RENAME {
                    Naming::Rename
                } else {
                    Naming::Copy
                };
                let name = self.shown()?.name.clone();
                self.form.clear();
                self.form.text[0].0 = match how {
                    Naming::Rename => name,
                    Naming::Copy => format!("{name} 2"),
                };
                self.form.text[1].0 = self.about().to_string();
                self.form.focus = Some(0);
                self.naming = Some(how);
            }
            USE => return self.activate(self.plan?),
            EXPORT => return self.export(),
            RESET => {
                let plan = self.plan?;
                if !self.armed.click(id, win) {
                    return Some(("All that was ever changed in it is undone".into(), false));
                }
                let p = self.power.clone();
                self.job(move |r| {
                    let done = p.reset(&plan);
                    r.send(Found::Again(plan));
                    r.send(Found::Done(match done {
                        Ok(()) => Some(("The plan is as Windows made it".into(), false)),
                        Err(e) => failed("Not changed", &e),
                    }));
                });
            }
            PUT_BACK => return self.put_back(),
            DELETE => return self.delete(win),
            UNDO => return self.take_back(),
            id if (PLAN..USE).contains(&id) => {
                let p = self.plans.get(id - PLAN)?.guid;
                if self.plan == Some(p) {
                    // What can be done with the plan itself.
                    self.selected = None;
                    self.edit = None;
                }
                self.show(p);
            }
            id if (TAB..TAB + 4).contains(&id) => self.turn(Tab::ALL[id - TAB].0),
            _ => {}
        }
        None
    }

    /// A setting's two sides are gone through with Tab.
    fn other_side(&mut self) {
        let side = match self.edit {
            Some(Edit::Choice { side, .. } | Edit::Range { side, .. }) => side,
            None => return,
        };
        self.open(1 - side);
    }

    fn type_char(&mut self, c: char) -> Option<Note> {
        if c == '\u{1a}' {
            return Some(self.take_back()); // Ctrl+Z
        }
        if self.naming.is_some() {
            return match self.form.typed(c) {
                Typed::Nothing => None,
                Typed::Done => Some(self.save_name()),
                Typed::Left => {
                    self.naming = None;
                    Some(None)
                }
                Typed::Changed => Some(None),
            };
        }
        let typed = match self.tab {
            Tab::New => self.new.typed(c),
            Tab::Auto => self.hours.typed(c),
            _ => Typed::Nothing,
        };
        match (typed, self.tab) {
            (Typed::Changed | Typed::Left, _) => return Some(None),
            (Typed::Done, Tab::New) => return Some(self.make()),
            (Typed::Done, _) => return Some(self.set_hours()),
            (Typed::Nothing, Tab::New | Tab::Auto) => return None,
            _ => {}
        }
        if let Some(e) = &mut self.edit {
            match (c, e) {
                ('\r', _) => return Some(self.commit()),
                ('\u{1b}', _) => self.edit = None,
                ('\t', _) => self.other_side(),
                (c, Edit::Range { text, fresh, .. }) => {
                    if std::mem::take(fresh) {
                        text.0.clear();
                    }
                    text.type_char(c);
                }
                _ => {}
            }
            return Some(None);
        }
        match c {
            '\r' if self.selected.is_some() && self.tab == Tab::Settings => {
                self.open(0);
                Some(None)
            }
            '\u{1b}' if !self.find.0.is_empty() => {
                self.find = TextBox::default();
                Some(None)
            }
            '\u{1b}' if self.selected.take().is_some() => Some(None),
            c => self.find.type_char(c).then_some(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan_model::fake::{A, B, Fake};

    fn maker() -> (Arc<Fake>, Maker) {
        let f = Arc::new(Fake::new());
        let mut m = Maker::with(None, f.clone(), false);
        m.settle();
        (f, m)
    }

    fn choose(m: &mut Maker, name: &str) {
        let all = m.sections().unwrap().iter().flat_map(|s| &s.items);
        let found = all.into_iter().find(|i| i.name.contains(name));
        m.selected = Some(key(found.unwrap()));
        m.edit = None;
    }

    fn type_text(m: &mut Maker, text: &str) -> Note {
        let mut note = None;
        for c in text.chars() {
            note = m.type_char(c).flatten().or(note);
        }
        m.settle().or(note)
    }

    #[test]
    fn values_are_set_kept_and_taken_back() {
        let (f, mut m) = maker();
        assert_eq!(m.plan, Some(A));
        choose(&mut m, "Minimum");
        // Enter, a number, Enter.
        assert_eq!(type_text(&mut m, "\r50\r"), None);
        assert_eq!(f.value(&A, "Minimum"), 50);
        assert_eq!(m.item().unwrap().ac, 50);
        assert!(f.kept(&A).unwrap().starts_with("Mine\n") && m.back);
        // Not a number, and too many.
        assert!(type_text(&mut m, "\rx\r").is_some_and(|n| n.1));
        assert!(type_text(&mut m, "\u{1b}\r900\r").is_some_and(|n| n.1));
        assert_eq!(f.value(&A, "Minimum"), 50);
        m.edit = None;
        // Choices with the arrows.
        choose(&mut m, "boost");
        m.open(0);
        assert!(m.nudge(1) && m.nudge(1) && m.nudge(1));
        assert_eq!(type_text(&mut m, "\r"), None);
        assert_eq!(f.value(&A, "boost"), 2);
        // And back, one after the other.
        assert!(type_text(&mut m, "\u{1a}").is_some());
        assert_eq!((f.value(&A, "boost"), f.value(&A, "Minimum")), (1, 50));
        type_text(&mut m, "\u{1a}");
        assert_eq!(f.value(&A, "Minimum"), 5);
        assert!(m.undo.is_empty());
        assert!(type_text(&mut m, "\u{1a}").is_some_and(|n| !n.1));
        // The whole plan as it was at first.
        type_text(&mut m, "\r33\r");
        choose(&mut m, "Minimum");
        type_text(&mut m, "\r44\r");
        m.put_back();
        m.settle();
        assert_eq!(f.value(&A, "Minimum"), 5);
        assert_eq!(f.value(&B, "Minimum"), 5);
    }

    #[test]
    fn what_is_hard_to_undo_is_asked_twice() {
        let (f, mut m) = maker();
        choose(&mut m, "Maximum");
        assert!(type_text(&mut m, "\r10\r").is_some_and(|n| n.1));
        assert_eq!(f.value(&A, "Maximum"), 100);
        assert_eq!(type_text(&mut m, "\r"), None);
        assert_eq!(f.value(&A, "Maximum"), 10);
    }

    #[test]
    fn plans_are_made_compared_and_copied() {
        let (f, mut m) = maker();
        m.turn(Tab::New);
        m.settle();
        m.base = Base::Preset(2);
        m.fill_in();
        m.use_it = true;
        m.make();
        assert!(m.settle().is_some_and(|n| !n.1));
        assert_eq!(m.plans.len(), 3);
        let made = m.plan.unwrap();
        assert_eq!(m.name_of(&made), "Quiet and cool");
        assert!(m.shown().unwrap().active);
        assert_eq!(f.value(&made, "boost"), 0);
        assert_eq!(f.value(&B, "boost"), 1); // what it was made of
        // Not twice the same name.
        m.base = Base::Preset(2);
        m.fill_in();
        assert_eq!(m.new.get(0), "Quiet and cool 2");

        m.turn(Tab::Compare);
        m.compared = vec![A, B];
        m.read_what_shows();
        m.settle();
        let shown: Vec<_> = m.lines();
        // "Maximum processor state" is all they differ in.
        assert_eq!(shown, [Line::Head(0), Line::Item(0, 0)]);
        m.selected = m.at(shown[1]).map(|(_, i)| key(i));
        assert!(m.copy_between(1, true).is_some_and(|n| !n.1));
        m.settle();
        assert_eq!(f.value(&B, "Maximum"), 100);
        assert!(m.lines().is_empty());
        m.take_back();
        m.settle();
        assert_eq!(f.value(&B, "Maximum"), 80);
        // Nothing to copy: nothing happens.
        assert!(m.copy_between(0, true).is_none());
    }

    #[test]
    fn plans_are_renamed() {
        let (f, mut m) = maker();
        m.naming = Some(Naming::Rename);
        m.form.focus = Some(0);
        m.form.text[0].0 = "Ours".into();
        type_text(&mut m, "!\r");
        assert_eq!(f.plans()[0].name, "Ours!");
        m.naming = Some(Naming::Copy);
        m.form.text[0].0 = "Another".into();
        m.save_name();
        m.settle();
        assert_eq!(m.shown().unwrap().name, "Another");
        assert_eq!(f.plans().len(), 3);
    }

    #[test]
    fn values_step() {
        let k = |most, unit: &str| Kind::Range {
            least: 0,
            most,
            step: 1,
            unit: unit.into(),
        };
        assert_eq!(bump(&k(100, "%"), 100, true), 100);
        assert_eq!(bump(&k(100, "%"), 100, false), 99);
        assert_eq!(bump(&k(u32::MAX, "Seconds"), 0, true), 60);
        assert_eq!(bump(&k(60_000, "milliseconds"), 2000, true), 2200);
        assert_eq!(bump(&k(u32::MAX, "Seconds"), 30, false), 0);
        assert_eq!(written(&k(100, "%"), "40 %"), Ok(40));
        assert!(written(&k(100, "%"), "101").is_err());
    }
}
