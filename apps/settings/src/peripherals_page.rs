//! Settings > Mouse & keyboard: the mice and keyboards that are connected, above what Windows
//! sets for all of them (`input_page.rs`), and a page for each with what can be set on the
//! device itself (`crow_peripherals`, which this page shows whatever it says).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use crow_peripherals::batteries::{EMPTY, LOW};
use crow_peripherals::{
    Battery, Connection, Control, Info, Kind, Peripheral, Section, Setting, Sheet, Value,
};
use crow_render::{Canvas, Color, Rect, Renderer};
use crow_win32::Win;

use crate::input_page::{self, InputPage, LINKS};
use crate::page::{
    Armed, Button, Field, Group, ListPage, Note, Page, Row, Slider, Source, TextBox, Tone, Worker,
    button, choice, spot,
};

const BACK: usize = 1;
const AGAIN: usize = 2;
const LIGHTS: usize = 3;
/// "Configure" of device `i`.
const OPEN: usize = 100;
/// [`Devices::acts`] from here on.
const ACT: usize = 1000;
/// What is on [`InputPage`], from here on.
const INPUT: usize = 100_000;

/// Colors to choose from, where a device has one.
const COLORS: [(u8, u8, u8); 8] = [
    (255, 255, 255),
    (255, 40, 40),
    (255, 120, 0),
    (255, 220, 0),
    (40, 220, 60),
    (0, 200, 220),
    (40, 100, 255),
    (180, 60, 255),
];

/// What a click on a device's page does.
#[derive(Clone)]
enum Do {
    Set(String, Value),
    /// Opens or closes the choices of a setting, or a folded section.
    Unfold(String),
    /// The text box of a number, or its slider.
    Number(String),
    Twice(String),
}

enum News {
    Devices(Vec<Box<dyn Peripheral>>),
    /// Of the device with this id: what there is to set, or why that isn't known.
    Sheet(String, Info, Result<Sheet, String>),
    Failed(String),
}

#[derive(Clone)]
struct Shared {
    info: Info,
    /// `None` for a made-up one.
    device: Option<Arc<Mutex<Box<dyn Peripheral>>>>,
}

/// The one whose page is open.
struct Opened {
    info: Info,
    sheet: Option<Result<Sheet, String>>,
    /// Choices and sections that are open.
    unfolded: Vec<String>,
    /// The number being typed.
    typing: Option<(String, TextBox)>,
    acts: Vec<Do>,
    /// What is still to be set.
    queue: Arc<Mutex<VecDeque<(String, Value)>>>,
}

struct Devices {
    worker: Worker<News>,
    devices: Option<Vec<Shared>>,
    open: Option<Opened>,
    armed: Armed,
    /// Another page is shown now: it starts at its top.
    turned: bool,
}

fn glyph(k: Kind) -> char {
    match k {
        Kind::Mouse => '\u{E962}',
        Kind::Keyboard => '\u{E92E}',
        Kind::Headset => '\u{E95B}',
        Kind::Controller => '\u{E7FC}',
        Kind::Battery => '\u{E83F}',
        Kind::Other => '\u{E772}',
    }
}

/// With its maker's name.
fn name(i: &Info) -> String {
    match i.name.to_lowercase().contains(&i.maker.to_lowercase()) {
        true => i.name.clone(),
        false => format!("{} {}", i.maker, i.name),
    }
}

fn battery_text(b: Battery) -> String {
    let about = if b.roughly { "about " } else { "" };
    let more = if b.charging { ", charging" } else { "" };
    format!("Battery {about}{}%{more}", b.percent)
}

