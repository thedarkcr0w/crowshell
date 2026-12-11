//! Settings > Devices & printers: what Windows 7's "Devices and Printers" was. What is
//! connected as pictures, in groups; a click on one shows below it what it is and what can
//! be done with it. A printer's queue, its paper, its name and adding one ([`Views`], in
//! `print_views.rs`) take the page's place until one goes back.
//!
//! Everything is read on workers: devices answer when they like.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_ICONS, GREEN, MUTED, TEXT};
use crow_win32::containers::{self, Container};
use crow_win32::devices::{self, Device, State};
use crow_win32::eject::{self, Drive, Phone};
use crow_win32::printers::{self, Dialog, Printer, PrinterDo};
use crow_win32::scan::{self, Scanner};
use crow_win32::services::StartType;
use crow_win32::{Win, bluetooth, dpi, elevated};

use crate::page::{
    Armed, Button, Group, ListPage, Note, Page, Row, Source, Tone, Worker, button, primary,
};
use crate::print_views::{View, Views};
use crate::tiles::TILE;

pub const BACK: usize = 1;
const ADD: usize = 2;
const TURN_ON: usize = 3;
const SCAN: usize = 4;
const ADD_DEVICE: usize = 5;
const CHOOSES: usize = 6;
const AUTOPLAY: usize = 7;

const QUEUE: usize = 20;
const DEFAULT: usize = 21;
const PAUSE: usize = 22;
const PREFERENCES: usize = 23;
const PROPERTIES: usize = 24;
const TEST: usize = 25;
const RENAME: usize = 26;
const REMOVE: usize = 27;
const PAPER: usize = 28;
const MANAGE: usize = 29;
const UNPAIR: usize = 30;
const SCAN_WITH: usize = 31;
/// Another section: `GO` plus it.
const GO: usize = 100;
/// The drive with a letter: `OPEN` or `EJECT` plus the letter's place in the alphabet.
const OPEN: usize = 300;
const EJECT: usize = 340;
/// The ids of [`Views`] are from here on.
pub const VIEWS: usize = 1000;

/// What was read.
#[derive(Default)]
pub struct All {
    containers: Vec<Container>,
    /// Why there are none.
    sorry: Option<String>,
    /// `None`: the print service does not run.
    pub printers: Option<Vec<Printer>>,
    scanners: Vec<Scanner>,
    paired: Vec<bluetooth::Device>,
    drives: Vec<Drive>,
    phones: Vec<Phone>,
    /// Windows makes the printer used last the default one.
    chooses: bool,
}

/// More about a container.
pub struct More {
    id: String,
    devices: Vec<Device>,
    /// "Driver: Microsoft 10.0".
    driver: String,
}

