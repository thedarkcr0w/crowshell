//! Settings > Fans: every fan with its speed; groups of them with names of the user's; and
//! what all of them, a group or a fan does: what the BIOS or the graphics driver decides, a
//! fixed speed, or a curve over a temperature, drawn and dragged on the page.
//!
//! A thread reads the speeds, only while the page is seen. No fan is set from here: changes
//! are saved, and the fans' own process (`crow_fans::worker`) does what they say.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_fans::backend::{self, Backend};
use crow_fans::config::tidy;
use crow_fans::curve::{DEGREES, Preset};
use crow_fans::{Can, Config, Curve, FLOOR, Fan, Need, Now, Plan, Response, Temp, worker};
use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::CARD;
use crow_theme::{ACCENT, FAINT, FONT, MUTED, TEXT};
use crow_win32::{Win, elevation, procs};

use crate::page::{
    Armed, Button, Form, Group, ListPage, Note, Page, Reply, Row, Slider, Source, Stop, Tone,
    Typed, Worker, as_administrator, button, choice, primary, reply,
};

const TICK_MS: u32 = 2000;
/// A process that was just started reads the settings by itself.
const STARTING: Duration = Duration::from_secs(3);

// What can be clicked: ACTS for each scope (0 all fans, then the groups, then the fans).
const ACTS: usize = 32;
const FOLLOW: usize = 0;
const AUTOMATIC: usize = 1;
const FIXED: usize = 2;
const CURVE: usize = 3;
const EDIT: usize = 4;
const SPEED: usize = 5;
const CHANGE: usize = 6;
const CHOOSE: usize = 7;
const PRESETS: usize = 8;
const RESPONSES: usize = 12;
const NAME: usize = 16;
const SAVE: usize = 17;
const HIDE: usize = 18;
const STOPS: usize = 19;
const DELETE: usize = 20;
/// Follow temperature `i`.
const TEMP: usize = 1 << 16;
/// Put the fan into group `i - 1`, or (0) none.
const PUT: usize = 1 << 17;
/// Fan `i` in or out of the group.
const MEMBER: usize = 1 << 18;
const HELP: usize = 1 << 19;
/// Show fan `i` again.
const SHOW: usize = 1 << 20;
const SWITCH: usize = 1 << 21;
const LOOK: usize = SWITCH + 1;
const NEW: usize = SWITCH + 2;
const ADD: usize = SWITCH + 3;
const ALLOW: usize = SWITCH + 4;
/// The fans on the board too.
const BOARD: usize = SWITCH + 5;
/// Choose PawnIO's module.
const MODULE: usize = SWITCH + 6;

const FAN: char = '\u{E9F3}';
const GROUP: char = '\u{E80A}';
const SPEED_GLYPH: char = '\u{EC4A}';
const CURVE_GLYPH: char = '\u{E9D2}';
const HEAT: char = '\u{E9CA}';

/// Programs that set fans too.
const RIVALS: [(&str, &str); 4] = [
    ("fancontrol.exe", "FanControl"),
    ("argusmonitor.exe", "Argus Monitor"),
    ("speedfan.exe", "SpeedFan"),
    ("msiafterburner.exe", "MSI Afterburner"),
];

/// What was read.
#[derive(Clone, Default)]
struct Seen {
    fans: Vec<(Fan, Now)>,
    temps: Vec<Temp>,
    needs: Vec<Need>,
    /// Nothing has to be installed for the board's fans.
    firmware: bool,
    /// Of a fan, what is wrong with it.
    troubles: Vec<(String, String)>,
    /// Another program that sets fans.
    rival: Option<&'static str>,
}

struct Found {
    backends: Vec<Box<dyn Backend>>,
    needs: Vec<Need>,
    firmware: bool,
    rival: Option<&'static str>,
}

fn find() -> Found {
    let f = backend::find(Config::load().board);
    let running = procs::snapshot().unwrap_or_default();
    let runs = |exe: &str| running.iter().any(|p| p.exe.eq_ignore_ascii_case(exe));
    Found {
        backends: f.backends,
        needs: f.needs,
        firmware: f.firmware,
        rival: RIVALS.iter().find(|r| runs(r.0)).map(|r| r.1),
    }
}

fn read(f: &mut Found) -> Seen {
    let mut seen = Seen {
        needs: f.needs.clone(),
        firmware: f.firmware,
        rival: f.rival,
        troubles: worker::troubles(),
        ..Seen::default()
    };
    for b in &mut f.backends {
        let r = b.read().unwrap_or_default();
        let nows = r.fans.into_iter().chain(std::iter::repeat(Now::default()));
        let mut fans: Vec<(Fan, Now)> = b.fans().iter().cloned().zip(nows).collect();
        // The chips on a board have them in another order.
        fans.sort_by_cached_key(|f| by_name(&f.0.name));
        seen.fans.extend(fans);
        seen.temps.extend(r.temps);
    }
    seen
}

/// What sorts names with numbers in them: "Fan 10" comes after "Fan 9".
fn by_name(name: &str) -> String {
    let mut key = String::new();
    let mut number = String::new();
    for c in name.to_lowercase().chars().chain(['\0']) {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        if !number.is_empty() {
            key.push_str(&format!("{number:0>8}"));
            number.clear();
        }
        key.push(c);
    }
    key
}

enum Ask {
    Read,
    /// Look for fans again first.
    Find,
}

/// The thread that reads, until this is dropped.
struct Reader {
    ask: Sender<Ask>,
    news: Receiver<Seen>,
    /// It has not answered yet.
    busy: bool,
}

impl Reader {
    fn start(win: Win) -> Option<Self> {
        let (reply, news): (Reply<Seen>, _) = reply(Some(win));
        let (ask, asked) = channel();
        std::thread::Builder::new()
            .name("fans".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                let mut found = find();
                loop {
                    reply.send(read(&mut found));
                    match asked.recv() {
                        Ok(Ask::Read) => {}
                        Ok(Ask::Find) => found = find(),
                        Err(_) => return, // the page is gone
                    }
                }
            })
            .ok()?;
        Some(Self {
            ask,
            news,
            busy: true,
        })
    }

    fn ask(&mut self, what: Ask) {
        if !self.busy || matches!(what, Ask::Find) {
            self.busy = self.ask.send(what).is_ok();
        }
    }
}