/// How a device is connected and how full it is, and how that reads.
fn state(i: &Info) -> (String, Tone) {
    let mut parts = Vec::new();
    parts.extend(match i.connection {
        Connection::Cable => Some("On its cable"),
        Connection::Receiver => Some("Wireless"),
        Connection::Bluetooth => Some("Bluetooth"),
        Connection::Unknown => None,
    });
    if i.off {
        parts.push("switched off or asleep; its receiver is there");
        return (parts.join(" \u{00B7} "), Tone::Plain);
    }
    let battery = i.battery.map(battery_text).unwrap_or_default();
    if !battery.is_empty() {
        parts.push(&battery);
    }
    let tone = match i.battery {
        Some(b) if b.charging => Tone::Plain,
        Some(b) if b.percent <= EMPTY => Tone::Danger,
        Some(b) if b.percent <= LOW => Tone::Warning,
        _ => Tone::Plain,
    };
    match parts.is_empty() {
        true => ("Connected".into(), Tone::Plain),
        false => (parts.join(" \u{00B7} "), tone),
    }
}

/// The section of a device that has one of its own.
fn page_of(i: &Info) -> Option<usize> {
    use crow_peripherals::mchose::keyboard::MIX_87_III;
    (i.kind == Kind::Keyboard && i.usb == MIX_87_III).then_some(crate::SEC_KEYBOARD)
}

fn find() -> News {
    News::Devices(crow_peripherals::connected())
}

impl Devices {
    fn new(win: Option<Win>) -> Self {
        let mut d = Self {
            worker: Worker::new(win),
            devices: None,
            open: None,
            armed: Armed::default(),
            turned: false,
        };
        d.worker.run(|r| r.send(find()));
        d
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for n in self.worker.take() {
            match n {
                News::Devices(all) => {
                    let mut all: Vec<Shared> = all
                        .into_iter()
                        .map(|p| Shared {
                            info: p.info().clone(),
                            device: Some(Arc::new(Mutex::new(p))),
                        })
                        .collect();
                    let rank = |k: Kind| k != Kind::Mouse;
                    all.sort_by_key(|s| (rank(s.info.kind), s.info.off));
                    self.devices = Some(all);
                }
                News::Sheet(id, info, sheet) => {
                    if let Some(o) = self.open.as_mut().filter(|o| o.info.id == id) {
                        o.info = info.clone();
                        // Rather what was read before than an error that will pass.
                        match (sheet, &o.sheet) {
                            (Err(e), Some(Ok(_))) => note = Some((e, true)),
                            (s, _) => o.sheet = Some(s),
                        }
                    }
                    for d in self.devices.iter_mut().flatten() {
                        if d.info.id == id {
                            d.info = info.clone();
                        }
                    }
                }
                News::Failed(e) => note = Some((format!("It couldn't be set: {e}"), true)),
            }
        }
        note
    }

    fn device(&self, id: &str) -> Option<Arc<Mutex<Box<dyn Peripheral>>>> {
        let all = self.devices.iter().flatten();
        all.filter(|d| d.info.id == id)
            .find_map(|d| d.device.clone())
    }

    /// Sets what is in the queue and reads what there is to set then.
    fn talk(&mut self) {
        let Some(o) = &self.open else { return };
        let (id, queue) = (o.info.id.clone(), o.queue.clone());
        let Some(device) = self.device(&id) else {
            return;
        };
        self.worker.then(move |r| {
            let mut d = device.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                let next = queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front();
                let Some((what, value)) = next else { break };
                if let Err(e) = d.set(&what, &value) {
                    r.send(News::Failed(e.message()));
                }
            }
            let mut sheet = d.sheet().map_err(|e| e.message());
            if sheet.is_err() && !d.info().off {
                // A mouse that just woke up needs a moment.
                std::thread::sleep(std::time::Duration::from_millis(300));
                sheet = d.sheet().map_err(|e| e.message());
            }
            let _ = d.battery();
            r.send(News::Sheet(id, d.info().clone(), sheet));
        });
    }

    fn show(&mut self, i: usize) {
        let Some(d) = self.devices.iter().flatten().nth(i) else {
            return;
        };
        self.open = Some(Opened {
            info: d.info.clone(),
            sheet: None,
            unfolded: Vec::new(),
            typing: None,
            acts: Vec::new(),
            queue: Arc::default(),
        });
        self.turned = true;
        self.talk();
    }

    fn back(&mut self) {
        self.open = None;
        self.turned = true;
        self.worker.run(|r| r.send(find()));
    }

    /// Sets something on the device; the page shows it at once.
    fn set(&mut self, id: String, value: Value) {
        let Some(o) = &mut self.open else { return };
        if let Some(Ok(s)) = &mut o.sheet {
            let all = s.sections.iter_mut().flat_map(|s| &mut s.settings);
            for s in all.filter(|s| s.id == id) {
                show_value(&mut s.control, &value);
            }
        }
        o.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back((id, value));
        self.talk();
    }

    fn act(&self, id: usize) -> Option<Do> {
        let o = self.open.as_ref()?;
        o.acts.get(id.checked_sub(ACT)?).cloned()
    }

    /// Uses the number that was typed.
    fn typed_number(&mut self) -> Note {
        let o = self.open.as_mut()?;
        let (id, text) = o.typing.take()?;
        let Some(Control::Number {
            least, most, step, ..
        }) = control(o, &id)
        else {
            return None;
        };
        let Ok(n) = text.0.trim().parse::<i32>() else {
            return Some(("That is no number".into(), true));
        };
        let (least, most, step) = (*least, *most, (*step).max(1));
        let n = n.clamp(least, most);
        let n = least + (n - least + step / 2) / step * step;
        self.set(id, Value::Number(n.min(most)));
        None
    }
}