pub enum Msg {
    Read(Box<All>),
    More(More),
    Note(Note),
    /// For one of the [`Views`].
    View(crate::print_views::Msg),
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Key {
    Container(String),
    Printer(String),
    Scanner(String),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Part {
    Devices,
    Printers,
    Broken,
}

impl Part {
    fn title(self) -> &'static str {
        match self {
            Part::Devices => "Devices",
            Part::Printers => "Printers and scanners",
            Part::Broken => "Not working",
        }
    }
}

/// A picture on the page.
struct Item {
    key: Key,
    part: Part,
    label: String,
    sub: String,
    icon: String,
    glyph: char,
    /// Not connected now.
    dim: bool,
    /// The default printer.
    check: bool,
    problem: bool,
}

pub struct Devices {
    pub all: Option<All>,
    items: Vec<Item>,
    selected: Option<Key>,
    more: HashMap<String, More>,
    pub worker: Worker<Msg>,
    /// Reads what a click asks about.
    looker: Worker<Msg>,
    pub armed: Armed,
    /// What the user waits for.
    pub doing: Option<String>,
    pub views: Views,
}

/// Printers on paper are `PrintFax` to Windows, faxes too.
const PRINTER_KIND: &str = "PrintFax";
const PRINTER_ICON: &str = r"%SystemRoot%\System32\DDORes.dll,-2414";

pub fn read() -> All {
    let (containers, sorry) = match containers::list() {
        Ok(v) => (v, None),
        Err(e) => (Vec::new(), Some(e.message())),
    };
    All {
        containers,
        sorry,
        printers: printers::list().ok(),
        scanners: scan::list().unwrap_or_default(),
        paired: bluetooth::paired().unwrap_or_default(),
        drives: eject::drives(),
        phones: eject::phones(),
        chooses: printers::windows_chooses(),
    }
}

fn read_more(id: &str) -> More {
    let devices = containers::devices(id);
    // The driver of what it is for, rather than of the bus it is on.
    let plain = ["System", "HIDClass", "USB", "SoftwareDevice", "Computer"];
    let main = devices
        .iter()
        .find(|d| !plain.contains(&d.class.key.as_str()))
        .or(devices.first());
    let details = main.and_then(|d| devices::details(&d.id).ok());
    let driver = details.map(|d| {
        let by = d.driver_provider.unwrap_or_default();
        match d.driver_version {
            Some(v) => format!("Driver: {by} {v}"),
            None => String::new(),
        }
    });
    More {
        id: id.into(),
        devices,
        driver: driver.unwrap_or_default(),
    }
}

/// What a container is, in a word or two, and a sign for it (pure; unit tested).
fn kind_of(c: &Container) -> (&'static str, char) {
    const KINDS: [(&str, &str, char); 34] = [
        ("Audio.Headset", "Headset", '\u{E95B}'),
        ("Audio.Headphone", "Headphones", '\u{E7F6}'),
        ("Communication.Headset", "Headset", '\u{E95B}'),
        ("Audio.Microphone", "Microphone", '\u{E720}'),
        ("Audio", "Sound", '\u{E7F5}'),
        ("Communication.Phone", "Phone", '\u{E8EA}'),
        ("Phone", "Phone", '\u{E8EA}'),
        ("Computer.Laptop", "Laptop", '\u{E7F8}'),
        ("Computer", "PC", '\u{E977}'),
        ("Display.Projector", "Projector", '\u{E95D}'),
        ("Display.TV", "TV", '\u{E7F4}'),
        ("Display", "Display", '\u{E7F4}'),
        ("Imaging.Scanner", "Scanner", '\u{E8FE}'),
        ("Imaging.Webcam", "Webcam", '\u{E960}'),
        ("Imaging.Camera", "Camera", '\u{E722}'),
        ("Imaging", "Camera", '\u{E722}'),
        ("Input.Gaming", "Game controller", '\u{E7FC}'),
        ("Input.Mouse", "Mouse", '\u{E962}'),
        ("Input.Keyboard", "Keyboard", '\u{E765}'),
        ("Input.Pen", "Pen", '\u{EDC6}'),
        ("Input.Remote", "Remote control", '\u{E961}'),
        ("Input", "Input device", '\u{E961}'),
        ("Multimedia.PMP", "Music player", '\u{E8D6}'),
        ("Multimedia", "Multimedia device", '\u{E8D6}'),
        ("Network.Bluetooth", "Bluetooth adapter", '\u{E702}'),
        ("Network.Wireless", "Wireless adapter", '\u{E701}'),
        ("Network", "Network device", '\u{E839}'),
        ("PrintFax.Printer.File", "Prints into files", '\u{E749}'),
        ("PrintFax.Fax", "Fax", '\u{E749}'),
        ("PrintFax", "Printer", '\u{E749}'),
        ("Storage.USBFlashDrive", "USB drive", '\u{E88E}'),
        ("Storage", "Drive", '\u{EDA2}'),
        ("Wearable", "Watch", '\u{E917}'),
        ("Toy", "Toy", '\u{E7FC}'),
    ];
    // What is mouse and keyboard at once is usually a mouse's receiver, or a keyboard with
    // extra keys: both are named.
    if c.is("Input.Mouse") && c.is("Input.Keyboard") {
        return ("Keyboard and mouse", '\u{E962}');
    }
    let main = KINDS.iter().find(|(k, ..)| {
        c.kinds.first().is_some_and(|f| {
            f.strip_prefix(k)
                .is_some_and(|r| r.is_empty() || r.starts_with('.'))
        })
    });
    let any = main.or_else(|| KINDS.iter().find(|(k, ..)| c.is(k)));
    any.map_or(("Device", '\u{E772}'), |(_, name, glyph)| (name, *glyph))
}

/// The settings pages that have to do with it.
fn pages_of(c: &Container) -> Vec<(usize, &'static str)> {
    let mut v = Vec::new();
    let mut add = |on: bool, s: usize, label| {
        if on {
            v.push((s, label));
        }
    };
    add(c.is("Display"), crate::SEC_DISPLAY, "Display settings");
    add(
        c.is("Audio") || c.is("Communication.Headset"),
        crate::SEC_SOUND,
        "Sound settings",
    );
    add(
        c.is("Input.Gaming"),
        crate::SEC_GAMEPADS,
        "Test the controller",
    );
    add(
        c.is("Input.Mouse") || c.is("Input.Keyboard"),
        crate::SEC_INPUT,
        "Mouse & keyboard",
    );
    add(c.is("Network.Bluetooth"), crate::SEC_BLUETOOTH, "Bluetooth");
    add(
        c.is("Network.Wireless"),
        crate::SEC_NETWORK,
        "Network settings",
    );
    add(c.is("Storage"), crate::SEC_STORAGE, "Storage");
    add(c.this_pc, crate::SEC_SYSTEM, "About this PC");
    v
}

/// "Generic Monitor (27G64)" is the 27G64.
fn short_name(c: &Container) -> &str {
    match c.name.strip_prefix("Generic Monitor (") {
        Some(rest) => rest.trim_end_matches(')'),
        None => &c.name,
    }
}

/// The pictures of the page, in order (pure; unit tested).
fn items_of(all: &All) -> Vec<Item> {
    let printer_names: Vec<&str> = all
        .printers
        .iter()
        .flatten()
        .map(|p| p.name.as_str())
        .collect();
    let mut items = Vec::new();
    for c in &all.containers {
        let hub = !c.kinds.is_empty() && c.kinds.iter().all(|k| k.starts_with("Component"));
        let printer = c.is(PRINTER_KIND);
        if (hub && !c.problem) || (printer && printer_names.contains(&c.name.as_str())) {
            continue;
        }
        let (what, glyph) = kind_of(c);
        let connected = c.connected || c.this_pc;
        let part = match () {
            _ if c.problem && !c.this_pc => Part::Broken,
            _ if printer || c.is("Imaging.Scanner") => Part::Printers,
            _ => Part::Devices,
        };
        items.push(Item {
            key: Key::Container(c.id.clone()),
            part,
            label: short_name(c).into(),
            sub: match () {
                _ if c.this_pc && c.problem => "Has a problem".into(),
                _ if c.problem => "Not working".into(),
                _ if printer && all.printers.is_none() => "Printing is off".into(),
                _ if !connected => "Not connected".into(),
                _ => what.into(),
            },
            icon: c.icon.clone(),
            glyph,
            dim: !connected,
            check: false,
            problem: c.problem,
        });
    }
    for p in all.printers.iter().flatten() {
        let sub = match (p.trouble, p.jobs) {
            (Some(t), _) => t.to_string(),
            (None, 0) if p.default => "Default printer".into(),
            (None, 0) => "Ready".into(),
            (None, 1) => "1 document waiting".into(),
            (None, n) => format!("{n} documents waiting"),
        };
        let icon = all
            .containers
            .iter()
            .find(|c| c.name == p.name && !c.icon.is_empty());
        items.push(Item {
            key: Key::Printer(p.name.clone()),
            part: Part::Printers,
            label: p.name.clone(),
            sub,
            icon: icon.map_or_else(|| PRINTER_ICON.into(), |c| c.icon.clone()),
            glyph: '\u{E749}',
            dim: p.trouble == Some("Offline"),
            check: p.default,
            problem: p.trouble.is_some(),
        });
    }
    for s in &all.scanners {
        // One that is listed as a device already.
        if items.iter().any(|i| i.label == s.name) {
            continue;
        }
        items.push(Item {
            key: Key::Scanner(s.id.clone()),
            part: Part::Printers,
            label: s.name.clone(),
            sub: "Scanner".into(),
            icon: String::new(),
            glyph: '\u{E8FE}',
            dim: false,
            check: false,
            problem: false,
        });
    }
    // This PC first, what is connected before what is not.
    let first = |i: &Item| match &i.key {
        Key::Container(id) => id != containers::THIS_PC,
        _ => true,
    };
    items.sort_by_cached_key(|i| (i.part, first(i), i.dim, !i.check, i.label.to_lowercase()));
    items
}

impl Devices {
    fn new(win: Option<Win>) -> Self {
        let mut d = Self {
            all: None,
            items: Vec::new(),
            selected: None,
            more: HashMap::new(),
            worker: Worker::new(win),
            looker: Worker::new(win),
            armed: Armed::default(),
            doing: None,
            views: Views::new(win),
        };
        d.refresh();
        d
    }

