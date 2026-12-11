//! What is below the everyday settings of Settings > Power, and was in Windows' Power Options
//! and its advanced window: the plan's name, copies and files, every one of its settings,
//! hibernation, what wakes the PC or keeps it awake, and the battery's wear.

use std::path::Path;

use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::power::{self, Can, Plan};
use crow_win32::powerplan::{self, Item, Kind, Request, Section, Waker, Wear};
use crow_win32::{Win, clock, elevated, events};

use crate::page::{
    Armed, Form, Group, Note, Row, Source, TextBox, Tone, Typed, Worker, as_administrator, asks,
    button, choice, primary,
};

const NAME_IT: usize = 1;
const COPY: usize = 2;
const NAME: usize = 3;
const SAVE_NAME: usize = 4;
const CANCEL: usize = 5;
const EXPORT: usize = 6;
const IMPORT: usize = 7;
const ULTIMATE: usize = 8;
const RESET: usize = 9;
const ALL: usize = 10;
const HIDDEN: usize = 11;
const FIND: usize = 12;
const HIBERNATE: usize = 13;
const FAST: usize = 14;
const AWAKE: usize = 15;
const WAKERS: usize = 16;
const REPORT: usize = 17;
/// The values of a range being written: plugged in, on battery.
const VALUE: usize = 20;
const SET: usize = 22;
const DELETE: usize = 100;
const WAKER: usize = 200;
/// Setting `i` of all of them is `ITEM + i`.
const ITEM: usize = 1000;
/// Choice `c` of the open setting: `PICK + c`, and 100 more on battery.
const PICK: usize = 10_000;

enum Found {
    Settings(Vec<Section>),
    Wakers(Vec<Waker>),
    /// What woke the PC last, in words.
    Woke(Option<String>),
    Requests(Vec<Request>),
    Batteries(Vec<Wear>),
    Done(Note),
}

/// What the name that is typed is for.
#[derive(Clone, Copy, PartialEq)]
enum Naming {
    Rename,
    Copy,
}

pub struct More {
    plans: Vec<Plan>,
    can: Can,
    battery: bool,
    hibernation: Option<u64>,
    fast: Option<bool>,
    batteries: Vec<Wear>,
    woke: Option<String>,
    requests: Option<Vec<Request>>,
    wakers: Option<Vec<Waker>>,
    naming: Option<Naming>,
    name: Form<1>,
    /// All settings are shown, or are being read.
    all: bool,
    sections: Option<Vec<Section>>,
    hidden: bool,
    find: TextBox,
    finding: bool,
    /// The setting that is open.
    item: Option<usize>,
    values: Form<2>,
    armed: Armed,
    worker: Worker<Found>,
}

fn failed(what: &str, e: crow_win32::Error) -> Note {
    Some((format!("{what}: {}", e.message()), true))
}

/// A value of a range, as it is read.
pub fn shown(v: u32, unit: &str) -> String {
    match unit {
        "Seconds" if v == 0 => "Never".into(),
        "Seconds" if v == u32::MAX => "Without end".into(),
        "Seconds" if v.is_multiple_of(3600) => format!("{} h", v / 3600),
        "Seconds" if v.is_multiple_of(60) => format!("{} min", v / 60),
        "Seconds" => format!("{v} s"),
        "%" => format!("{v}%"),
        u => match u.to_lowercase().as_str() {
            "milliseconds" | "millisecond" => format!("{v} ms"),
            "microseconds" => format!("{v} \u{b5}s"),
            "mhz" if v == 0 => "No limit".into(),
            "mhz" => format!("{v} MHz"),
            "time check intervals" if v == 1 => "1 check".into(),
            "time check intervals" => format!("{v} checks"),
            // "Percent battery charge", "Processor restriction count".
            _ => v.to_string(),
        },
    }
}