/// The control of a setting.
fn control<'a>(o: &'a Opened, id: &str) -> Option<&'a Control> {
    let s = o.sheet.as_ref()?.as_ref().ok()?;
    let mut all = s.sections.iter().flat_map(|s| &s.settings);
    Some(&all.find(|s| s.id == id)?.control)
}

fn show_value(c: &mut Control, v: &Value) {
    match (c, v) {
        (Control::Switch(is), Value::Switch(to)) => *is = *to,
        (Control::Choice { now, .. }, Value::Choice(to)) => *now = Some(*to),
        (Control::Number { now, .. }, Value::Number(to)) => *now = *to,
        (Control::Color(r, g, b), Value::Color(x, y, z)) => (*r, *g, *b) = (*x, *y, *z),
        _ => {}
    }
}

/// So few and short that they fit in the row as buttons.
fn fit(options: &[String]) -> bool {
    let room: usize = options.iter().map(|o| o.chars().count() * 7 + 36).sum();
    options.len() <= 7 && room <= 620
}

/// Where a number is on its slider, and the number at a place of it (pure; unit tested).
fn place(least: i32, most: i32, now: i32) -> f32 {
    let all = (most - least).max(1);
    (now - least) as f32 / all as f32
}

fn number_at(least: i32, most: i32, step: i32, place: f32) -> i32 {
    let step = step.max(1);
    let n = (most - least) as f32 * place / step as f32;
    (least + n.round() as i32 * step).clamp(least, most)
}

/// Makes the rows of a device's page, and notes what a click on each thing does.
struct Rows<'a> {
    acts: Vec<Do>,
    unfolded: &'a [String],
    typing: &'a Option<(String, TextBox)>,
    armed: &'a Armed,
}