/// What something is set for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Scope {
    All,
    Group(usize),
    Fan(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Open {
    #[default]
    Nothing,
    /// Name, group and so on.
    Edit(Scope),
    /// The curve, and whether a temperature for it is chosen.
    Curve(Scope, bool),
}

struct Fans {
    win: Option<Win>,
    config: Config,
    seen: Option<Seen>,
    reader: Option<Reader>,
    open: Open,
    /// The name being changed, and that of a new group.
    form: Form<2>,
    armed: Armed,
    /// When the worker was started from here.
    started: Option<Instant>,
    admin: Worker<Note>,
    /// Nothing is saved (a picture of the page, a test).
    demo: bool,
}

impl Fans {
    fn new(win: Option<Win>) -> Self {
        Self {
            win,
            config: Config::load(),
            seen: None,
            reader: None,
            open: Open::Nothing,
            form: Form::default(),
            armed: Armed::default(),
            started: None,
            admin: Worker::new(win),
            demo: false,
        }
    }

    fn fans(&self) -> &[(Fan, Now)] {
        self.seen.as_ref().map_or(&[], |s| &s.fans)
    }

    fn temps(&self) -> &[Temp] {
        self.seen.as_ref().map_or(&[], |s| &s.temps)
    }

    fn fan(&self, id: &str) -> Option<&(Fan, Now)> {
        self.fans().iter().find(|f| f.0.id == id)
    }

    fn scopes(&self) -> Vec<Scope> {
        let groups = (0..self.config.groups.len()).map(Scope::Group);
        let fans = self.fans().iter().map(|f| Scope::Fan(f.0.id.clone()));
        std::iter::once(Scope::All)
            .chain(groups)
            .chain(fans)
            .collect()
    }

    /// What is set for a scope; `None`: what the one above it does.
    fn plan(&self, s: &Scope) -> Option<Plan> {
        match s {
            Scope::All => Some(self.config.all.clone()),
            Scope::Group(g) => self.config.groups.get(*g)?.plan.clone(),
            Scope::Fan(id) => self.config.own(id).plan,
        }
    }

    fn set_plan(&mut self, s: &Scope, plan: Option<Plan>) {
        match s {
            Scope::All => self.config.all = plan.unwrap_or_default(),
            Scope::Group(g) => {
                if let Some(g) = self.config.groups.get_mut(*g) {
                    g.plan = plan;
                }
            }
            Scope::Fan(id) => self.config.change(id, |f| f.plan = plan),
        }
    }

    fn curve(&self, s: &Scope) -> Option<Curve> {
        match self.plan(s) {
            Some(Plan::Curve(c)) => Some(c),
            _ => None,
        }
    }

    fn change_curve(&mut self, f: impl FnOnce(&mut Curve)) {
        let Open::Curve(s, _) = self.open.clone() else {
            return;
        };
        if let Some(mut c) = self.curve(&s) {
            f(&mut c);
            self.set_plan(&s, Some(Plan::Curve(c)));
        }
    }

    /// The slowest a scope can be set to. Each fan of several keeps to its own.
    fn floor(&self, s: &Scope) -> u8 {
        match s {
            Scope::Fan(id) => match self.fan(id) {
                Some((f, _)) if f.may_stop && self.config.own(id).stops => 0,
                Some((f, _)) => f.floor,
                None => FLOOR,
            },
            _ => FLOOR,
        }
    }

    /// The fans a scope is about.
    fn fans_of(&self, s: &Scope) -> Vec<&(Fan, Now)> {
        let within = |f: &&(Fan, Now)| match s {
            Scope::All => true,
            Scope::Group(g) => self.config.group(&f.0.id) == Some(*g),
            Scope::Fan(id) => f.0.id == *id,
        };
        self.fans().iter().filter(within).collect()
    }

    /// A speed to begin with: what the fans run at now.
    fn speed_now(&self, s: &Scope) -> u8 {
        let all: Vec<u32> = self
            .fans_of(s)
            .iter()
            .filter_map(|f| f.1.percent.map(u32::from))
            .collect();
        match all.len() as u32 {
            0 => 50,
            n => ((all.iter().sum::<u32>() / n) as u8).clamp(self.floor(s), 100),
        }
    }

    /// The temperature a new curve follows: the graphics card's for its own fans, the
    /// processor's for others, or whatever can be read.
    fn heat_for(&self, s: &Scope) -> Option<String> {
        let live = || self.temps().iter().filter(|t| t.value.is_some());
        let named = |words: &[&str]| {
            live()
                .find(|t| {
                    let n = t.name.to_lowercase();
                    words.iter().any(|w| n.contains(w))
                })
                .map(|t| t.id.clone())
        };
        let of = self.fans_of(s);
        let gpu = !of.is_empty() && of.iter().all(|f| f.0.id.starts_with("gpu"));
        let cpu = || named(&["tctl", "tdie", "cpu"]);
        let card = || {
            live()
                .find(|t| t.id.ends_with("-core"))
                .map(|t| t.id.clone())
        };
        let first = if gpu { card() } else { cpu() };
        first
            .or_else(cpu)
            .or_else(card)
            .or_else(|| live().next().map(|t| t.id.clone()))
    }

    /// Saves and has the worker do it.
    fn apply(&mut self) -> Note {
        if self.demo {
            return None;
        }
        if let Err(e) = self.config.save() {
            return Some((format!("Can't save: {e}"), true));
        }
        let starting = self.started.is_some_and(|t| t.elapsed() < STARTING);
        if worker::tell() || starting || !self.config.wants() {
            return None;
        }
        self.started = Some(Instant::now());
        let program = std::env::current_exe().unwrap_or_default();
        worker::start(&program.to_string_lossy())
            .err()
            .map(|e| (format!("Can't start it: {}", e.message()), true))
    }

    fn choose(&mut self, s: &Scope, what: usize) -> Note {
        let now = self.plan(s);
        let plan = match (what, now) {
            (FOLLOW, _) => None,
            (AUTOMATIC, _) => Some(Plan::Automatic),
            (FIXED, Some(Plan::Fixed(p))) => Some(Plan::Fixed(p)),
            (FIXED, _) => Some(Plan::Fixed(self.speed_now(s))),
            (_, Some(Plan::Curve(c))) => Some(Plan::Curve(c)),
            _ => {
                let Some(heat) = self.heat_for(s) else {
                    return Some((
                        "A curve needs a temperature, and none can be read now".into(),
                        true,
                    ));
                };
                Some(Plan::Curve(Curve::new(&heat, Preset::Balanced)))
            }
        };
        // Choosing something is asking for it.
        self.config.on |= plan.as_ref().is_some_and(|p| *p != Plan::Automatic);
        self.open = match &plan {
            Some(Plan::Curve(_)) => Open::Curve(s.clone(), false),
            _ => Open::Nothing,
        };
        self.set_plan(s, plan);
        self.apply()
    }

    fn rename(&mut self) -> Note {
        let Open::Edit(s) = self.open.clone() else {
            return None;
        };
        let name = tidy(self.form.get(0));
        match &s {
            Scope::All => {}
            Scope::Group(g) => match (name, self.config.groups.get_mut(*g)) {
                (Some(n), Some(g)) => g.name = n,
                _ => return Some(("A group needs a name".into(), true)),
            },
            // Its own name, or none: what it was called first.
            Scope::Fan(id) => {
                let first = self.fan(id).map(|f| f.0.name.clone());
                let name = name.filter(|n| Some(n) != first.as_ref());
                self.config.change(id, |f| f.name = name);
            }
        }
        self.form.focus = None;
        self.apply()
    }

    fn add_group(&mut self) -> Note {
        match self.config.add_group(self.form.get(1)) {
            Some(g) => {
                self.form.clear();
                self.edit(Scope::Group(g));
                self.apply()
            }
            None => {
                self.form.focus = Some(1);
                Some(("Type a name for the group first".into(), false))
            }
        }
    }

    fn edit(&mut self, s: Scope) {
        self.form.clear();
        self.form.text[0].0 = match &s {
            Scope::All => String::new(),
            Scope::Group(g) => self
                .config
                .groups
                .get(*g)
                .map(|g| g.name.clone())
                .unwrap_or_default(),
            Scope::Fan(id) => self
                .fan(id)
                .map(|f| self.config.name(&f.0))
                .unwrap_or_default(),
        };
        self.open = Open::Edit(s);
    }

    // What is shown.

    fn kind_buttons(&self, s: &Scope, base: usize) -> Vec<Button> {
        let plan = self.plan(s);
        let mut out = Vec::new();
        let follow = match s {
            Scope::All => None,
            Scope::Group(_) => Some("As all fans"),
            Scope::Fan(id) => Some(match self.config.group(id) {
                Some(_) => "As its group",
                None => "As all fans",
            }),
        };
        out.extend(follow.map(|f| choice(f, plan.is_none(), base + FOLLOW)));
        let is = |k: usize| {
            matches!(
                (&plan, k),
                (Some(Plan::Automatic), AUTOMATIC)
                    | (Some(Plan::Fixed(_)), FIXED)
                    | (Some(Plan::Curve(_)), CURVE)
            )
        };
        for (k, label) in [(AUTOMATIC, "Automatic"), (FIXED, "Fixed"), (CURVE, "Curve")] {
            out.push(choice(label, is(k), base + k));
        }
        out
    }

    fn edit_button(&self, s: &Scope, base: usize) -> Button {
        let open = self.open == Open::Edit(s.clone());
        choice(if open { "Done" } else { "Edit" }, open, base + EDIT)
    }

    /// The rows under a scope's: its speed, or its curve.
    fn plan_rows(&self, s: &Scope, base: usize, out: &mut Vec<Row>) {
        match self.plan(s) {
            Some(Plan::Fixed(p)) => {
                let floor = self.floor(s);
                let sub = match s {
                    Scope::Fan(_) if floor == 0 => "It may stand still".into(),
                    Scope::Fan(_) => format!("At least {floor}%, so that it keeps turning"),
                    _ => format!("At least {floor}%; some fans need more and get it"),
                };
                let span = f32::from(100 - floor);
                let value = f32::from(p.saturating_sub(floor)) / span;
                let shown = p.max(floor);
                out.push(Row::new(SPEED_GLYPH, "Speed", sub).slider(Slider {
                    w: 260.0,
                    ..Slider::new(value, format!("{shown}%"), base + SPEED)
                }));
            }
            Some(Plan::Curve(c)) => {
                let t = self.temps().iter().find(|t| t.id == c.source);
                let name = t.map_or("a temperature that isn't there", |t| t.name.as_str());
                let (sub, tone) = match t.and_then(|t| t.value) {
                    Some(v) => (
                        format!("{name}, {v:.0} °C now: {:.0}%", c.at(v)),
                        Tone::Plain,
                    ),
                    None => (
                        format!("{name}, which can't be read: automatic until it can"),
                        Tone::Warning,
                    ),
                };
                let open = matches!(&self.open, Open::Curve(o, _) if o == s);
                let label = if open { "Done" } else { "Change the curve" };
                out.push(
                    Row::new(CURVE_GLYPH, "Follows", sub)
                        .tone(tone)
                        .with(vec![choice(label, open, base + CHANGE)]),
                );
                if open {
                    self.curve_rows(&c, base, out);
                }
            }
            _ => {}
        }
    }

    fn curve_rows(&self, c: &Curve, base: usize, out: &mut Vec<Row>) {
        out.push(Row::room(GRAPH_H));
        let presets = Preset::ALL.into_iter().enumerate();
        out.push(
            Row::new(
                SPEED_GLYPH,
                "Ready-made curves",
                "Or drag the points; click beside them for another, drag one out to remove it",
            )
            .with(
                presets
                    .map(|(i, p)| choice(p.label(), c.preset() == Some(p), base + PRESETS + i))
                    .collect(),
            ),
        );
        let responses = Response::ALL.into_iter().enumerate();
        out.push(
            Row::new(
                '\u{E823}',
                "Follows the heat",
                format!(
                    "Slows down once it is {:.0} degrees cooler",
                    c.response.hysteresis()
                ),
            )
            .with(
                responses
                    .map(|(i, r)| choice(r.label(), c.response == r, base + RESPONSES + i))
                    .collect(),
            ),
        );
        let choosing = matches!(self.open, Open::Curve(_, true));
        let name = self.temps().iter().find(|t| t.id == c.source);
        out.push(
            Row::new(
                HEAT,
                "Temperature",
                name.map_or_else(|| c.source.clone(), |t| t.name.clone()),
            )
            .with(vec![choice("Choose", choosing, base + CHOOSE)]),
        );
        if choosing {
            for (i, t) in self.temps().iter().enumerate() {
                let v = t
                    .value
                    .map_or_else(|| "can't be read now".into(), |v| format!("{v:.0} °C"));
                let title = format!("{}: {v}", t.name);
                out.push(Row::pick(title, t.id == c.source, TEMP + i));
            }
        }
    }

    fn name_row(&self, base: usize, hint: &str) -> Row {
        Row::new('\u{E8AC}', "Name", "")
            .field(self.form.field(0, hint, base + NAME, 260.0))
            .with(vec![button("Save", base + SAVE)])
    }

    fn fan_rows(&self, fan: &Fan, now: &Now, base: usize, out: &mut Vec<Row>) {
        let s = Scope::Fan(fan.id.clone());
        let trouble = self
            .seen
            .iter()
            .flat_map(|s| &s.troubles)
            .find(|t| t.0 == fan.id);
        let mut sub = speed_text(now);
        let mut tone = Tone::Plain;
        match (&fan.can, trouble) {
            (_, Some((_, t))) => {
                sub = format!("{sub} \u{B7} {t}");
                tone = Tone::Warning;
            }
            (Can::Yes, _) => sub = format!("{sub} \u{B7} {}", fan.via),
            (Can::Admin, _) => {
                sub = format!("{sub} \u{B7} only an administrator may set it");
            }
            (Can::No(why), _) => sub = format!("{sub} \u{B7} {why}"),
        }
        let mut buttons = match fan.can {
            Can::No(_) => Vec::new(),
            _ => self.kind_buttons(&s, base),
        };
        buttons.push(self.edit_button(&s, base));
        out.push(
            Row::new(FAN, self.config.name(fan), sub)
                .tone(tone)
                .with(buttons),
        );
        if fan.can == Can::Yes {
            self.plan_rows(&s, base, out);
        }
        if self.open == Open::Edit(s) {
            let own = self.config.own(&fan.id);
            out.push(self.name_row(base, &fan.name));
            let group = self.config.group(&fan.id);
            if !self.config.groups.is_empty() {
                out.push(Row::pick("In no group", group.is_none(), PUT));
            }
            for (i, g) in self.config.groups.iter().enumerate() {
                let title = format!("In the group {}", g.name);
                out.push(Row::pick(title, group == Some(i), PUT + 1 + i));
            }
            if fan.may_stop {
                let sub = match own.stops {
                    true => "A speed of 0% is allowed for it",
                    false => "It can, says its driver. Click twice to allow a speed of 0%",
                };
                let id = base + STOPS;
                out.push(Row::new('\u{E71A}', "Let it stand still", sub).with(vec![
                    match own.stops {
                        true => button("Don't allow", id),
                        false => self.armed.button("Allow", id),
                    },
                ]));
            }
            out.push(
                Row::new(
                    '\u{ED1A}',
                    "Hide it",
                    "For a header that nothing is connected to; it is kept at the end of the page",
                )
                .with(vec![button("Hide", base + HIDE)]),
            );
        }
    }

    fn group_rows(&self, i: usize, base: usize, out: &mut Vec<Row>) {
        let s = Scope::Group(i);
        let g = &self.config.groups[i];
        let fans = self.fans_of(&s);
        let sub = match fans.len() {
            0 => "No fans in it yet: put some in with Edit".into(),
            n => {
                let count = if n == 1 {
                    "1 fan".into()
                } else {
                    format!("{n} fans")
                };
                format!("{count} \u{B7} {}", speed_text(&average(&fans)))
            }
        };
        let mut buttons = self.kind_buttons(&s, base);
        buttons.push(self.edit_button(&s, base));
        out.push(Row::new(GROUP, g.name.clone(), sub).with(buttons));
        self.plan_rows(&s, base, out);
        if self.open == Open::Edit(s) {
            out.push(self.name_row(base, "Front Intake"));
            for (k, (f, _)) in self.fans().iter().enumerate() {
                if self.config.own(&f.id).hidden {
                    continue;
                }
                let name = self.config.name(f);
                let title = match self.config.group(&f.id) {
                    Some(of) if of == i => format!("{name}: in this group"),
                    Some(of) => format!("{name}: in {}", self.config.groups[of].name),
                    None => name,
                };
                let inside = self.config.group(&f.id) == Some(i);
                out.push(Row::pick(title, inside, MEMBER + k));
            }
            out.push(
                Row::new(
                    '\u{E74D}',
                    "Delete the group",
                    "Its fans do what all fans do again",
                )
                .with(vec![self.armed.button("Delete", base + DELETE)]),
            );
        }
    }

    fn top(&self) -> Vec<Row> {
        let on = self.config.on;
        let ours = self
            .fans()
            .iter()
            .filter(|f| f.0.can == Can::Yes && self.config.plan(&f.0.id) != Plan::Automatic)
            .count();
        let sub = match (on, ours) {
            (false, _) => "Off: the BIOS and the graphics driver decide".into(),
            (_, 0) => {
                "On, and every fan is automatic: the BIOS and the graphics driver decide".into()
            }
            (_, 1) => "On: CrowShell sets 1 fan".into(),
            (_, n) => format!("On: CrowShell sets {n} fans"),
        };
        let mut rows = vec![Row::new(SPEED_GLYPH, "Fan control", sub).switched(on, SWITCH)];
        let Some(seen) = &self.seen else {
            rows.push(Row::new(FAN, "Looking for fans\u{2026}", ""));
            return rows;
        };
        if let Some((_, t)) = seen
            .troubles
            .iter()
            .find(|t| t.1 == crow_fans::keeper::HOT_TEXT)
        {
            rows.push(Row::new(HEAT, "Something is very hot", t.clone()).tone(Tone::Danger));
        }
        if let Some(r) = seen.rival {
            rows.push(
                Row::new(
                    '\u{E783}',
                    format!("{r} is running"),
                    "It may set fans too. Two programs that set the same fan get in each other's way",
                )
                .tone(Tone::Warning),
            );
        }
        if seen.fans.iter().any(|f| f.0.can == Can::Admin) && !elevation::elevated() {
            rows.push(
                Row::new(
                    '\u{E83D}',
                    "Only an administrator may set fans",
                    "Until the PC starts again; CrowShell itself runs without those rights",
                )
                .with(vec![primary("Allow", ALLOW)]),
            );
        }
        if on {
            rows.push(self.all_row());
            self.plan_rows(&Scope::All, 0, &mut rows);
        }
        rows
    }

    fn all_row(&self) -> Row {
        let sub = match &self.config.all {
            Plan::Automatic => "The BIOS and the graphics driver decide",
            Plan::Fixed(_) => "One speed, for fans and groups that have nothing of their own",
            Plan::Curve(_) => "One curve, for fans and groups that have nothing of their own",
        };
        Row::new(FAN, "All fans", sub).with(self.kind_buttons(&Scope::All, 0))
    }

    /// What would make more fans work.
    fn needs(&self) -> Vec<Row> {
        let Some(seen) = &self.seen else {
            return Vec::new();
        };
        if seen.firmware {
            return Vec::new();
        }
        let board = self.config.board;
        let sub = match (board, seen.needs.is_empty()) {
            (false, _) => "This board needs a driver for them that you install yourself",
            (true, true) => "On: the ones that were found are in the list",
            (true, false) => "One more thing is needed for them",
        };
        let mut rows = vec![Row::new(FAN, "Case and CPU fans", sub).switched(board, BOARD)];
        if !board {
            return rows;
        }
        for (i, n) in seen.needs.iter().enumerate() {
            let mut row = Row::new('\u{E946}', n.title.clone(), n.text.clone());
            let mut buttons = Vec::new();
            if let Some((label, _)) = n.help {
                buttons.push(button(label, HELP + i));
            }
            if n.title.contains("LpcIO") {
                buttons.push(button("Choose the file", MODULE));
            }
            if !buttons.is_empty() {
                row = row.with(buttons);
            }
            rows.push(row);
        }
        if !seen.needs.is_empty() {
            rows.push(Row::new(
                '\u{E946}',
                "Or use LibreHardwareMonitor",
                "While it runs with Options > Remote web server > Run, its fans show up here too",
            ));
        }
        rows
    }
}

/// Has the user choose PawnIO's module and puts it where it belongs. Worker threads only.
fn add_module() -> Note {
    let kinds = [("PawnIO modules", "LpcIO.bin")];
    let file = crow_win32::pick::open(None, &kinds, None, false).pop()?;
    if !file
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("LpcIO.bin"))
    {
        return Some(("That isn't LpcIO.bin".into(), true));
    }
    let folder = crow_win32::pawnio::module_folder()?;
    Some(match std::fs::copy(&file, folder.join("LpcIO.bin")) {
        Ok(_) => ("LpcIO is added: click Look again".into(), false),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => (
            format!(
                "Only an administrator may: copy it into {} yourself",
                folder.display()
            ),
            true,
        ),
        Err(e) => (format!("Can't copy it: {e}"), true),
    })
}