/// A value as it is typed: a number, where it is a time also "10 min", "2 h" or "never".
pub fn typed_value(s: &str, unit: &str) -> Option<u32> {
    let s = s.trim().trim_end_matches('%').trim().to_lowercase();
    if s == "never" || s == "no limit" {
        return Some(0);
    }
    if s == "without end" && unit == "Seconds" {
        return Some(u32::MAX);
    }
    if unit != "Seconds" {
        // "200 ms" too.
        let at = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        let (n, rest) = s.split_at(at);
        let word = rest.trim().chars().all(char::is_alphabetic);
        return n.parse().ok().filter(|_| word);
    }
    let at = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let n: u32 = s[..at].parse().ok()?;
    match s[at..].trim() {
        "" | "s" | "sec" | "seconds" => Some(n),
        "m" | "min" | "minutes" => n.checked_mul(60),
        "h" | "hours" | "hour" => n.checked_mul(3600),
        _ => None,
    }
}

pub fn value_text(i: &Item, v: u32) -> String {
    match &i.kind {
        Kind::Choices(all) => all
            .get(v as usize)
            .cloned()
            .unwrap_or_else(|| v.to_string()),
        Kind::Range { unit, .. } => shown(v, unit),
    }
}

fn size_text(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
}

/// What `powercfg /requests`' sections mean.
fn request_text(what: &str) -> &'static str {
    match what {
        "DISPLAY" => "keeps the screen on",
        "SYSTEM" | "EXECUTION" => "keeps the PC awake",
        "AWAYMODE" => "keeps the PC working with its screen off",
        "PERFBOOST" => "keeps the processor fast",
        _ => "asks for something",
    }
}

/// The source of the last wake-up: the last line of the event's text, after its colon.
fn wake_source(message: &str) -> Option<&str> {
    let last = message.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    let (_, source) = last.split_once(':')?;
    Some(source.trim()).filter(|s| !s.is_empty())
}

/// What the event log says of the last time the PC woke up.
fn last_wake() -> Option<String> {
    let q = events::Query {
        log: "System".into(),
        source: Some("Microsoft-Windows-Power-Troubleshooter".into()),
        ..Default::default()
    };
    let e = events::read(&q, 1).ok()?.into_iter().next()?;
    let t = clock::from_file_time(e.time)?;
    let source = match wake_source(&e.message) {
        None => "Windows doesn't know what it was".to_string(),
        Some(s) if s.eq_ignore_ascii_case("unknown") => "Windows doesn't know what it was".into(),
        Some(s) => s.into(),
    };
    Some(format!(
        "{source} \u{B7} {}, {}",
        String::from_utf16_lossy(&t.date_short()),
        String::from_utf16_lossy(&t.time_short())
    ))
}

impl More {
    pub fn new(win: Option<Win>) -> Self {
        let mut m = Self {
            plans: Vec::new(),
            can: Can::default(),
            battery: false,
            hibernation: None,
            fast: None,
            batteries: Vec::new(),
            woke: None,
            requests: None,
            wakers: None,
            naming: None,
            name: Form::default(),
            all: false,
            sections: None,
            hidden: false,
            find: TextBox::default(),
            finding: false,
            item: None,
            values: Form::default(),
            armed: Armed::default(),
            worker: Worker::new(win),
        };
        m.refresh();
        // CROWSHELL_SNAPSHOT_OPEN=settings, for a picture of the page: all settings are shown.
        if win.is_none() && std::env::var("CROWSHELL_SNAPSHOT_OPEN").as_deref() == Ok("settings") {
            m.all = true;
            m.read_settings();
            m.take();
            m.item = m.found().first().map(|f| f.0);
        }
        m
    }

    fn plan(&self) -> Option<&Plan> {
        self.plans.iter().find(|p| p.active)
    }

    /// Another plan is used.
    pub fn plan_changed(&mut self) {
        self.read();
        self.item = None;
        self.sections = None;
        self.read_settings();
    }

    /// Reads all settings of the plan again, if they are shown.
    fn read_settings(&mut self) {
        let Some(plan) = self.plan().map(|p| p.guid) else {
            return;
        };
        if self.all {
            self.worker
                .then(move |r| r.send(Found::Settings(powerplan::settings(&plan))));
        }
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for f in self.worker.take() {
            match f {
                Found::Settings(s) => self.sections = Some(s),
                Found::Wakers(w) => self.wakers = Some(w),
                Found::Woke(w) => self.woke = w,
                Found::Requests(r) => self.requests = Some(r),
                Found::Batteries(b) => self.batteries = b,
                Found::Done(n) => {
                    self.read();
                    note = n.or(note);
                }
            }
        }
        note
    }