impl Rows<'_> {
    fn act(&mut self, a: Do) -> usize {
        self.acts.push(a);
        ACT + self.acts.len() - 1
    }

    fn is_open(&self, id: &str) -> bool {
        self.unfolded.iter().any(|u| u == id)
    }

    fn section(&mut self, n: usize, s: &Section) -> Group {
        let mut rows = Vec::new();
        let fold = format!("section {n}");
        let open = !s.folded || self.is_open(&fold);
        if s.folded {
            let id = self.act(Do::Unfold(fold));
            let what = match open {
                true => "Hide",
                false => "Show",
            };
            let count = match s.settings.len() {
                1 => "1 setting".into(),
                n => format!("{n} settings"),
            };
            rows.push(Row::new('\u{E712}', s.title.clone(), count).with(vec![button(what, id)]));
        }
        if open {
            for x in &s.settings {
                self.setting(x, &mut rows);
            }
        }
        let title = if s.folded { "" } else { s.title.as_str() };
        Group::new(title, rows).about(s.about.clone())
    }

    fn setting(&mut self, s: &Setting, rows: &mut Vec<Row>) {
        let set = |v: Value| Do::Set(s.id.clone(), v);
        let row = Row::new(glyph_of(s), s.title.clone(), s.sub.clone());
        match &s.control {
            Control::Fact(v) => rows.push(Row::new(glyph_of(s), s.title.clone(), v.clone())),
            Control::Switch(on) => {
                let id = self.act(set(Value::Switch(!on)));
                rows.push(row.switched(*on, id));
            }
            Control::Choice { options, now } if fit(options) => {
                let buttons = options
                    .iter()
                    .enumerate()
                    .map(|(i, o)| {
                        let id = self.act(set(Value::Choice(i)));
                        choice(o.clone(), *now == Some(i), id)
                    })
                    .collect();
                rows.push(row.with(buttons));
            }
            Control::Choice { options, now } => {
                let open = self.is_open(&s.id);
                let id = self.act(Do::Unfold(s.id.clone()));
                let label = match now.and_then(|n| options.get(n)) {
                    Some(o) => o.clone(),
                    None => "Choose".into(),
                };
                rows.push(row.with(vec![button(label, id)]));
                if open {
                    for (i, o) in options.iter().enumerate() {
                        let id = self.act(set(Value::Choice(i)));
                        rows.push(Row::pick(o.clone(), *now == Some(i), id));
                    }
                }
            }
            Control::Number {
                least,
                most,
                step,
                now,
                unit,
            } => {
                let steps = (most - least) / (*step).max(1);
                let id = self.act(Do::Number(s.id.clone()));
                if steps <= 100 {
                    let text = match unit.is_empty() {
                        true => now.to_string(),
                        false => format!("{now} {unit}"),
                    };
                    let at = place(*least, *most, *now);
                    rows.push(row.slider(Slider::new(at, text, id)));
                    return;
                }
                let sub = match (unit.is_empty(), s.sub.is_empty()) {
                    (true, _) => s.sub.clone(),
                    (_, true) => unit.to_string(),
                    _ => format!("{unit}; {}", s.sub),
                };
                let typing = self.typing.as_ref().filter(|t| t.0 == s.id);
                let field = Field {
                    text: typing.map_or_else(|| now.to_string(), |t| t.1.0.clone()),
                    hint: String::new(),
                    secret: false,
                    focus: typing.is_some(),
                    id,
                    w: 110.0,
                };
                let mut to = |d: i32| {
                    let n = (now + d * step).clamp(*least, *most);
                    self.act(set(Value::Number(n)))
                };
                let (less, more) = (to(-1), to(1));
                rows.push(
                    Row::new(glyph_of(s), s.title.clone(), sub)
                        .field(field)
                        .with(vec![button("\u{2212}", less), button("+", more)]),
                );
            }
            Control::Color(r, g, b) => {
                let now = (*r, *g, *b);
                let buttons: Vec<Button> = COLORS
                    .iter()
                    .map(|c| {
                        let id = self.act(set(Value::Color(c.0, c.1, c.2)));
                        let part = |v: u8| f32::from(v) / 255.0;
                        let color = Color {
                            r: part(c.0),
                            g: part(c.1),
                            b: part(c.2),
                            a: 1.0,
                        };
                        spot(color, *c == now, id)
                    })
                    .collect();
                rows.push(row.with(buttons));
            }
            Control::Button { label, twice } => {
                let b = match twice {
                    true => {
                        let id = self.act(Do::Twice(s.id.clone()));
                        self.armed.button(label, id)
                    }
                    false => button(label.clone(), self.act(set(Value::Press))),
                };
                rows.push(row.with(vec![b]));
            }
        }
    }
}