    fn refresh(&mut self) {
        self.worker.run(|r| r.send(Msg::Read(Box::new(read()))));
        self.views.refresh(&mut self.looker);
    }

    /// Does `f`, then reads everything again.
    pub fn after(&mut self, doing: String, f: impl FnOnce() -> Note + Send + 'static) {
        self.doing = Some(doing);
        self.worker.then(move |r| {
            let note = f();
            r.send(Msg::Read(Box::new(read())));
            r.send(Msg::Note(note));
        });
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        let mut found = self.worker.take();
        found.extend(self.looker.take());
        for m in found {
            match m {
                Msg::Read(all) => {
                    self.items = items_of(&all);
                    self.all = Some(*all);
                }
                Msg::More(m) => {
                    self.more.insert(m.id.clone(), m);
                }
                Msg::Note(n) => {
                    self.doing = None;
                    note = n;
                }
                Msg::View(m) => self.views.take(m),
            }
        }
        if self.views.changed() {
            self.views.refresh(&mut self.looker);
        }
        note
    }

    fn select(&mut self, i: usize) {
        let Some(item) = self.items.get(i) else {
            return;
        };
        if self.selected.as_ref() == Some(&item.key) {
            self.selected = None;
            return;
        }
        self.selected = Some(item.key.clone());
        if let Key::Container(id) = item.key.clone() {
            self.looker.then(move |r| r.send(Msg::More(read_more(&id))));
        }
    }

    /// The one whose details are shown: its place among the pictures.
    fn selected(&self) -> Option<usize> {
        let key = self.selected.as_ref()?;
        self.items.iter().position(|i| i.key == *key)
    }

    fn container(&self) -> Option<&Container> {
        let Some(Key::Container(id)) = &self.selected else {
            return None;
        };
        let all = self.all.as_ref()?;
        all.containers.iter().find(|c| c.id == *id)
    }

    fn printer(&self) -> Option<&Printer> {
        let Some(Key::Printer(name)) = &self.selected else {
            return None;
        };
        self.find_printer(name)
    }

    pub fn find_printer(&self, name: &str) -> Option<&Printer> {
        let all = self.all.as_ref()?;
        all.printers.iter().flatten().find(|p| p.name == name)
    }

    /// The scanner that is selected, and its name.
    fn scanner(&self) -> Option<&Scanner> {
        let all = self.all.as_ref()?;
        match self.selected.as_ref()? {
            Key::Scanner(id) => all.scanners.iter().find(|s| s.id == *id),
            Key::Container(_) => {
                let c = self.container()?;
                all.scanners.iter().find(|s| s.name == c.name)
            }
            Key::Printer(_) => None,
        }
    }

    fn pair(&self) -> Option<&bluetooth::Device> {
        let c = self.container()?;
        let all = self.all.as_ref()?;
        all.paired.iter().find(|d| d.name == c.name)
    }

    /// The rows about what is selected.
    fn details(&self) -> Vec<Group> {
        let Some(item) = self.selected().map(|i| &self.items[i]) else {
            return Vec::new();
        };
        let rows = match &item.key {
            Key::Printer(_) => self.printer_rows(),
            Key::Container(_) => self.container_rows(),
            Key::Scanner(_) => vec![
                Row::new('\u{E8FE}', &item.label, "Scanner").with(vec![primary("Scan", SCAN_WITH)]),
            ],
        };
        vec![Group::new("", rows)]
    }