    fn read(&mut self) {
        self.plans = power::plans();
        self.can = power::can();
        self.battery = power::status().has_battery;
        self.hibernation = powerplan::hibernation_file();
        self.fast = powerplan::fast_startup();
    }

    /// One thing as an administrator.
    fn admin(&mut self, what: &str, a: &str, b: &str, good: &'static str) {
        let q = elevated::quoted;
        let args = format!("--power {what} {} {}", q(a), q(b));
        self.worker
            .then(move |r| r.send(Found::Done(as_administrator(&args, good))));
    }

    // --- The plan ---

    fn plan_rows(&self) -> Vec<Row> {
        let Some(plan) = self.plan() else {
            return vec![Row::new(
                '\u{E945}',
                "Windows doesn't say which plan is used",
                "",
            )];
        };
        let mut rows = vec![
            Row::new('\u{E70F}', &plan.name, "The plan in use").with(vec![
                choice("Rename", self.naming == Some(Naming::Rename), NAME_IT),
                choice("Copy", self.naming == Some(Naming::Copy), COPY),
                button("Save as a file", EXPORT),
            ]),
        ];
        if let Some(n) = self.naming {
            let title = match n {
                Naming::Rename => "Its new name",
                Naming::Copy => "The copy's name",
            };
            rows.push(
                Row::new('\u{E8AC}', title, "")
                    .field(self.name.field(0, "Name", NAME, 240.0))
                    .with(vec![button("Cancel", CANCEL), primary("Save", SAVE_NAME)]),
            );
        }
        if powerplan::can_reset(&plan.guid) {
            rows.push(
                Row::new(
                    '\u{E777}',
                    "As Windows made it",
                    "All that was changed in this plan is undone",
                )
                .with(vec![self.armed.button("Reset", RESET)]),
            );
        }
        rows.push(
            Row::new(
                '\u{E710}',
                "Another plan",
                "From a file, or Windows' fastest one, which it hides",
            )
            .with(vec![
                button("From a file", IMPORT),
                button("Ultimate Performance", ULTIMATE),
            ]),
        );
        let others: Vec<_> = self
            .plans
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.active)
            .map(|(i, p)| self.armed.button(&p.name, DELETE + i))
            .collect();
        let mut others = others.into_iter().peekable();
        while others.peek().is_some() {
            let some = others.by_ref().take(4).collect();
            let sub = "The one in use can't be";
            rows.push(Row::new('\u{E74D}', "Delete a plan", sub).with(some));
        }
        rows
    }

    /// The settings to show, with their numbers among all.
    fn found(&self) -> Vec<(usize, &str, &Item)> {
        let q = self.find.0.to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let all = self.sections.iter().flatten();
        let all = all.flat_map(|s| s.items.iter().map(move |i| (s.name.as_str(), i)));
        all.enumerate()
            .filter(|(_, (_, i))| self.hidden || !i.hidden)
            .filter(|(_, (s, i))| {
                let text = format!("{s} {} {}", i.name, i.about).to_lowercase();
                words.iter().all(|w| text.contains(w))
            })
            .map(|(n, (s, i))| (n, s, i))
            .collect()
    }

    fn item(&self, n: usize) -> Option<&Item> {
        self.sections.iter().flatten().flat_map(|s| &s.items).nth(n)
    }

    fn item_row(&self, n: usize, i: &Item) -> Row {
        let mut sub = value_text(i, i.ac);
        if self.battery {
            sub = format!(
                "Plugged in: {sub} \u{B7} On battery: {}",
                value_text(i, i.dc)
            );
        }
        let open = self.item == Some(n);
        let label = if open { "Close" } else { "Change" };
        let mut row = Row::new('\u{E713}', &i.name, sub).with(vec![choice(label, open, ITEM + n)]);
        if open {
            row = row.detail(&i.about);
        }
        row
    }

    /// The open setting's choices, or boxes to write it in.
    fn open_rows(&self, i: &Item) -> Vec<Row> {
        let mut rows = Vec::new();
        let sides = if self.battery { 2 } else { 1 };
        for side in 0..sides {
            let now = if side == 1 { i.dc } else { i.ac };
            let when = match (sides, side) {
                (1, _) => "",
                (_, 0) => "Plugged in",
                _ => "On battery",
            };
            match &i.kind {
                Kind::Choices(all) => {
                    for (c, name) in all.iter().enumerate() {
                        let text = match when {
                            "" => name.clone(),
                            w => format!("{w}: {name}"),
                        };
                        let id = PICK + 100 * side + c;
                        rows.push(Row::pick(text, c as u32 == now, id));
                    }
                }
                Kind::Range {
                    least, most, unit, ..
                } => {
                    let hint = match unit.as_str() {
                        "Seconds" => "10 min".to_string(),
                        "" => "Number".into(),
                        u => u.to_string(),
                    };
                    let sub = match *most {
                        u32::MAX => String::new(),
                        most if unit == "%" => format!("{least} to {most}%"),
                        most => format!("{least} to {most} {unit}"),
                    };
                    let title = if when.is_empty() { "Value" } else { when };
                    rows.push(
                        Row::new('\u{E70F}', title, sub)
                            .field(self.values.field(side, &hint, VALUE + side, 140.0))
                            .with(vec![primary("Set", SET)]),
                    );
                }
            }
        }
        rows
    }

    fn setting_groups(&self) -> Vec<Group> {
        let sub = match (&self.sections, self.all) {
            (_, false) => "Everything Windows' advanced window has, and more".to_string(),
            (None, _) => "Reading\u{2026}".into(),
            _ => "Type to search".into(),
        };
        let mut row = Row::new('\u{E9F5}', "All settings of this plan", sub);
        let label = if self.all { "Close" } else { "Show" };
        let mut buttons = vec![choice(label, self.all, ALL)];
        if self.all {
            buttons.insert(0, choice("Hidden ones too", self.hidden, HIDDEN));
            row = row.field(crate::page::Field {
                text: self.find.0.clone(),
                hint: "Search".into(),
                secret: false,
                focus: self.finding,
                id: FIND,
                w: 200.0,
            });
        }
        let mut out = vec![Group::new("Every setting", vec![row.with(buttons)])];
        if !self.all || self.sections.is_none() {
            return out;
        }
        let found = self.found();
        if found.is_empty() {
            out[0].rows.push(Row::new('\u{E721}', "Nothing found", ""));
        }
        let mut name = "";
        for (n, section, i) in found {
            if section != name {
                name = section;
                out.push(Group::new(section, Vec::new()));
            }
            let mut rows = vec![self.item_row(n, i)];
            if self.item == Some(n) {
                rows.extend(self.open_rows(i));
            }
            if let Some(g) = out.last_mut() {
                g.rows.extend(rows);
            }
        }
        out
    }

    /// Sets the open setting.
    fn set(&mut self, battery: bool, value: u32) -> Note {
        let plan = self.plan()?.guid;
        let n = self.item?;
        let item = self.item(n)?.clone();
        if let Err(e) = powerplan::set(&plan, &item, battery, value) {
            return failed("Not changed", e);
        }
        let all = self.sections.iter_mut().flatten();
        if let Some(i) = all.flat_map(|s| &mut s.items).nth(n) {
            *(if battery { &mut i.dc } else { &mut i.ac }) = value;
        }
        None
    }

    /// Sets the open range to what was written.
    fn set_written(&mut self) -> Note {
        let item = self.item(self.item?)?.clone();
        let Kind::Range {
            least, most, unit, ..
        } = &item.kind
        else {
            return None;
        };
        let sides = if self.battery { 2 } else { 1 };
        for side in 0..sides {
            let now = if side == 1 { item.dc } else { item.ac };
            let v = match typed_value(self.values.get(side), unit) {
                Some(v) if (*least..=*most).contains(&v) => v,
                _ => {
                    let what = match (unit.as_str(), *most) {
                        ("Seconds", _) => "a time such as 10 min, 2 h or never".to_string(),
                        (_, u32::MAX) => "a number".into(),
                        _ => format!("a number from {least} to {most}"),
                    };
                    return Some((format!("Write {what}"), true));
                }
            };
            if v != now
                && let Some(n) = self.set(side == 1, v)
            {
                return Some(n);
            }
        }
        self.item = None;
        self.values.clear();
        None
    }

    fn open_item(&mut self, n: usize) {
        self.values.clear();
        if self.item.take() == Some(n) {
            return;
        }
        let Some(i) = self.item(n) else { return };
        if let Kind::Range { unit, .. } = &i.kind {
            let (ac, dc) = (shown(i.ac, unit), shown(i.dc, unit));
            self.values.text[0].0 = ac;
            self.values.text[1].0 = dc;
            self.values.focus = Some(0);
        }
        self.finding = false;
        self.item = Some(n);
    }

    // --- Sleep ---

    fn sleep_rows(&self) -> Vec<Row> {
        let s = self.can.sleeps;
        let mut ways = Vec::new();
        if s.modern {
            ways.push("Modern Standby: asleep, but it goes on working a little (S0)");
        }
        if s.deep {
            ways.push("Deep sleep (S3)");
        }
        if s.light {
            ways.push("Light sleep (S1)");
        }
        if self.can.hibernate {
            ways.push("Hibernation (S4)");
        }
        let ways = match ways.is_empty() {
            true if self.can.hibernates => "It can only hibernate, and that is off".into(),
            true => "It can't sleep, by what its firmware says".to_string(),
            false => ways.join("; "),
        };
        let mut rows = vec![Row::new('\u{E708}', "How this PC sleeps", ways)];
        if self.can.hibernates {
            let sub = match self.hibernation {
                Some(b) => format!(
                    "The PC turns off and comes back as it was. Its file takes {}",
                    size_text(b)
                ),
                None => "The PC would turn off and come back as it was".into(),
            };
            let on = self.can.hibernate;
            rows.push(Row::new('\u{E7E8}', "Hibernation", asks(&sub)).switched(on, HIBERNATE));
            let fast = Row::new(
                '\u{E945}',
                "Fast startup",
                match on {
                    true => asks(
                        "Windows itself hibernates when the PC shuts down; off if something is odd after that",
                    ),
                    false => "Needs hibernation".into(),
                },
            );
            rows.push(match (on, self.fast) {
                (true, Some(f)) => fast.switched(f, FAST),
                _ => fast,
            });
        }
        let woke = match (&self.woke, self.worker.busy()) {
            (Some(w), _) => w.clone(),
            (None, true) => "Reading\u{2026}".into(),
            (None, false) => "It hasn't slept, as far as Windows remembers".into(),
        };
        rows.push(Row::new('\u{E823}', "What woke it last", woke));

        let awake = Row::new(
            '\u{EC32}',
            "What keeps it awake now",
            match &self.requests {
                None => "Windows says so only to an administrator",
                Some(v) if v.is_empty() => "Nothing",
                Some(_) => "",
            },
        );
        rows.push(awake.with(vec![button("Look", AWAKE)]));
        for r in self.requests.iter().flatten() {
            let mut sub = request_text(&r.what).to_string();
            if !r.why.is_empty() {
                sub = format!("{sub}: {}", r.why);
            }
            rows.push(Row::new('\u{E7BA}', &r.who, sub).tone(Tone::Warning));
        }

        let open = self.wakers.is_some();
        let label = if open { "Close" } else { "Show" };
        rows.push(
            Row::new(
                '\u{E962}',
                "What may wake it",
                "Keyboards, mice and network cards that can",
            )
            .with(vec![choice(label, open, WAKERS)]),
        );
        for (i, w) in self.wakers.iter().flatten().enumerate() {
            let sub = if w.may { "May wake the PC" } else { "" };
            rows.push(Row::new('\u{E88E}', &w.name, sub).switched(w.may, WAKER + i));
        }
        rows
    }

    fn battery_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for w in &self.batteries {
            let wh = |mwh: u32| f64::from(mwh) / 1000.0;
            let cycles = w.cycles.map(|c| format!(" \u{B7} charged {c} times"));
            let row = Row::new(
                '\u{E83F}',
                format!("The battery holds {}% of what it did when new", w.health()),
                format!(
                    "{:.1} of {:.1} Wh{}",
                    wh(w.full),
                    wh(w.designed),
                    cycles.unwrap_or_default()
                ),
            );
            rows.push(match w.health() {
                0..60 => row.tone(Tone::Warning),
                _ => row,
            });
        }
        rows.push(
            Row::new(
                '\u{E9F9}',
                "Battery report",
                "Windows' own, with how it was used: a web page in Documents",
            )
            .with(vec![button("Make one", REPORT)]),
        );
        rows
    }

    fn pick_file(what: Pick, title: &str, name: &str) -> Result<Option<std::path::PathBuf>, Note> {
        let picker = Picker {
            what,
            title: title.into(),
            filters: vec![("Power plans".into(), "*.pow".into())],
            name: name.into(),
            ..Default::default()
        };
        match filesapp::pick(&picker) {
            Ok(f) => Ok(f.into_iter().next()),
            Err(e) => Err(Some((format!("Can't choose a file: {e}"), true))),
        }
    }

    fn save_name(&mut self) -> Note {
        let name = self.name.get(0).trim().to_string();
        if name.is_empty() {
            return Some(("It needs a name.".into(), true));
        }
        let plan = self.plan()?.guid;
        let r = match self.naming.take()? {
            Naming::Rename => powerplan::rename(&plan, &name),
            Naming::Copy => powerplan::duplicate(&plan, &name).map(|_| ()),
        };
        self.name.clear();
        self.read();
        r.err().and_then(|e| failed("Not changed", e))
    }
}