/// A picture for a setting, by what it is about.
fn glyph_of(s: &Setting) -> char {
    let t = format!("{} {}", s.id, s.title).to_lowercase();
    let has = |w: &[&str]| w.iter().any(|w| t.contains(w));
    match () {
        _ if matches!(s.control, Control::Fact(_)) && t.contains("battery") => '\u{E83F}',
        _ if matches!(s.control, Control::Fact(_)) => '\u{E946}',
        _ if has(&["light", "color", "bright"]) => '\u{EA80}',
        _ if has(&["rapid", "rate"]) => '\u{E823}',
        _ if has(&["act.", "actuation", "feel", "click"]) => '\u{E962}',
        _ if has(&["dpi", "sensor", "lift", "pointer", "speed", "stage"]) => '\u{E7C9}',
        _ if has(&["wheel", "scroll"]) => '\u{E8CB}',
        _ if has(&["sleep", "battery", "switch off"]) => '\u{E708}',
        _ if has(&["profile", "memory", "mode"]) => '\u{E8A5}',
        _ if has(&["key", "button", "fn"]) => '\u{E765}',
        _ => '\u{E713}',
    }
}

impl Source for Devices {
    fn refresh(&mut self) {
        if self.open.is_none() {
            self.worker.run(|r| r.send(find()));
        }
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn window(&mut self, win: Win) {
        self.worker.set_window(win);
    }

    fn groups(&mut self) -> Vec<Group> {
        let Some(o) = &mut self.open else {
            return vec![Group::new("Your devices", list(self.devices.as_deref()))];
        };
        let (sub, tone) = state(&o.info);
        let head = Row::new(glyph(o.info.kind), name(&o.info), sub)
            .tone(tone)
            .with(vec![button("\u{2190}  All devices", BACK)]);
        let mut groups = vec![Group::new("", vec![head])];
        let mut rows = Rows {
            acts: Vec::new(),
            unfolded: &o.unfolded,
            typing: &o.typing,
            armed: &self.armed,
        };
        match &o.sheet {
            None => groups.push(Group::new(
                "",
                vec![Row::new('\u{E895}', "Asking it\u{2026}", "")],
            )),
            Some(Err(e)) => groups.push(Group::new(
                "",
                vec![
                    Row::new('\u{E7BA}', "What it is set to can't be read", sentence(e))
                        .with(vec![button("Try again", AGAIN)]),
                ],
            )),
            Some(Ok(s)) => {
                if !s.notes.is_empty() {
                    groups.push(Group::new("", Vec::new()).about(s.notes.join("\n")));
                }
                for (n, section) in s.sections.iter().enumerate() {
                    groups.push(rows.section(n, section));
                }
                if s.lights != Some(false) && matches!(o.info.kind, Kind::Mouse | Kind::Keyboard) {
                    groups.push(Group::new(
                        "",
                        vec![
                            Row::new(
                                '\u{EA80}',
                                "Lights",
                                "The colors of all devices with lights are on a page of their own",
                            )
                            .with(vec![button("Lighting", LIGHTS)]),
                        ],
                    ));
                }
            }
        }
        o.acts = rows.acts;
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            BACK => self.back(),
            AGAIN => {
                if let Some(o) = &mut self.open {
                    o.sheet = None;
                }
                self.talk();
            }
            LIGHTS => crate::go(win, crate::SEC_LIGHTING),
            _ if self.open.is_none() => {
                let i = id.wrapping_sub(OPEN);
                let device = self.devices.iter().flatten().nth(i)?;
                match page_of(&device.info) {
                    Some(section) => crate::go(win, section),
                    None => self.show(i),
                }
            }
            _ => match self.act(id)? {
                Do::Set(what, value) => {
                    if let Some(o) = &mut self.open {
                        // A choice was made.
                        o.unfolded.retain(|u| *u != what);
                        o.typing = None;
                    }
                    self.set(what, value);
                }
                Do::Unfold(what) => {
                    let o = self.open.as_mut()?;
                    match o.unfolded.iter().position(|u| *u == what) {
                        Some(i) => {
                            o.unfolded.remove(i);
                        }
                        None => {
                            // One list of choices at a time; sections stay as they are.
                            o.unfolded.retain(|u| u.starts_with("section "));
                            o.unfolded.push(what);
                        }
                    }
                }
                Do::Number(what) => {
                    let o = self.open.as_mut()?;
                    if let Some(Control::Number { now, .. }) = control(o, &what) {
                        let text = now.to_string();
                        o.typing = Some((what, TextBox(text)));
                    }
                }
                Do::Twice(what) => {
                    if self.armed.click(id, win) {
                        self.set(what, Value::Press);
                    }
                }
            },
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let o = self.open.as_mut()?;
        let (_, text) = o.typing.as_mut()?;
        match c {
            '\r' => return Some(self.typed_number()),
            '\u{1b}' => o.typing = None,
            c if c.is_ascii_digit() || c == '\u{8}' => {
                text.type_char(c);
            }
            _ => {}
        }
        Some(None)
    }

    fn pasted(&mut self, t: &str) {
        if let Some((_, text)) = self.open.as_mut().and_then(|o| o.typing.as_mut()) {
            text.paste(t.trim());
        }
    }

    fn slide(&mut self, id: usize, at: f32, done: bool) -> Note {
        let Some(Do::Number(what)) = self.act(id) else {
            return None;
        };
        let o = self.open.as_mut()?;
        let Some(Control::Number {
            least, most, step, ..
        }) = control(o, &what)
        else {
            return None;
        };
        let v = Value::Number(number_at(*least, *most, *step, at));
        if done {
            self.set(what, v);
        } else if let Some(Ok(s)) = &mut o.sheet {
            let all = s.sections.iter_mut().flat_map(|s| &mut s.settings);
            for s in all.filter(|s| s.id == what) {
                show_value(&mut s.control, &v);
            }
        }
        None
    }
}

/// "it doesn't answer" as a sentence.
fn sentence(t: &str) -> String {
    let mut c = t.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn list(devices: Option<&[Shared]>) -> Vec<Row> {
    let Some(all) = devices else {
        return vec![Row::new('\u{E962}', "Looking for devices\u{2026}", "")];
    };
    if all.is_empty() {
        return vec![Row::new(
            '\u{E962}',
            "No mouse or keyboard found",
            "Those built into a laptop are not listed",
        )];
    }
    all.iter()
        .enumerate()
        .map(|(i, d)| {
            let (sub, tone) = state(&d.info);
            Row::new(glyph(d.info.kind), name(&d.info), sub)
                .tone(tone)
                .with(vec![button("Configure", OPEN + i)])
        })
        .collect()
}

// --- The page ---------------------------------------------------------------------------------

/// The devices, and under them what Windows sets.
pub struct MousePage {
    devices: ListPage<Devices>,
    input: InputPage,
    /// Windows' slider being dragged.
    slider: Option<input_page::Slider>,
}

impl MousePage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        Ok(Self {
            devices: ListPage::new(r, Devices::new(win))?,
            input: InputPage::new(r)?,
            slider: None,
        })
    }