    fn printer_rows(&self) -> Vec<Row> {
        let Some(p) = self.printer() else {
            return Vec::new();
        };
        let mut sub = match (p.trouble, p.jobs) {
            (Some(t), _) => t.to_string(),
            (None, 0) => "Ready".into(),
            (None, 1) => "1 document waiting".into(),
            (None, n) => format!("{n} documents waiting"),
        };
        if p.default {
            sub.push_str(" \u{B7} Default printer");
        }
        let tone = match p.trouble {
            Some(_) => Tone::Warning,
            None => Tone::Plain,
        };
        let mut place = p.driver.clone();
        for more in [&p.port, &p.location, &p.comment] {
            if !more.is_empty() {
                place.push_str(" \u{B7} ");
                place.push_str(more);
            }
        }
        let mut top = vec![primary("See what's printing", QUEUE)];
        if !p.default {
            top.push(button("Make default", DEFAULT));
        }
        top.push(button(if p.paused { "Resume" } else { "Pause" }, PAUSE));
        let mut last = vec![button("Test page", TEST)];
        // A shared one is named by the PC it is on.
        if !p.shared {
            last.push(button("Rename", RENAME));
        }
        last.push(self.armed.button("Remove", REMOVE));
        vec![
            Row::new('\u{E749}', &p.name, sub)
                .tone(tone)
                .detail(place)
                .with(top),
            Row::new(
                '\u{E7C3}',
                "How it prints",
                "Paper, direction, color, both sides",
            )
            .with(vec![
                button("Paper & color", PAPER),
                button("Preferences", PREFERENCES),
                button("Properties", PROPERTIES),
            ]),
            Row::new(
                '\u{E90F}',
                "The printer itself",
                "Try it, call it something else, or remove it",
            )
            .with(last),
        ]
    }