/// "1,240 rpm · 45 %"
fn speed_text(now: &Now) -> String {
    let rpm = match now.rpm {
        None => "No speed".into(),
        Some(0) => "Standing still, or nothing is connected".into(),
        Some(n) if n >= 1000 => format!("{},{:03} rpm", n / 1000, n % 1000),
        Some(n) => format!("{n} rpm"),
    };
    match now.percent {
        Some(p) => format!("{rpm} \u{B7} {p}%"),
        None => rpm,
    }
}

/// What several fans do on average; those that don't turn are left out.
fn average(fans: &[&(Fan, Now)]) -> Now {
    let mean = |v: Vec<u32>| match v.len() as u32 {
        0 => None,
        n => Some(v.iter().sum::<u32>() / n),
    };
    let turning = || fans.iter().map(|f| &f.1);
    let rpm: Vec<u32> = turning().filter_map(|n| n.rpm).collect();
    let still = !rpm.is_empty() && rpm.iter().all(|r| *r == 0);
    Now {
        rpm: match still {
            true => Some(0),
            false => mean(rpm.into_iter().filter(|r| *r > 0).collect()),
        },
        percent: mean(turning().filter_map(|n| n.percent.map(u32::from)).collect())
            .map(|p| p as u8),
        manual: None,
    }
}