    /// A device's page is open.
    fn is_open(&self) -> bool {
        self.devices.source.open.is_some()
    }

    /// Where Windows' settings are.
    fn below(&self, area: Rect) -> Rect {
        let h = self.devices.height(area);
        Rect::new(area.x, area.y + h, area.w, area.h)
    }
}

impl Page for MousePage {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        let rows = || self.input.place(self.below(area), title);
        self.devices
            .place(area, title)
            .or_else(|| (!self.is_open()).then(rows).flatten())
    }

    fn window(&mut self, win: Win) {
        self.devices.window(win);
    }

    fn refresh(&mut self) {
        self.input.refresh();
        self.devices.refresh();
    }

    fn woke(&mut self) -> Note {
        self.devices.woke()
    }

    /// `CROWSHELL_SNAPSHOT_DEVICE`: the page of that device (0 is the first); "demo", of one
    /// that is made up.
    fn settle(&mut self) {
        self.devices.settle();
        let which = std::env::var("CROWSHELL_SNAPSHOT_DEVICE").unwrap_or_default();
        match which.parse::<usize>() {
            Ok(i) => {
                self.devices.source.show(i);
                self.devices.settle();
            }
            Err(_) if which == "demo" => {
                self.devices.source.open = Some(demo());
                self.devices.reload();
            }
            Err(_) => {}
        }
    }

    fn turned(&mut self) -> bool {
        std::mem::take(&mut self.devices.source.turned)
    }

    fn height(&self, area: Rect) -> f32 {
        match self.is_open() {
            true => self.devices.height(area),
            false => {
                let below = self.below(area);
                below.y - area.y + self.input.content_height(below)
            }
        }
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        if self.is_open() {
            return self.devices.hit(area, x, y);
        }
        let below = self.below(area);
        match y < below.y {
            true => self.devices.hit(area, x, y),
            false => self.input.hit(below, x, y).map(|h| INPUT + h.code()),
        }
    }

    fn typing(&self) -> Option<usize> {
        self.devices.typing()
    }

    fn is_field(&self, hit: usize) -> bool {
        self.devices.is_field(hit)
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        match hit.checked_sub(INPUT) {
            Some(h) => self.input.nudge(h, by),
            None => self.devices.nudge(hit, by, area),
        }
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        let Some(h) = hit.checked_sub(INPUT) else {
            return self.devices.click(hit, win);
        };
        match input_page::Hit::from_code(h)? {
            input_page::Hit::Link(i) => LINKS[i].1.run(win),
            // It is dragged.
            input_page::Hit::Slider(..) => None,
            h => self.input.apply(h),
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        self.devices.typed(c)
    }

    fn pasted(&mut self, text: &str) {
        self.devices.pasted(text);
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        if self.is_open() || y < self.below(area).y {
            return self.devices.press(area, x, y);
        }
        match self.input.hit(self.below(area), x, y) {
            Some(h @ input_page::Hit::Slider(s, _)) => {
                self.slider = Some(s);
                self.input.preview(h);
                true
            }
            _ => false,
        }
    }

    fn drag(&mut self, area: Rect, x: f32, y: f32) {
        match self.slider {
            Some(s) => {
                let h = InputPage::slider_at(self.below(area), s, x);
                self.input.preview(h);
            }
            None => self.devices.drag(area, x, y),
        }
    }

    fn release(&mut self) -> Note {
        match self.slider.take() {
            Some(_) => {
                let h = self.input.dragged()?;
                self.input.apply(h)
            }
            None => self.devices.release(),
        }
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        Page::draw(&self.devices, c, r, area, view, hover);
        if !self.is_open() {
            let hover = hover
                .and_then(|h| h.checked_sub(INPUT))
                .and_then(input_page::Hit::from_code);
            c.clip(view, |c| self.input.draw(c, self.below(area), hover));
        }
    }
}