    fn container_rows(&self) -> Vec<Row> {
        let Some(c) = self.container() else {
            return Vec::new();
        };
        let (what, glyph) = kind_of(c);
        let state = match (c.connected || c.this_pc, c.problem) {
            (_, true) => "Something of it is not working",
            (false, _) => "Not connected",
            (true, _) => "Connected and working",
        };
        let mut sub = format!("{what} \u{B7} {state}");
        for more in [&c.maker, &c.model] {
            let generic = more.is_empty() || more.starts_with("Default") || *more == c.name;
            if !generic {
                sub.push_str(" \u{B7} ");
                sub.push_str(more);
            }
        }
        let tone = match (c.problem, c.connected) {
            (true, _) => Tone::Warning,
            (false, true) => Tone::Good,
            _ => Tone::Plain,
        };
        let more = self.more.get(&c.id);
        let mut buttons: Vec<Button> = Vec::new();
        if c.is(PRINTER_KIND) && self.all.as_ref().is_some_and(|a| a.printers.is_none()) {
            buttons.push(primary("Turn on printing", TURN_ON));
        }
        if self.scanner().is_some() {
            buttons.push(primary("Scan", SCAN_WITH));
        }
        for (s, label) in pages_of(c) {
            buttons.push(button(label, GO + s));
        }
        if self.pair().is_some() {
            buttons.push(self.armed.button("Remove", UNPAIR));
        }
        if c.this_pc {
            buttons.push(button("All devices", MANAGE));
        }
        let mut rows = vec![
            Row::new(glyph, short_name(c), sub)
                .tone(tone)
                .detail(more.map_or_else(|| "Reading\u{2026}".into(), |m| m.driver.clone()))
                .with(buttons),
        ];
        let drives = self.all.iter().flat_map(|a| &a.drives);
        let ours = drives.filter(|d| {
            d.container
                .as_ref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&c.id))
        });
        rows.extend(ours.map(|d| drive_row(d, OPEN, EJECT)));
        let problem = |d: &&Device| matches!(d.state, State::Problem(_));
        let broken: Vec<&Device> = more
            .iter()
            .flat_map(|m| &m.devices)
            .filter(problem)
            .collect();
        for d in broken.iter().take(3) {
            let State::Problem(code) = d.state else {
                continue;
            };
            let (title, help) = devices::problem_text(code);
            rows.push(
                Row::new('\u{E7BA}', format!("{}: {title}", d.name), help)
                    .tone(Tone::Warning)
                    .with(vec![button("Open in Manage", MANAGE)]),
            );
        }
        if broken.len() > 3 {
            let more = format!("And {} more: Manage lists them all", broken.len() - 3);
            rows.push(Row::new('\u{E7BA}', more, ""));
        }
        rows
    }

    /// The rows under the pictures.
    fn below(&self) -> Vec<Group> {
        let mut rows = Vec::new();
        let off = self.all.as_ref().is_some_and(|a| a.printers.is_none());
        if let Some(d) = &self.doing {
            rows.push(Row::new('\u{E895}', d, "This can take a moment"));
        }
        if off {
            rows.push(
                Row::new(
                    '\u{E749}',
                    "Printing is off",
                    "Windows' print service doesn't run, so there are no printers",
                )
                .with(vec![primary("Turn on printing", TURN_ON)]),
            );
        } else {
            rows.push(
                Row::new(
                    '\u{E749}',
                    "Add a printer",
                    "Looks nearby and on the network; or by address, or shared by another PC",
                )
                .with(vec![primary("Add a printer", ADD)]),
            );
        }
        rows.push(
            Row::new(
                '\u{E702}',
                "Add a device",
                "Headphones, a mouse, a controller: by Bluetooth",
            )
            .with(vec![button("Add a device", ADD_DEVICE)]),
        );
        let scanners = self.all.as_ref().map_or(0, |a| a.scanners.len());
        rows.push(
            Row::new(
                '\u{E8FE}',
                "Scan",
                match scanners {
                    0 => "No scanner was found",
                    _ => "A page or a whole stack, as a picture or a PDF",
                },
            )
            .with(vec![button("Scan", SCAN)]),
        );
        let drives: Vec<&Drive> = self.all.iter().flat_map(|a| &a.drives).collect();
        let phones = self.all.iter().flat_map(|a| &a.phones);
        let mut out = vec![Group::new("Add and use", rows)];
        let mut taken: Vec<Row> = drives.iter().map(|d| drive_row(d, OPEN, EJECT)).collect();
        taken.extend(phones.map(|p| {
            let sub = "Its files can't be shown by CrowShell; its maker's app can";
            Row::new('\u{E8EA}', &p.name, sub)
        }));
        if !taken.is_empty() {
            out.push(Group::new("Plugged in", taken));
        }
        if let Some(a) = self.all.as_ref().filter(|_| !off) {
            out.push(Group::new(
                "Default printer",
                vec![
                    Row::new(
                        '\u{E930}',
                        "Let Windows choose the default printer",
                        "The one used last becomes the default",
                    )
                    .switched(a.chooses, CHOOSES),
                ],
            ));
        }
        out.push(Group::new(
            "",
            vec![
                Row::new(
                    '\u{E88E}',
                    "AutoPlay",
                    "What happens when a drive, a card or a disc is put in",
                )
                .with(vec![button("AutoPlay", AUTOPLAY)]),
            ],
        ));
        if let Some(e) = self.all.as_ref().and_then(|a| a.sorry.as_ref()) {
            let sorry = Row::new('\u{E7BA}', "The devices can't be read", e);
            out.insert(0, Group::new("", vec![sorry.tone(Tone::Danger)]));
        }
        if self.all.is_none() {
            let wait = Row::new('\u{E772}', "Looking for devices\u{2026}", "");
            out.insert(0, Group::new("", vec![wait]));
        }
        out
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            BACK => {
                self.views.view = View::All;
                self.refresh();
                return None;
            }
            ADD => {
                let drivers = self.views.add(win);
                self.looker.then(drivers);
                return None;
            }
            TURN_ON => {
                self.after("Turning on printing\u{2026}".into(), turn_on);
                return None;
            }
            SCAN => return crate::open_ours("crowshell-scan.exe"),
            SCAN_WITH => {
                let name = self.scanner().map(|s| s.name.clone()).unwrap_or_default();
                return open_scan(&name);
            }
            ADD_DEVICE => {
                crate::go(win, crate::SEC_BLUETOOTH);
                return None;
            }
            AUTOPLAY => {
                crate::go(win, crate::SEC_AUTOPLAY);
                return None;
            }
            MANAGE => return open_manage(),
            CHOOSES => {
                let on = !self.all.as_ref()?.chooses;
                let r = printers::let_windows_choose(on);
                if let (Ok(()), Some(a)) = (&r, &mut self.all) {
                    a.chooses = on;
                }
                return r.err().map(|e| (e.message(), true));
            }
            UNPAIR => {
                let d = self.pair()?.clone();
                if !self.armed.click(id, win) {
                    return None;
                }
                self.after(format!("Removing {}\u{2026}", d.name), move || {
                    Some(match bluetooth::unpair(&d.id) {
                        Ok(true) => (format!("Removed {}", d.name), false),
                        Ok(false) => (format!("Windows didn't remove {}", d.name), true),
                        Err(e) => (format!("{} was not removed: {}", d.name, e.message()), true),
                    })
                });
                return None;
            }
            n if (GO..GO + crate::SECTIONS.len()).contains(&n) => {
                crate::go(win, n - GO);
                return None;
            }
            n if (OPEN..OPEN + 26).contains(&n) => return open_drive(n - OPEN),
            n if (EJECT..EJECT + 26).contains(&n) => {
                let letter = (b'A' + (n - EJECT) as u8) as char;
                self.after(format!("Taking out {letter}:\u{2026}"), move || {
                    Some(ejected(letter))
                });
                return None;
            }
            n if n >= VIEWS => return self.view_click(n, win),
            _ => {}
        }
        let p = self.printer()?.clone();
        match id {
            PREFERENCES | PROPERTIES | TEST => {
                let d = match id {
                    PREFERENCES => Dialog::Preferences,
                    PROPERTIES => Dialog::Properties,
                    _ => Dialog::TestPage,
                };
                let e = printers::open(&p.name, d).err()?;
                return Some((format!("{}: {}", p.name, e.message()), true));
            }
            QUEUE => {
                self.views.queue(&p.name);
                self.views.refresh(&mut self.looker);
            }
            PAPER => {
                let read = self.views.paper(&p);
                self.looker.then(read);
            }
            RENAME => self.views.rename(&p.name),
            DEFAULT => {
                let name = p.name.clone();
                self.after("Changing the default\u{2026}".into(), move || {
                    let e = printers::set_default(&name).err()?;
                    Some((format!("{name}: {}", e.message()), true))
                });
            }
            PAUSE => self.pause(&p.name, !p.paused),
            REMOVE => {
                if !self.armed.click(id, win) {
                    return None;
                }
                self.after(format!("Removing {}\u{2026}", p.name), move || {
                    let shared = if p.shared { "shared" } else { "" };
                    said(
                        admin("remove", &[&p.name, shared]),
                        &format!("{} was removed", p.name),
                        &format!("{} was not removed", p.name),
                    )
                });
            }
            _ => {}
        }
        None
    }

    /// For snapshots.
    pub fn set_printers(&mut self, v: Vec<Printer>) {
        let mut all = self.all.take().unwrap_or_default();
        all.containers.retain(|c| !c.is(PRINTER_KIND));
        all.printers = Some(v);
        self.items = items_of(&all);
        self.all = Some(all);
    }

    /// For snapshots.
    pub fn select_named(&mut self, name: &str) {
        if let Some(i) = self.items.iter().position(|i| i.label.starts_with(name)) {
            self.select(i);
        }
    }

    pub fn pause(&mut self, name: &str, on: bool) {
        let name = name.to_string();
        let doing = if on { "Pausing" } else { "Going on" };
        self.after(format!("{doing}\u{2026}"), move || {
            said(
                admin(if on { "pause" } else { "resume" }, &[&name]),
                &format!("{name} {}", if on { "is paused" } else { "goes on" }),
                &name,
            )
        });
    }
}