impl Source for Fans {
    fn window(&mut self, win: Win) {
        self.win = Some(win);
        self.admin.set_window(win);
        self.reader = Reader::start(win);
        win.set_timer(crate::TIMER_PAGE, TICK_MS);
    }

    fn refresh(&mut self) {
        // Not while something is dragged or typed.
        if self.form.focus.is_none() {
            self.config = Config::load();
        }
        if let Some(w) = self.win {
            w.set_timer(crate::TIMER_PAGE, TICK_MS);
        }
    }

    fn ticking(&self) -> bool {
        // Nobody looks: until the window is back ([`Source::refresh`]).
        self.win.is_some_and(|w| !w.hwnd().is_minimized())
    }

    fn tick(&mut self) -> Note {
        if let Some(r) = &mut self.reader {
            r.ask(Ask::Read);
        }
        None
    }

    fn woke(&mut self) -> Note {
        if let Some(r) = &mut self.reader {
            while let Ok(s) = r.news.try_recv() {
                r.busy = false;
                self.seen = Some(s);
            }
        }
        self.admin.take().into_iter().flatten().last()
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut out = vec![Group::new("", self.top())];
        let Some(seen) = &self.seen else {
            return out;
        };
        if !self.config.on {
            let rows: Vec<Row> = seen
                .fans
                .iter()
                .filter(|(f, _)| !self.config.own(&f.id).hidden)
                .map(|(f, now)| Row::new(FAN, self.config.name(f), speed_text(now)))
                .collect();
            if !rows.is_empty() {
                out.push(Group::new("Fans", rows));
            }
            return out;
        }
        let groups = self.config.groups.len();
        let mut rows = Vec::new();
        for g in 0..groups {
            self.group_rows(g, (1 + g) * ACTS, &mut rows);
        }
        if !seen.fans.is_empty() {
            rows.push(
                Row::new('\u{E710}', "New group", "Fans that do the same")
                    .field(self.form.field(1, "Front Intake", NEW, 260.0))
                    .with(vec![button("Add", ADD)]),
            );
        }
        if !rows.is_empty() {
            out.push(Group::new("Groups", rows));
        }

        let mut rows = Vec::new();
        let hidden = |f: &Fan| self.config.own(&f.id).hidden;
        for (i, (fan, now)) in seen.fans.iter().enumerate() {
            if !hidden(fan) {
                self.fan_rows(fan, now, (1 + groups + i) * ACTS, &mut rows);
            }
        }
        if rows.is_empty() {
            let text = match seen.fans.is_empty() {
                true => "No fan can be read here",
                false => "All fans are hidden",
            };
            rows.push(Row::new(FAN, text, ""));
        }
        out.push(Group::new("Fans", rows));

        let mut rows = self.needs();
        if self.config.board || seen.firmware {
            rows.push(
                Row::new(
                    '\u{E72C}',
                    "Look again",
                    "After something was connected, installed or started",
                )
                .with(vec![button("Look again", LOOK)]),
            );
        }
        out.push(Group::new("More fans", rows).about(
            "Fan hubs with a USB cable of their own (Corsair, NZXT, Lian Li, Aquacomputer) are \
             set by their makers' programs. Fans are given back to the BIOS and the graphics \
             driver when the PC sleeps and when you sign out, and no fan goes below what keeps \
             it turning.",
        ));

        let rows: Vec<Row> = seen
            .fans
            .iter()
            .enumerate()
            .filter(|(_, f)| hidden(&f.0))
            .map(|(i, (fan, now))| {
                Row::new(FAN, self.config.name(fan), speed_text(now))
                    .with(vec![button("Show", SHOW + i)])
            })
            .collect();
        if !rows.is_empty() {
            out.push(Group::new("Hidden", rows));
        }
        out
    }