/// A mouse nobody has, for pictures of the page.
fn demo() -> Opened {
    let choice = |options: &[&str], now| Control::Choice {
        options: options.iter().map(|o| o.to_string()).collect(),
        now: Some(now),
    };
    let number = |least, most, step, now, unit| Control::Number {
        least,
        most,
        step,
        now,
        unit,
    };
    let setting = |id: &str, title: &str, sub: &str, control| Setting {
        id: id.into(),
        title: title.into(),
        sub: sub.into(),
        control,
    };
    let section = |title: &str, settings| Section {
        title: title.into(),
        settings,
        ..Default::default()
    };
    let levels = ["Off", "1", "2", "3", "4", "5"];
    let sheet = Sheet {
        notes: vec!["G HUB runs too, and may change back what is set here.".into()],
        sections: vec![
            section(
                "Clicks",
                vec![
                    setting(
                        "act.0",
                        "Left: actuation point",
                        "How deep it is pressed until it clicks: 1 is the lightest touch",
                        number(1, 10, 1, 4, ""),
                    ),
                    setting(
                        "rapid.0",
                        "Left: rapid trigger",
                        "How little it has to come up to be ready again: 1 is the quickest",
                        choice(&levels, 2),
                    ),
                    setting(
                        "feel.0",
                        "Left: click feel",
                        "How strongly it clicks under the finger",
                        choice(&levels, 3),
                    ),
                ],
            ),
            section(
                "Pointer",
                vec![
                    setting(
                        "p.dpi.0",
                        "Stage 1",
                        "0 leaves the stage out",
                        number(0, 44_000, 50, 1600, "DPI"),
                    ),
                    setting(
                        "p.lift",
                        "Lift-off distance",
                        "",
                        choice(&["Low", "Medium"], 0),
                    ),
                ],
            ),
            section(
                "Polling rate",
                vec![setting(
                    "p.rate",
                    "Wireless",
                    "",
                    choice(
                        &[
                            "125 Hz", "250 Hz", "500 Hz", "1000 Hz", "2000 Hz", "4000 Hz",
                            "8000 Hz",
                        ],
                        6,
                    ),
                )],
            ),
            section(
                "Buttons",
                vec![setting(
                    "p.button.3",
                    "Thumb button at the back",
                    "",
                    choice(
                        &[
                            "Back", "Forward", "Copy", "Paste", "Cut", "Undo", "Redo", "Esc",
                        ],
                        0,
                    ),
                )],
            ),
        ],
        ..Default::default()
    };
    Opened {
        info: Info {
            name: "PRO X2 SUPERSTRIKE".into(),
            kind: Kind::Mouse,
            connection: Connection::Receiver,
            battery: Some(Battery {
                percent: 82,
                roughly: false,
                charging: false,
            }),
            ..Default::default()
        },
        sheet: Some(Ok(sheet)),
        unfolded: vec!["p.button.3".into()],
        typing: None,
        acts: Vec::new(),
        queue: Arc::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_on_a_slider() {
        assert_eq!(number_at(1, 10, 1, 0.0), 1);
        assert_eq!(number_at(1, 10, 1, 1.0), 10);
        assert_eq!(number_at(0, 100, 5, 0.52), 50);
        for n in 1..=10 {
            assert_eq!(number_at(1, 10, 1, place(1, 10, n)), n);
        }
    }

    #[test]
    fn the_rows_of_a_device() {
        let mut d = Devices {
            worker: Worker::new(None),
            devices: None,
            open: Some(demo()),
            armed: Armed::default(),
            turned: false,
        };
        let g = d.groups();
        let o = d.open.as_ref().unwrap();
        // Every button says what it does.
        let ids: Vec<usize> = g
            .iter()
            .flat_map(|g| &g.rows)
            .flat_map(|r| {
                let buttons = r.buttons.iter().map(|b| b.id);
                let others = [
                    r.switch.map(|s| s.1),
                    r.pick.map(|p| p.1),
                    r.slider.as_ref().map(|s| s.id),
                    r.field.as_ref().map(|f| f.id),
                ];
                buttons.chain(others.into_iter().flatten())
            })
            .filter(|id| *id >= ACT)
            .collect();
        assert_eq!(ids.len(), o.acts.len());
        let set = |id: usize| match &o.acts[id - ACT] {
            Do::Set(what, v) => Some((what.clone(), v.clone())),
            _ => None,
        };
        assert!(
            ids.iter()
                .any(|i| set(*i) == Some(("p.button.3".into(), Value::Choice(7))))
        );
        assert!(
            ids.iter()
                .any(|i| set(*i) == Some(("p.dpi.0".into(), Value::Number(1650))))
        );
        // A slider that is dragged shows where it is.
        let slider = g
            .iter()
            .flat_map(|g| &g.rows)
            .find_map(|r| r.slider.as_ref());
        let id = slider.unwrap().id;
        let _ = d.slide(id, 1.0, false);
        let c = control(d.open.as_ref().unwrap(), "act.0");
        assert!(matches!(c, Some(Control::Number { now: 10, .. })));
    }

    #[test]
    fn states_in_words() {
        let mut i = Info {
            connection: Connection::Receiver,
            battery: Some(Battery {
                percent: 12,
                roughly: false,
                charging: false,
            }),
            ..Default::default()
        };
        assert_eq!(
            state(&i),
            ("Wireless \u{00B7} Battery 12%".into(), Tone::Warning)
        );
        i.off = true;
        assert!(state(&i).0.contains("switched off"));
        assert_eq!(state(&Info::default()).0, "Connected");
    }
}