/// A drive that can be taken out.
pub fn drive_row(d: &Drive, open: usize, eject: usize) -> Row {
    let n = (d.letter as u8 - b'A') as usize;
    let sub = format!("{} \u{B7} can be taken out safely here", d.kind.name());
    Row::new('\u{E88E}', d.title(), sub)
        .with(vec![button("Open", open + n), button("Eject", eject + n)])
}

/// Opens a drive in Files; `n` is the place of its letter.
pub fn open_drive(n: usize) -> Note {
    let root = format!("{}:\\", (b'A' + n as u8) as char);
    let e = crow_win32::shell::open(&root).err()?;
    Some((format!("Can't open it: {}", e.message()), true))
}

/// Takes a drive out: what to say of it.
pub fn ejected(letter: char) -> (String, bool) {
    match eject::eject(letter) {
        Ok(()) => (format!("{letter}: can be taken out now"), false),
        Err(e) => (format!("{letter}: stays in: {e}"), true),
    }
}

fn open_manage() -> Note {
    start("crowshell-manage.exe", "devices")
}

/// The Scan app, with a scanner chosen.
fn open_scan(name: &str) -> Note {
    start("crowshell-scan.exe", &format!("\"{name}\""))
}

fn start(exe: &str, args: &str) -> Note {
    let Some(path) = crow_win32::filesapp::companion(exe) else {
        return Some((format!("{exe} is not next to Settings."), true));
    };
    let e = crow_win32::shell::run(&path.to_string_lossy(), args).err()?;
    Some((format!("Can't start it: {}", e.message()), true))
}

/// What to say after something that may have needed an administrator.
pub fn said(r: crow_win32::Result<()>, good: &str, bad: &str) -> Note {
    Some(match r {
        Ok(()) => (good.into(), false),
        Err(e) if elevated::cancelled(&e) => ("Nothing was changed".into(), false),
        Err(e) => (format!("{bad}: {}", e.message()), true),
    })
}

/// Sets the print service to start with Windows and starts it.
fn turn_on() -> Note {
    let r = crate::background_page::change("Spooler", StartType::Automatic);
    if r.is_ok() {
        // It takes a moment to come up.
        for _ in 0..20 {
            if printers::list().is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    said(r, "Printing is on", "Printing stays off")
}

// --- As an administrator ----------------------------------------------------------------------

/// Does something with printers; again as an administrator when Windows wants one.
pub fn admin(what: &str, args: &[&str]) -> crow_win32::Result<()> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    // Adding one always needs an administrator.
    let first = match what {
        "network" | "port" => Err(None),
        _ => perform(what, &args).map_err(Some),
    };
    match first {
        Err(e) if e.as_ref().is_none_or(printers::denied) => {
            let mut line = format!("--printer {what}");
            for a in &args {
                line.push(' ');
                line.push_str(&quoted(a).ok_or_else(crow_win32::Error::empty)?);
            }
            elevated::error_of(elevated::run(&elevated::this()?, &line)?)
        }
        r => r.map_err(|e| e.unwrap_or_else(crow_win32::Error::empty)),
    }
}

/// An argument of a command line (pure; unit tested). No name of a printer has a quotation
/// mark in it.
fn quoted(a: &str) -> Option<String> {
    if a.contains('"') {
        return None;
    }
    // Backslashes before the closing mark would hide it.
    let end = a.len() - a.trim_end_matches('\\').len();
    Some(format!("\"{a}{}\"", "\\".repeat(end)))
}

fn perform(what: &str, args: &[String]) -> crow_win32::Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match (what, args.as_slice()) {
        ("pause", [p]) => printers::control(p, PrinterDo::Pause),
        ("resume", [p]) => printers::control(p, PrinterDo::Resume),
        ("empty", [p]) => printers::control(p, PrinterDo::Empty),
        ("remove", [p, shared]) => printers::remove(p, !shared.is_empty()),
        ("rename", [p, to]) => printers::rename(p, to),
        ("network", [address, driver, name]) => {
            printers::add_printer(printers::Place::Address(address), driver, name)
        }
        ("port", [port, driver, name]) => {
            printers::add_printer(printers::Place::Port(port), driver, name)
        }
        _ => Err(crow_win32::Error::empty()),
    }
}

/// `--printer WHAT ARGUMENTS...`, run elevated by [`admin`]: the exit code.
pub fn command(what: &str, args: &[String]) -> u32 {
    elevated::code_of(&perform(what, args))
}

// --- The page ---------------------------------------------------------------------------------

type Shared = Rc<RefCell<Devices>>;

/// The rows about what is selected, between the pictures.
struct Details(Shared);

impl Source for Details {
    fn groups(&mut self) -> Vec<Group> {
        let d = self.0.borrow();
        match d.views.view {
            View::All => d.details(),
            _ => Vec::new(),
        }
    }
    fn click(&mut self, _: usize, _: Win) -> Note {
        None
    }
}

/// The rows under the pictures, or of the view that took their place.
struct Below(Shared);