    fn slide(&mut self, id: usize, value: f32, done: bool) -> Note {
        let s = self.scopes().get(id / ACTS)?.clone();
        let floor = self.floor(&s);
        let p = f32::from(floor) + value * f32::from(100 - floor);
        self.set_plan(&s, Some(Plan::Fixed(p.round() as u8)));
        if done { self.apply() } else { None }
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        if !matches!(id, NEW) && id % ACTS != NAME {
            self.form.focus = None;
        }
        match id {
            SWITCH => {
                self.config.on = !self.config.on;
                return self.apply();
            }
            BOARD => {
                self.config.board = !self.config.board;
                let note = self.apply();
                if let Some(r) = &mut self.reader {
                    r.ask(Ask::Find);
                }
                return note;
            }
            MODULE => {
                self.admin.then(|r| {
                    if let Some(note) = add_module() {
                        r.send(Some(note));
                    }
                });
                return None;
            }
            LOOK => {
                if let Some(r) = &mut self.reader {
                    r.ask(Ask::Find);
                }
                return None;
            }
            NEW => {
                self.form.focus = Some(1);
                return None;
            }
            ADD => return self.add_group(),
            ALLOW => {
                self.admin.then(|r| {
                    r.send(as_administrator(START, "CrowShell may set fans now"));
                });
                return None;
            }
            id if id >= SWITCH => return None,
            id if id >= SHOW => {
                let fan = self.fans().get(id - SHOW)?.0.id.clone();
                self.config.change(&fan, |f| f.hidden = false);
                return self.apply();
            }
            id if id >= HELP => {
                let (_, page) = self.seen.as_ref()?.needs.get(id - HELP)?.help?;
                return crow_win32::shell::open(page)
                    .err()
                    .map(|e| (format!("Can't open it: {}", e.message()), true));
            }
            id if id >= MEMBER => {
                let Open::Edit(Scope::Group(g)) = self.open else {
                    return None;
                };
                let fan = self.fans().get(id - MEMBER)?.0.id.clone();
                let inside = self.config.group(&fan) == Some(g);
                self.config.put(&fan, (!inside).then_some(g));
                return self.apply();
            }
            id if id >= PUT => {
                let Open::Edit(Scope::Fan(fan)) = self.open.clone() else {
                    return None;
                };
                self.config.put(&fan, (id - PUT).checked_sub(1));
                return self.apply();
            }
            id if id >= TEMP => {
                let source = self.temps().get(id - TEMP)?.id.clone();
                self.change_curve(|c| c.source = source);
                if let Open::Curve(_, choosing) = &mut self.open {
                    *choosing = false;
                }
                return self.apply();
            }
            _ => {}
        }
        let s = self.scopes().get(id / ACTS)?.clone();
        match id % ACTS {
            what @ (FOLLOW | AUTOMATIC | FIXED | CURVE) => self.choose(&s, what),
            EDIT => {
                match self.open == Open::Edit(s.clone()) {
                    true => self.open = Open::Nothing,
                    false => self.edit(s),
                }
                None
            }
            CHANGE => {
                self.open = match &self.open {
                    Open::Curve(o, _) if *o == s => Open::Nothing,
                    _ => Open::Curve(s, false),
                };
                None
            }
            CHOOSE => {
                if let Open::Curve(_, choosing) = &mut self.open {
                    *choosing = !*choosing;
                }
                None
            }
            p if (PRESETS..PRESETS + Preset::ALL.len()).contains(&p) => {
                self.change_curve(|c| c.set_preset(Preset::ALL[p - PRESETS]));
                self.apply()
            }
            r if (RESPONSES..RESPONSES + Response::ALL.len()).contains(&r) => {
                self.change_curve(|c| c.response = Response::ALL[r - RESPONSES]);
                self.apply()
            }
            NAME => {
                self.form.focus = Some(0);
                None
            }
            SAVE => self.rename(),
            HIDE => {
                let Scope::Fan(fan) = &s else { return None };
                self.config.change(fan, |f| f.hidden = true);
                self.open = Open::Nothing;
                self.apply()
            }
            STOPS => {
                let Scope::Fan(fan) = &s else { return None };
                let on = self.config.own(fan).stops;
                if !on && !self.armed.click(id, win) {
                    return None;
                }
                self.config.change(fan, |f| f.stops = !on);
                self.apply()
            }
            DELETE => {
                let Scope::Group(g) = s else { return None };
                if !self.armed.click(id, win) {
                    return None;
                }
                self.config.groups.remove(g);
                self.open = Open::Nothing;
                self.apply()
            }
            _ => None,
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let at = self.form.focus?;
        // Two boxes that have nothing to do with each other.
        if c == '\t' {
            return Some(None);
        }
        match self.form.typed(c) {
            Typed::Done if at == 0 => Some(self.rename()),
            Typed::Done => Some(self.add_group()),
            _ => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}

/// The argument that starts the worker, run as an administrator ([`start_command`]).
pub const START: &str = "--fans-start";

/// `--fans-start`: the exit code.
pub fn start_command() -> u32 {
    worker::quit(); // one without the rights
    let r = crow_win32::elevated::this().and_then(|p| worker::start(&p));
    crow_win32::elevated::code_of(&r)
}

/// `--fans-list`: prints the fans and temperatures; only reads.
pub fn print() {
    let mut found = find();
    let seen = read(&mut found);
    let config = Config::load();
    for (f, n) in &seen.fans {
        println!("{} [{}]: {}", config.name(f), f.id, speed_text(n));
        println!(
            "    by {}, at least {}%, {:?}; {:?}",
            f.via,
            f.floor,
            f.can,
            config.plan(&f.id)
        );
    }
    for t in &seen.temps {
        println!("{} [{}]: {:?}", t.name, t.id, t.value);
    }
    for n in &seen.needs {
        println!("{}: {}", n.title, n.text);
    }
    for (id, t) in &seen.troubles {
        println!("{id}: {t}");
    }
}

// --- The curve --------------------------------------------------------------------------------

const GRAPH_H: f32 = 264.0;
/// How near a point the pointer takes hold of it.
const NEAR: f32 = 16.0;
/// How far out of the graph a point is dragged to remove it.
const OUT: f32 = 34.0;

/// Where a curve is drawn, in its room.
fn plot(room: Rect) -> Rect {
    Rect::new(room.x + 56.0, room.y + 22.0, room.w - 84.0, room.h - 62.0)
}

fn to_point(plot: Rect, (t, v): (f32, f32)) -> (f32, f32) {
    let (low, high) = (f32::from(*DEGREES.start()), f32::from(*DEGREES.end()));
    (
        plot.x + (t - low) / (high - low) * plot.w,
        plot.bottom() - v / 100.0 * plot.h,
    )
}

fn from_point(plot: Rect, x: f32, y: f32) -> (u8, u8) {
    let (low, high) = (f32::from(*DEGREES.start()), f32::from(*DEGREES.end()));
    let t = low + ((x - plot.x) / plot.w).clamp(0.0, 1.0) * (high - low);
    let v = ((plot.bottom() - y) / plot.h).clamp(0.0, 1.0) * 100.0;
    (t.round() as u8, v.round() as u8)
}

/// The point of a curve near `x`, `y`.
fn near(plot: Rect, points: &[(u8, u8)], x: f32, y: f32) -> Option<usize> {
    points
        .iter()
        .map(|&(t, v)| to_point(plot, (f32::from(t), f32::from(v))))
        .map(|(px, py)| (px - x).hypot(py - y))
        .enumerate()
        .filter(|(_, d)| *d < NEAR)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub struct FansPage {
    list: ListPage<Fans>,
    /// The point being dragged, and whether it is dragged out. Saved when it is let go.
    point: Option<(usize, bool)>,
    label: TextStyle,
    right: TextStyle,
    center: TextStyle,
}

impl FansPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as B};
        Ok(Self {
            list: ListPage::new(r, Fans::new(win))?,
            point: None,
            label: r.text_style(FONT, 11.0, N, Align::Leading)?,
            right: r.text_style(FONT, 11.0, N, Align::Trailing)?,
            center: r.text_style(FONT, 11.0, B, Align::Center)?,
        })
    }

    /// The curve that is open and where it is drawn.
    fn graph(&self, area: Rect) -> Option<(Curve, Rect, u8)> {
        let Open::Curve(s, _) = &self.list.source.open else {
            return None;
        };
        let curve = self.list.source.curve(s)?;
        let floor = self.list.source.floor(s);
        Some((curve, self.list.room(area)?, floor))
    }

    fn draw_graph(&self, c: &mut Canvas<'_>, curve: &Curve, room: Rect, floor: u8) {
        c.fill_round_rect(room, 12.0, CARD);
        let p = plot(room);
        let grid = Color::rgba(255, 255, 255, 0.07);
        for v in [0.0, 25.0, 50.0, 75.0, 100.0] {
            let (_, y) = to_point(p, (20.0, v));
            c.line((p.x, y), (p.right(), y), grid, 1.0);
            let at = Rect::new(room.x + 4.0, y - 9.0, p.x - room.x - 14.0, 18.0);
            c.text(&utf16(&format!("{v:.0}%")), &self.right, at, MUTED);
        }
        for t in [20.0, 40.0, 60.0, 80.0, 100.0] {
            let (x, _) = to_point(p, (t, 0.0));
            c.line((x, p.y), (x, p.bottom()), grid, 1.0);
            let at = Rect::new(x - 30.0, p.bottom() + 6.0, 60.0, 18.0);
            c.text(&utf16(&format!("{t:.0} °C")), &self.center, at, MUTED);
        }
        // Slower than this no fan is set.
        let (_, y) = to_point(p, (20.0, f32::from(floor)));
        let low = Rect::new(p.x, y, p.w, p.bottom() - y);
        c.fill_rect(low, Color::rgba(0, 0, 0, 0.22));
        if floor > 0 {
            let at = Rect::new(p.x + 8.0, p.bottom() - 20.0, 260.0, 18.0);
            c.text(
                &utf16(&format!("Not below {floor}%")),
                &self.label,
                at,
                FAINT,
            );
        }

        let points: Vec<(f32, f32)> = curve
            .points()
            .iter()
            .map(|&(t, v)| to_point(p, (f32::from(t), f32::from(v))))
            .collect();
        let (Some(&first), Some(&last)) = (points.first(), points.last()) else {
            return;
        };
        let mut line = vec![(p.x, first.1)];
        line.extend(&points);
        line.push((p.right(), last.1));
        let mut under = line.clone();
        under.extend([(p.right(), p.bottom()), (p.x, p.bottom())]);
        c.fill_polygon(&under, ACCENT.with_alpha(0.12));
        c.polyline(&line, ACCENT, 2.5);
        // Now.
        let temps = self.list.source.temps().iter();
        if let Some(t) = temps.filter(|t| t.id == curve.source).find_map(|t| t.value) {
            let shown = t.clamp(20.0, 100.0);
            let (x, y) = to_point(p, (shown, curve.at(t)));
            c.line((x, p.y), (x, p.bottom()), TEXT.with_alpha(0.35), 1.0);
            c.fill_ellipse(x, y, 4.0, 4.0, TEXT);
            let text = format!("{t:.0} °C: {:.0}%", curve.at(t));
            let left = (x - 60.0).clamp(p.x, (p.right() - 120.0).max(p.x));
            let at = Rect::new(left, room.y + 3.0, 120.0, 18.0);
            c.text(&utf16(&text), &self.center, at, TEXT);
        }
        for (i, &(x, y)) in points.iter().enumerate() {
            let dragged = self.point.filter(|d| d.0 == i);
            match dragged {
                Some((_, true)) => c.stroke_ellipse(x, y, 7.0, 7.0, MUTED, 2.0),
                _ => {
                    let r = if dragged.is_some() { 9.0 } else { 7.0 };
                    c.fill_ellipse(x, y, r, r, TEXT);
                    c.fill_ellipse(x, y, r - 3.0, r - 3.0, ACCENT);
                }
            }
            if let Some((_, out)) = dragged {
                let (t, v) = curve.points()[i];
                let text = match out {
                    true => "Let go to remove it".to_string(),
                    false => format!("{t} °C: {v}%"),
                };
                let above = if y - p.y < 34.0 { 12.0 } else { -30.0 };
                let left = (x - 70.0).clamp(p.x, (p.right() - 140.0).max(p.x));
                let at = Rect::new(left, y + above, 140.0, 20.0);
                c.text(&utf16(&text), &self.center, at, TEXT);
            }
        }
    }

    /// Made-up fans for pictures of the page: `curve` with a curve open, `edit` with a group.
    fn demo(&mut self, what: &str) {
        let s = &mut self.list.source;
        s.demo = true;
        s.config = Config::default();
        (s.config.on, s.config.board) = (true, true);
        s.seen = Some(demo_fans());
        let front = s.config.add_group("Front Intake").unwrap_or(0);
        for f in ["ite0-fan1", "ite0-fan2"] {
            s.config.put(f, Some(front));
        }
        let curve = Curve::new("ite-cpu", Preset::Balanced);
        s.config.groups[front].plan = Some(Plan::Curve(curve));
        s.config.change("gpu0-fan0", |f| {
            f.name = Some("Graphics card, left".into());
            f.plan = Some(Plan::Fixed(45));
        });
        s.config.change("ite0-fan4", |f| f.hidden = true);
        match what {
            "curve" => s.open = Open::Curve(Scope::Group(front), false),
            "temperature" => s.open = Open::Curve(Scope::Group(front), true),
            "edit" => s.edit(Scope::Group(front)),
            "fan" => s.edit(Scope::Fan("ite0-fan1".into())),
            _ => {}
        }
        self.list.reload();
    }
}

fn demo_fans() -> Seen {
    let fan = |id: &str, name: &str, can, floor| Fan {
        id: id.into(),
        name: name.into(),
        via: if id.starts_with("gpu") {
            "NVIDIA's driver"
        } else {
            "PawnIO"
        },
        can,
        floor,
        may_stop: false,
    };
    let now = |rpm, percent| Now {
        rpm: Some(rpm),
        percent,
        manual: None,
    };
    let ruled = Can::No("The board's own controller drives it".into());
    let temp = |id: &str, name: &str, value| Temp {
        id: id.into(),
        name: name.into(),
        value,
        limit: None,
    };
    Seen {
        fans: vec![
            (
                fan("gpu0-fan0", "RTX 4090 fan 1", Can::Yes, 30),
                now(1240, Some(45)),
            ),
            (
                fan("gpu0-fan1", "RTX 4090 fan 2", Can::Yes, 30),
                now(980, Some(30)),
            ),
            (fan("ite0-fan0", "CPU fan", Can::Yes, 30), now(1012, None)),
            (
                fan("ite0-fan1", "System fan 1", Can::Yes, 25),
                now(812, Some(52)),
            ),
            (
                fan("ite0-fan2", "System fan 2", Can::Yes, 25),
                now(798, Some(52)),
            ),
            (
                fan("ite0-fan4", "CPU optional fan", Can::Yes, 30),
                now(0, None),
            ),
            (
                fan("ite1-fan0", "System fan 5 / pump", ruled, 60),
                now(2410, None),
            ),
        ],
        temps: vec![
            temp("gpu0-core", "Graphics card core", Some(41.0)),
            temp("ite-cpu", "CPU (board)", Some(57.0)),
            temp("ite-vrm", "VRM MOS (board)", Some(48.0)),
            temp("ite-ext", "External 1 (board)", None),
        ],
        ..Seen::default()
    }
}

impl Page for FansPage {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        self.list.place(area, title)
    }