impl Source for More {
    fn refresh(&mut self) {
        self.read();
        self.worker.run(|r| {
            r.send(Found::Batteries(powerplan::batteries()));
            r.send(Found::Woke(last_wake()));
        });
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    /// The numbers of what is clicked are [`crate::power_page::MORE`] more.
    fn groups(&mut self) -> Vec<Group> {
        let mut out = vec![Group::new("Sleeping and waking", self.sleep_rows())];
        if self.battery {
            out.push(Group::new("Battery", self.battery_rows()));
        }
        out.push(Group::new("This plan", self.plan_rows()));
        out.extend(self.setting_groups());
        for row in out.iter_mut().flat_map(|g| &mut g.rows) {
            let ids = row.buttons.iter_mut().map(|b| &mut b.id);
            let ids = ids.chain(row.field.as_mut().map(|f| &mut f.id));
            let ids = ids.chain(row.switch.as_mut().map(|s| &mut s.1));
            let ids = ids.chain(row.pick.as_mut().map(|p| &mut p.1));
            ids.for_each(|id| *id += crate::power_page::MORE);
        }
        out
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            id if id >= PICK => {
                let (side, c) = ((id - PICK) / 100, (id - PICK) % 100);
                return self.set(side == 1, c as u32);
            }
            id if id >= ITEM => self.open_item(id - ITEM),
            id if id >= WAKER => {
                let w = self.wakers.as_ref()?.get(id - WAKER)?.clone();
                let to = if w.may { "off" } else { "on" };
                self.worker.then({
                    let args = format!("--power waker {} {to}", elevated::quoted(&w.name));
                    move |r| {
                        r.send(Found::Done(as_administrator(&args, "Changed")));
                        r.send(Found::Wakers(powerplan::wakers()));
                    }
                });
            }
            id if id >= DELETE => {
                let plan = self.plans.get(id - DELETE)?.guid;
                if self.armed.click(id, win) {
                    let r = powerplan::delete(&plan);
                    self.read();
                    return r.err().and_then(|e| failed("It stays", e));
                }
            }
            NAME_IT | COPY => {
                let to = if id == COPY {
                    Naming::Copy
                } else {
                    Naming::Rename
                };
                let again = self.naming == Some(to);
                self.name.clear();
                self.naming = (!again).then_some(to);
                if !again {
                    let name = self.plan()?.name.clone();
                    self.name.text[0].0 = match to {
                        Naming::Rename => name,
                        Naming::Copy => format!("{name} 2"),
                    };
                    self.name.focus = Some(0);
                    self.finding = false;
                }
            }
            NAME => self.name.focus = Some(0),
            SAVE_NAME => return self.save_name(),
            CANCEL => {
                self.naming = None;
                self.name.clear();
            }
            EXPORT => {
                let plan = self.plan()?.clone();
                self.worker.then(move |r| {
                    let name = format!("{}.pow", plan.name);
                    let file = match Self::pick_file(Pick::Save, "Save the power plan", &name) {
                        Ok(Some(f)) => f.with_extension("pow"),
                        Ok(None) => return,
                        Err(n) => return r.send(Found::Done(n)),
                    };
                    r.send(Found::Done(match powerplan::export(&plan.guid, &file) {
                        Ok(()) => Some((format!("Saved as {}", file.display()), false)),
                        Err(e) => failed("It was not saved", e),
                    }));
                });
            }
            IMPORT => self.worker.then(|r| {
                let file = match Self::pick_file(Pick::File, "Power plan", "") {
                    Ok(Some(f)) => f,
                    Ok(None) => return,
                    Err(n) => return r.send(Found::Done(n)),
                };
                r.send(Found::Done(match powerplan::import(&file) {
                    Ok(_) => Some(("The plan is among the others now".into(), false)),
                    Err(e) => failed("It is not a plan Windows takes", e),
                }));
            }),
            ULTIMATE => {
                let r = powerplan::ultimate();
                self.read();
                return match r {
                    Ok(_) => Some(("It is among the others now".into(), false)),
                    Err(e) => failed("Windows doesn't have it", e),
                };
            }
            RESET => {
                let plan = self.plan()?.guid;
                if self.armed.click(id, win) {
                    let r = powerplan::reset(&plan);
                    self.read_settings();
                    return match r {
                        Ok(()) => Some(("The plan is as Windows made it".into(), false)),
                        Err(e) => failed("Not changed", e),
                    };
                }
            }
            ALL => {
                self.all = !self.all;
                self.item = None;
                self.find = TextBox::default();
                self.finding = self.all;
                self.name.focus = None;
                self.sections = None;
                self.read_settings();
            }
            HIDDEN => self.hidden = !self.hidden,
            FIND => {
                self.finding = true;
                self.values.focus = None;
                self.name.focus = None;
            }
            HIBERNATE => {
                let to = if self.can.hibernate { "off" } else { "on" };
                self.admin("hibernate", to, "", "Changed");
            }
            FAST => {
                let to = if self.fast == Some(true) { "off" } else { "on" };
                self.admin("fast", to, "", "Counts the next time the PC shuts down");
            }
            AWAKE => self.worker.then(|r| {
                // Asked as an administrator, which answers through a pipe.
                let said = elevated::ask(|pipe| format!("--power requests {pipe} \"\""));
                r.send(match said {
                    Ok(t) => Found::Requests(powerplan::parse_requests(&t)),
                    Err(e) if elevated::cancelled(&e) => Found::Done(None),
                    Err(e) => Found::Done(failed("Windows doesn't say", e)),
                });
            }),
            WAKERS => match self.wakers.take() {
                Some(_) => {}
                None => self
                    .worker
                    .then(|r| r.send(Found::Wakers(powerplan::wakers()))),
            },
            REPORT => self.worker.then(|r| r.send(Found::Done(report()))),
            SET => return self.set_written(),
            id if (VALUE..VALUE + 2).contains(&id) => {
                self.values.focus = Some(id - VALUE);
                self.finding = false;
                self.name.focus = None;
            }
            _ => {}
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        if self.name.focus.is_some() {
            return match self.name.typed(c) {
                Typed::Nothing => None,
                Typed::Done => Some(self.save_name()),
                Typed::Left => {
                    self.naming = None;
                    Some(None)
                }
                Typed::Changed => Some(None),
            };
        }
        if self.values.focus.is_some() {
            return match self.values.typed(c) {
                Typed::Nothing => None,
                Typed::Done => Some(self.set_written()),
                Typed::Left => {
                    self.item = None;
                    Some(None)
                }
                Typed::Changed => Some(None),
            };
        }
        if self.all && self.finding {
            if c == '\u{1b}' {
                self.find = TextBox::default();
                return Some(None);
            }
            self.item = None;
            return self.find.type_char(c).then_some(None);
        }
        None
    }

    fn pasted(&mut self, text: &str) {
        if self.name.focus.is_some() {
            self.name.pasted(text);
        } else if self.values.focus.is_some() {
            self.values.pasted(text);
        } else if self.all && self.finding {
            self.find.paste(text);
        }
    }
}

/// Makes Windows' battery report and opens it.
fn report() -> Note {
    use crow_win32::files::{Known, known_folder};
    let folder = known_folder(Known::Documents)?;
    let file = Path::new(&folder).join("Battery report.html");
    let path = elevated::quoted(&file.to_string_lossy());
    let tool = elevated::system32("powercfg.exe");
    let done = elevated::quietly(&tool, &format!("/batteryreport /output {path}"))
        .and_then(elevated::error_of)
        .and_then(|()| crow_win32::shell::open(&file.to_string_lossy()));
    match done {
        Ok(()) => Some((format!("It is {}", file.display()), false)),
        Err(e) => failed("Windows made none", e),
    }
}

/// `--power WHAT A B`, run elevated: the exit code.
pub fn command(what: &str, a: &str, b: &str) -> u32 {
    let on = |v: &str| v == "on";
    let r = match what {
        "hibernate" => {
            let args = if on(a) {
                "/hibernate on"
            } else {
                "/hibernate off"
            };
            match elevated::quietly(&elevated::system32("powercfg.exe"), args) {
                Ok(0) => Ok(()),
                Ok(_) => return 31, // ERROR_GEN_FAILURE
                Err(e) => Err(e),
            }
        }
        "fast" => powerplan::set_fast_startup(on(a)),
        "waker" => powerplan::set_waker(a, on(b)),
        "hide" => match crate::plan_model::hide_command(a, on(b)) {
            Some(r) => r,
            None => return 87,
        },
        "requests" => {
            let done = powerplan::requests().and_then(|text| elevated::answer(a, &text));
            return if done.is_ok() { 0 } else { 31 };
        }
        _ => return 87, // ERROR_INVALID_PARAMETER
    };
    elevated::code_of(&r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_is_typed() {
        assert_eq!(typed_value("10 min", "Seconds"), Some(600));
        assert_eq!(typed_value("2h", "Seconds"), Some(7200));
        assert_eq!(typed_value("Never", "Seconds"), Some(0));
        assert_eq!(typed_value("45", "Seconds"), Some(45));
        assert_eq!(typed_value("x", "Seconds"), None);
        assert_eq!(typed_value("80%", "%"), Some(80));
        assert_eq!(typed_value("-1", "%"), None);
        assert_eq!(typed_value("1.5", "%"), None);
        for (v, unit) in [
            (200, "milliseconds"),
            (3, "Time check intervals"),
            (0, "MHz"),
        ] {
            assert_eq!(typed_value(&shown(v, unit), unit), Some(v), "{unit}");
        }
        // What is shown can be typed.
        for v in [0, 60, 90, 600, 7200, 86_400, u32::MAX] {
            let text = shown(v, "Seconds");
            assert_eq!(typed_value(&text, "Seconds"), Some(v), "{text}");
        }
    }

    #[test]
    fn finds_the_wake_source() {
        let m = "The system has returned from a low power state.\r\n\r\nSleep Time: 1\r\n\
                 Wake Time: 2\r\n\r\nWake Source: Device -HID-compliant mouse\r\n";
        assert_eq!(wake_source(m), Some("Device -HID-compliant mouse"));
        assert_eq!(wake_source(""), None);
        assert_eq!(command("x", "", ""), 87);
    }
}