impl Source for Below {
    fn groups(&mut self) -> Vec<Group> {
        let d = self.0.borrow();
        match d.views.view {
            View::All => d.below(),
            _ => d.view_groups(),
        }
    }
    fn click(&mut self, _: usize, _: Win) -> Note {
        None
    }
}

const GAP: f32 = 12.0;
const LEAST_W: f32 = 132.0;
const PICTURE_H: f32 = 92.0;
const LABEL_H: f32 = 48.0;
const HEAD_H: f32 = 34.0;

pub struct DevicesPage {
    it: Shared,
    details: ListPage<Details>,
    below: ListPage<Below>,
    pictures: HashMap<String, Option<Image>>,
    renderer: Renderer,
    head: TextStyle,
    label: TextStyle,
    sub: TextStyle,
    glyph: TextStyle,
    badge: TextStyle,
}

/// Where everything is.
struct Places {
    /// The headings of the groups.
    heads: Vec<(Rect, &'static str)>,
    tiles: Vec<Rect>,
    details: Rect,
    below: Rect,
}

impl DevicesPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as B};
        let it: Shared = Rc::new(RefCell::new(Devices::new(win)));
        Ok(Self {
            details: ListPage::new(r, Details(it.clone()))?,
            below: ListPage::new(r, Below(it.clone()))?,
            it,
            pictures: HashMap::new(),
            renderer: r.clone(),
            head: r.text_style(FONT, 12.5, B, Align::Leading)?,
            label: r.text_style(FONT, 12.0, N, Align::Center)?,
            sub: r.text_style(FONT, 11.0, N, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 36.0, N, Align::Center)?,
            badge: r.text_style(FONT_ICONS, 9.0, B, Align::Center)?,
        })
    }

    fn reload(&mut self) {
        self.details.reload();
        self.below.reload();
        let icons: Vec<String> = self
            .it
            .borrow()
            .items
            .iter()
            .map(|i| i.icon.clone())
            .collect();
        let px = dpi::to_px(PICTURE_H, dpi::system_dpi()).clamp(96, 256) as u32;
        for icon in icons {
            let r = &self.renderer;
            self.pictures.entry(icon).or_insert_with_key(|icon| {
                let i = containers::picture(icon, px)?;
                r.image_from_icon(&i).ok()
            });
        }
    }

    fn places(&self, area: Rect) -> Places {
        let it = self.it.borrow();
        let mut p = Places {
            heads: Vec::new(),
            tiles: Vec::new(),
            details: Rect::new(area.x, area.y, area.w, 0.0),
            below: area,
        };
        if !matches!(it.views.view, View::All) {
            return p;
        }
        let cols = ((area.w + GAP) / (LEAST_W + GAP)).floor().max(1.0) as usize;
        let w = (area.w - GAP * (cols as f32 - 1.0)) / cols as f32;
        let selected = it.selected();
        let mut y = area.y;
        let mut i = 0;
        while let Some(first) = it.items.get(i) {
            let part = first.part;
            let n = it.items[i..].iter().take_while(|t| t.part == part).count();
            let head = Rect::new(area.x + 2.0, y, area.w - 4.0, HEAD_H);
            p.heads.push((head, part.title()));
            y += HEAD_H;
            for row in (i..i + n).step_by(cols) {
                let end = (row + cols).min(i + n);
                for k in row..end {
                    let x = area.x + (k - row) as f32 * (w + GAP);
                    p.tiles.push(Rect::new(x, y, w, PICTURE_H + LABEL_H));
                }
                y += PICTURE_H + LABEL_H + GAP;
                if selected.is_some_and(|s| (row..end).contains(&s)) {
                    let h = self.details.height(area);
                    p.details = Rect::new(area.x, y, area.w, h);
                    y += h;
                }
            }
            i += n;
        }
        p.below = Rect::new(area.x, y, area.w, area.h);
        p
    }
}