    fn refresh(&mut self) {
        Page::refresh(&mut self.list);
    }

    fn woke(&mut self) -> Note {
        self.list.woke()
    }

    fn settle(&mut self) {
        // A picture of the page: what there is, or (CROWSHELL_SNAPSHOT_FANS) made-up fans.
        match std::env::var("CROWSHELL_SNAPSHOT_FANS") {
            Ok(v) => self.demo(&v),
            Err(_) => {
                self.list.source.demo = true;
                self.list.source.seen = Some(read(&mut find()));
                self.list.reload();
            }
        }
    }

    fn window(&mut self, win: Win) {
        self.list.window(win);
    }

    fn tick(&mut self) -> Note {
        self.list.tick()
    }

    fn ticking(&self) -> bool {
        self.list.ticking()
    }

    fn height(&self, area: Rect) -> f32 {
        Page::height(&self.list, area)
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.list.hit(area, x, y)
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        self.list.stops(area)
    }

    fn typing(&self) -> Option<usize> {
        self.list.typing()
    }

    fn is_field(&self, hit: usize) -> bool {
        self.list.is_field(hit)
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        self.list.nudge(hit, by, area)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        self.list.click(hit, win)
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        self.list.typed(c)
    }

    fn pasted(&mut self, text: &str) {
        self.list.pasted(text);
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        if let Some((curve, room, _)) = self.graph(area)
            && room.contains(x, y)
        {
            let p = plot(room);
            let mut at = near(p, curve.points(), x, y);
            if at.is_none() && p.contains(x, y) {
                let (t, v) = from_point(p, x, y);
                self.list.source.change_curve(|c| {
                    at = c.add_point(t);
                    if let Some(i) = at {
                        c.move_point(i, (t, v));
                    }
                });
            }
            self.point = at.map(|i| (i, false));
            return true;
        }
        self.list.press(area, x, y)
    }

    fn drag(&mut self, area: Rect, x: f32, y: f32) {
        let Some((i, _)) = self.point else {
            return self.list.drag(area, x, y);
        };
        let Some((curve, room, _)) = self.graph(area) else {
            return;
        };
        let p = plot(room);
        let far = p.inset(-OUT, -OUT);
        let out = !far.contains(x, y) && curve.points().len() > 2;
        self.point = Some((i, out));
        if !out {
            let to = from_point(p, x, y);
            self.list.source.change_curve(|c| c.move_point(i, to));
            self.list.reload();
        }
    }

    fn release(&mut self) -> Note {
        match self.point.take() {
            None => self.list.release(),
            Some((i, out)) => {
                if out {
                    self.list.source.change_curve(|c| {
                        c.remove_point(i);
                    });
                }
                let note = self.list.source.apply();
                self.list.reload();
                note
            }
        }
    }

    fn closing(&mut self) {
        self.list.source.reader = None;
    }

    fn click_away(&mut self) {
        self.list.source.form.focus = None;
        self.list.reload();
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        ListPage::draw(&self.list, c, r, area, view, hover);
        if let Some((curve, room, floor)) = self.graph(area)
            && room.bottom() > view.y
            && room.y < view.bottom()
        {
            self.draw_graph(c, &curve, room, floor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(248.0, 92.0, 904.0, 624.0);

    fn page(what: &str) -> FansPage {
        let mut p = FansPage::new(&Renderer::new().unwrap(), None).unwrap();
        p.demo(what);
        p
    }

    #[test]
    fn fans_are_in_the_order_of_their_names() {
        let mut v = [
            "System fan 5 / pump",
            "System fan 10",
            "System fan 6 / pump",
            "CPU optional fan",
            "System fan 4",
            "CPU fan",
        ];
        v.sort_by_key(|n| by_name(n));
        let sorted = [
            "CPU fan",
            "CPU optional fan",
            "System fan 4",
            "System fan 5 / pump",
            "System fan 6 / pump",
            "System fan 10",
        ];
        assert_eq!(v, sorted);
    }

    #[test]
    fn everything_can_be_clicked_once() {
        for what in ["", "curve", "temperature", "edit", "fan"] {
            let mut p = page(what);
            let mut seen = Vec::new();
            for g in p.list.source.groups() {
                for r in g.rows {
                    seen.extend(r.buttons.iter().map(|b| b.id));
                    seen.extend(r.switch.map(|s| s.1));
                    seen.extend(r.pick.map(|s| s.1));
                    seen.extend(r.field.map(|f| f.id));
                    seen.extend(r.slider.map(|s| s.id));
                }
            }
            let n = seen.len();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen.len(), n, "{what}");
            assert!(n > 20, "{what}");
        }
    }

    #[test]
    fn scopes_have_their_plans() {
        let mut p = page("");
        let s = &mut p.list.source;
        assert_eq!(s.scopes().len(), 1 + 1 + 7);
        let fan = Scope::Fan("ite0-fan0".into());
        assert_eq!(s.plan(&fan), None);
        s.choose(&fan, FIXED);
        assert_eq!(s.plan(&fan), Some(Plan::Fixed(50)), "nothing known yet");
        s.choose(&fan, CURVE);
        let c = s.curve(&fan).unwrap();
        assert_eq!(c.source, "ite-cpu");
        assert!(matches!(&s.open, Open::Curve(o, _) if *o == fan));
        s.choose(&fan, FOLLOW);
        assert_eq!((s.plan(&fan), &s.open), (None, &Open::Nothing));
        // The graphics card's follow the graphics card.
        let gpu = Scope::Fan("gpu0-fan1".into());
        s.choose(&gpu, CURVE);
        assert_eq!(s.curve(&gpu).unwrap().source, "gpu0-core");
        s.choose(&gpu, FIXED);
        assert_eq!(s.plan(&gpu), Some(Plan::Fixed(30)), "what it ran at");
        // Choosing a speed asks for it; automatic does not.
        s.config.on = false;
        s.choose(&gpu, AUTOMATIC);
        assert!(!s.config.on);
        s.choose(&gpu, FIXED);
        assert!(s.config.on);
        // Sliders end at the floor.
        let id = s.scopes().iter().position(|o| *o == gpu).unwrap() * ACTS + SPEED;
        s.slide(id, 0.0, false);
        assert_eq!(s.plan(&gpu), Some(Plan::Fixed(30)));
        s.slide(id, 1.0, true);
        assert_eq!(s.plan(&gpu), Some(Plan::Fixed(100)));
        // No temperature, no curve.
        s.seen.as_mut().unwrap().temps.clear();
        s.choose(&fan, CURVE);
        assert_eq!(s.plan(&fan), None);
    }

    #[test]
    fn names() {
        let mut p = page("fan");
        let s = &mut p.list.source;
        s.form.text[0].0 = " Bottom left ".into();
        s.rename();
        assert_eq!(
            s.config.own("ite0-fan1").name.as_deref(),
            Some("Bottom left")
        );
        s.form.text[0].0 = "System fan 1".into();
        s.rename();
        assert_eq!(s.config.own("ite0-fan1").name, None, "its own");
        s.form.text[1].0 = "Back".into();
        s.form.focus = Some(1);
        assert!(s.typed('\r').is_some());
        assert_eq!(s.config.groups[1].name, "Back");
        assert_eq!(s.open, Open::Edit(Scope::Group(1)));
        s.form.text[0].0 = "  ".into();
        assert!(s.rename().is_some_and(|n| n.1));
        assert_eq!(s.config.groups[1].name, "Back");
    }

    #[test]
    fn points_are_dragged() {
        let mut p = page("curve");
        let (curve, room, _) = p.graph(AREA).unwrap();
        let before = curve.points().to_vec();
        let at = |(t, v): (u8, u8)| to_point(plot(room), (f32::from(t), f32::from(v)));
        for &q in &before {
            let (x, y) = at(q);
            assert_eq!(from_point(plot(room), x, y), q);
        }
        let (x, y) = at(before[1]);
        assert!(p.press(AREA, x + 3.0, y - 3.0));
        let (tx, ty) = at((55, 45));
        p.drag(AREA, tx, ty);
        p.release();
        let now = p.graph(AREA).unwrap().0;
        assert_eq!(now.points()[1], (55, 45));
        // Beside them: one more.
        let (x, y) = at((95, 100));
        assert!(p.press(AREA, x, y));
        p.release();
        let now = p.graph(AREA).unwrap().0;
        assert_eq!(now.points().len(), before.len() + 1);
        // Out of the graph: one less.
        assert!(p.press(AREA, x, y));
        p.drag(AREA, x, room.bottom() + 200.0);
        p.release();
        assert_eq!(p.graph(AREA).unwrap().0.points().len(), before.len());
        // Elsewhere nothing is dragged.
        assert!(!p.press(AREA, AREA.x + 5.0, AREA.y + 5.0));
    }

    #[test]
    fn speeds_in_words() {
        let now = |rpm, percent| Now {
            rpm,
            percent,
            manual: None,
        };
        assert_eq!(
            speed_text(&now(Some(1005), Some(45))),
            "1,005 rpm \u{B7} 45%"
        );
        assert_eq!(speed_text(&now(None, None)), "No speed");
        assert!(speed_text(&now(Some(0), None)).starts_with("Standing still"));
        let fans = demo_fans().fans;
        let some: Vec<&(Fan, Now)> = fans[3..6].iter().collect();
        assert_eq!(average(&some), now(Some(805), Some(52)));
        assert_eq!(average(&[&fans[5]]).rpm, Some(0));
    }
}