impl Page for DevicesPage {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        self.below.place(self.places(area).below, title)
    }

    fn refresh(&mut self) {
        self.it.borrow_mut().refresh();
        self.reload();
    }

    fn woke(&mut self) -> Note {
        let note = self.it.borrow_mut().take();
        self.reload();
        note
    }

    fn busy(&self) -> bool {
        self.it.borrow().doing.is_some()
    }

    fn settle(&mut self) {
        let demo = std::env::var("CROWSHELL_SNAPSHOT_PRINTERS").unwrap_or_default();
        {
            let mut it = self.it.borrow_mut();
            let _ = it.take();
            it.show(&demo);
            let _ = it.take();
        }
        self.reload();
    }

    fn height(&self, area: Rect) -> f32 {
        let below = self.places(area).below;
        below.y - area.y + self.below.height(below)
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        let p = self.places(area);
        if let Some(i) = p.tiles.iter().position(|r| r.contains(x, y)) {
            return Some(TILE + i);
        }
        if p.details.contains(x, y) {
            return self.details.hit(p.details, x, y);
        }
        self.below.hit(p.below, x, y)
    }

    fn typing(&self) -> Option<usize> {
        self.details.typing().or_else(|| self.below.typing())
    }

    fn is_field(&self, hit: usize) -> bool {
        self.details.is_field(hit) || self.below.is_field(hit)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        let note = {
            let mut it = self.it.borrow_mut();
            match hit.checked_sub(TILE) {
                Some(i) => {
                    it.select(i);
                    None
                }
                None => it.click(hit, win),
            }
        };
        self.reload();
        note
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let note = self.it.borrow_mut().view_typed(c)?;
        self.reload();
        Some(note)
    }

    fn pasted(&mut self, text: &str) {
        self.it.borrow_mut().views.pasted(text);
        self.reload();
    }

    fn minimized(&self) {
        self.pictures.values().flatten().for_each(Image::release);
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        let p = self.places(area);
        let utf16 = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        for (at, title) in &p.heads {
            c.text(&utf16(title), &self.head, *at, MUTED);
        }
        let it = self.it.borrow();
        let selected = it.selected();
        for (i, (t, at)) in it.items.iter().zip(&p.tiles).enumerate() {
            if at.bottom() < view.y || at.y > view.bottom() {
                continue;
            }
            let hot = hover == Some(TILE + i);
            let on = selected == Some(i);
            let pic = Rect::new(at.x, at.y, at.w, PICTURE_H);
            c.fill_round_rect(pic, 12.0, if hot { CARD_HOVER } else { CARD });
            let alpha = if t.dim { 0.4 } else { 1.0 };
            match self.pictures.get(&t.icon) {
                Some(Some(img)) => {
                    let s = PICTURE_H - 24.0;
                    let r = Rect::new(pic.x + (pic.w - s) / 2.0, pic.y + 12.0, s, s);
                    c.photo(img, r, alpha, false);
                }
                _ => c.text(
                    &utf16(&t.glyph.to_string()),
                    &self.glyph,
                    pic,
                    TEXT.with_alpha(alpha),
                ),
            }
            let badge = match (t.problem, t.check) {
                (true, _) => Some((AMBER, '\u{E7BA}')),
                (_, true) => Some((GREEN, '\u{E73E}')),
                _ => None,
            };
            if let Some((color, g)) = badge {
                let (bx, by) = (pic.right() - 20.0, pic.bottom() - 18.0);
                c.fill_ellipse(bx, by, 9.0, 9.0, color);
                let r = Rect::new(bx - 9.0, by - 9.0, 18.0, 18.0);
                c.text(
                    &utf16(&g.to_string()),
                    &self.badge,
                    r,
                    Color::rgba(20, 20, 24, 1.0),
                );
            }
            if on {
                c.stroke_round_rect(pic.inset(1.5, 1.5), 10.5, ACCENT, 3.0);
            } else if hot {
                c.stroke_round_rect(pic.inset(1.0, 1.0), 11.0, TEXT.with_alpha(0.7), 2.0);
            }
            let color = if t.dim && !on && !hot { MUTED } else { TEXT };
            let label = Rect::new(at.x, pic.bottom() + 5.0, at.w, 20.0);
            c.text(&utf16(&t.label), &self.label, label, color);
            let sub = Rect::new(at.x, pic.bottom() + 24.0, at.w, 18.0);
            let color = if t.problem {
                AMBER
            } else if t.dim {
                FAINT
            } else {
                MUTED
            };
            c.text(&utf16(&t.sub), &self.sub, sub, color);
        }
        let rows = hover.filter(|h| *h < TILE);
        if p.details.h > 0.0 {
            self.details.draw(c, r, p.details, view, rows);
        }
        self.below.draw(c, r, p.below, view, rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn container(id: &str, name: &str, kinds: &[&str]) -> Container {
        Container {
            id: id.into(),
            name: name.into(),
            kinds: kinds.iter().map(|k| k.to_string()).collect(),
            connected: true,
            ..Default::default()
        }
    }

    fn printer(name: &str, default: bool) -> Printer {
        Printer {
            name: name.into(),
            driver: "D".into(),
            port: "P".into(),
            jobs: 0,
            trouble: None,
            default,
            paused: false,
            shared: false,
            location: String::new(),
            comment: String::new(),
        }
    }

    #[test]
    fn devices_are_in_groups() {
        let mut broken = container("{b}", "Webcam", &["Imaging.Webcam"]);
        broken.problem = true;
        let mut pc = container(containers::THIS_PC, "ZED-PC", &["Computer.Desktop"]);
        pc.this_pc = true;
        pc.problem = true;
        let all = All {
            containers: vec![
                container("{h}", "Hub", &["Component.Hub.USB"]),
                broken,
                container("{m}", "Mouse", &["Input.Mouse"]),
                container("{p}", "Laser", &["PrintFax.Printer"]),
                pc,
            ],
            printers: Some(vec![printer("Ink", false), printer("Laser", true)]),
            ..Default::default()
        };
        let items = items_of(&all);
        let found: Vec<(Part, &str)> = items.iter().map(|i| (i.part, i.label.as_str())).collect();
        assert_eq!(
            found,
            [
                (Part::Devices, "ZED-PC"),
                (Part::Devices, "Mouse"),
                (Part::Printers, "Laser"),
                (Part::Printers, "Ink"),
                (Part::Broken, "Webcam"),
            ]
        );
        assert!(items[2].check);
    }

    #[test]
    fn things_have_names() {
        let word = |k: &[&str]| kind_of(&container("", "", k)).0;
        assert_eq!(word(&["Display.Monitor", "Audio"]), "Display");
        assert_eq!(word(&["Audio.Headset"]), "Headset");
        assert_eq!(
            word(&["Input.Keyboard", "Input.Mouse"]),
            "Keyboard and mouse"
        );
        assert_eq!(word(&["Nothing.Known"]), "Device");
        let m = container("", "Generic Monitor (27G64)", &[]);
        assert_eq!(short_name(&m), "27G64");
    }

    #[test]
    fn arguments_are_quoted() {
        assert_eq!(quoted("My printer").as_deref(), Some("\"My printer\""));
        assert_eq!(quoted("a\\").as_deref(), Some("\"a\\\\\""));
        assert_eq!(quoted("a\"b"), None);
        assert_ne!(command("nonsense", &[]), 0);
    }
}
