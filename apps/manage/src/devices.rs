//! Devices: what Device Manager shows. The devices by class, with those that have a problem
//! first and in words; turning one off or on, uninstalling it, scanning for new ones.

use std::collections::{HashMap, HashSet};

use crow_render::{Color, Rect};
use crow_theme::{ACCENT, AMBER, GREEN, MUTED};
use crow_ui::menu::Entry;
use crow_win32::Win;
use crow_win32::devices::{self, Details, Device, Done, State};
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::msg::{VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP};

use crate::kit::{
    self, Armed, Cx, Field, GAP, Id, Kind, Note, PANE_W, Pane, Tree, TreeRow, Typed, Ui, Worker,
    button,
};
use crate::{Page, Tool};

const TREE: u16 = 1; // and 2, its chevrons
const CTL: u16 = 3;
const C_SEARCH: usize = 0;
const C_HIDDEN: usize = 1;
const C_SCAN: usize = 2;
const C_POWER: usize = 3;
const C_UNINSTALL: usize = 4;
const C_COPY: usize = 5;
const C_OLD: usize = 6;
const C_DRIVER: usize = 7;
const C_BACK: usize = 8;

/// Key of the group of devices with problems.
const TROUBLE: &str = "!trouble";

enum Reply {
    List(Result<Vec<Device>, String>),
    Details(String, Result<Box<Details>, String>),
    Done(Note),
}

/// What a row of the tree is.
#[derive(Clone, PartialEq, Eq)]
enum Item {
    Group(String),
    Device(usize),
}

pub struct Devices {
    worker: Worker<Reply>,
    list: Vec<Device>,
    error: Option<String>,
    hidden: bool,
    search: Field,
    open: HashSet<String>,
    tree: Tree,
    items: Vec<Item>,
    details: HashMap<String, Details>,
    /// The device whose details are being read.
    reading: Option<String>,
    pane: Pane,
    armed: Armed,
    note: Option<Note>,
    first: bool,
}

fn glyph(class: &str) -> char {
    match class.to_lowercase().as_str() {
        "audioendpoint" | "media" | "audioprocessingobject" => '\u{E767}',
        "battery" => '\u{E83F}',
        "biometric" => '\u{E928}',
        "bluetooth" => '\u{E702}',
        "camera" | "image" => '\u{E722}',
        "cdrom" => '\u{E958}',
        "computer" => '\u{E977}',
        "diskdrive" | "volume" | "volumesnapshot" | "scsiadapter" | "hdc" => '\u{EDA2}',
        "display" => '\u{F211}',
        "firmware" | "securitydevices" => '\u{E83D}',
        "hidclass" => '\u{E961}',
        "keyboard" => '\u{E765}',
        "monitor" => '\u{E7F4}',
        "mouse" => '\u{E962}',
        "net" | "netclient" | "netservice" | "nettrans" => '\u{E839}',
        "ports" => '\u{E88E}',
        "printer" | "printqueue" => '\u{E749}',
        "processor" => '\u{E950}',
        "sensor" => '\u{E957}',
        "smartcardreader" | "smartcard" => '\u{E8C7}',
        "softwaredevice" | "softwarecomponent" | "extension" => '\u{E74C}',
        "system" => '\u{E770}',
        "usb" | "usbdevice" => '\u{E88E}',
        "wpd" => '\u{E8EA}',
        TROUBLE => '\u{E7BA}',
        _ => '\u{E9CE}',
    }
}

/// How a device is doing, for the list: words (none when all is well) and their color.
fn state_words(s: State) -> (&'static str, Color) {
    match s {
        State::Working => ("", GREEN),
        State::Idle => ("", MUTED),
        State::Disabled => ("Off", MUTED),
        State::Problem(code) => (devices::problem_text(code).0, AMBER),
        State::Absent => ("Not connected", MUTED),
    }
}

impl Devices {
    pub fn new() -> Self {
        Self {
            worker: Worker::new(),
            list: Vec::new(),
            error: None,
            hidden: false,
            search: Field::default(),
            open: HashSet::from([TROUBLE.to_string()]),
            tree: Tree::new(TREE),
            items: Vec::new(),
            details: HashMap::new(),
            reading: None,
            pane: Pane::default(),
            armed: Armed::default(),
            note: None,
            first: true,
        }
    }

    fn selected(&self) -> Option<&Device> {
        let k = self.tree.selected.as_ref()?;
        // Devices with problems are listed twice; their second key starts with "!".
        let id = k.strip_prefix('!').unwrap_or(k);
        self.list.iter().find(|d| d.id == id)
    }

    /// Lays the rows out again: after a change of the list, the search or an open group.
    fn arrange(&mut self) {
        let q = self.search.text.to_lowercase();
        let shown: Vec<usize> = (0..self.list.len())
            .filter(|&i| {
                let d = &self.list[i];
                (self.hidden || !d.hidden)
                    && (q.is_empty()
                        || d.name.to_lowercase().contains(&q)
                        || d.class.name.to_lowercase().contains(&q)
                        || d.id.to_lowercase().contains(&q))
            })
            .collect();
        let mut groups: Vec<(String, String, Vec<usize>)> = Vec::new();
        let trouble: Vec<usize> = shown
            .iter()
            .copied()
            .filter(|&i| matches!(self.list[i].state, State::Problem(_)))
            .collect();
        if !trouble.is_empty() {
            groups.push((TROUBLE.into(), "Needs attention".into(), trouble));
        }
        for i in shown {
            let c = &self.list[i].class;
            match groups.iter_mut().find(|g| g.1 == c.name) {
                Some(g) => g.2.push(i),
                None => groups.push((c.key.clone(), c.name.clone(), vec![i])),
            }
        }
        self.tree.rows.clear();
        self.items.clear();
        for (key, name, members) in groups {
            let trouble = key == TROUBLE;
            let gkey = format!("class:{key}");
            let open = !q.is_empty() || self.open.contains(&key);
            let off = members
                .iter()
                .filter(|&&i| matches!(self.list[i].state, State::Problem(_)))
                .count();
            self.tree.rows.push(TreeRow {
                key: gkey,
                depth: 0,
                open: Some(open),
                glyph: Some((glyph(&key), if trouble { AMBER } else { ACCENT })),
                label: name,
                right: if off > 0 && !trouble {
                    kit::count(off, "problem", "problems")
                } else {
                    members.len().to_string()
                },
                right_color: if off > 0 && !trouble { AMBER } else { MUTED },
                dim: false,
            });
            self.items.push(Item::Group(key));
            if !open {
                continue;
            }
            for i in members {
                let d = &self.list[i];
                let (words, color) = state_words(d.state);
                self.tree.rows.push(TreeRow {
                    key: if trouble {
                        format!("!{}", d.id)
                    } else {
                        d.id.clone()
                    },
                    depth: 1,
                    open: None,
                    glyph: Some((kit::DOT, color)),
                    label: d.name.clone(),
                    right: words.into(),
                    right_color: color,
                    dim: matches!(d.state, State::Absent | State::Disabled),
                });
                self.items.push(Item::Device(i));
            }
        }
        self.show_selected();
    }

    /// Fills the pane for what is selected.
    fn show_selected(&mut self) {
        let Some(d) = self.selected().cloned() else {
            return;
        };
        let mut p = Pane::new(d.name.clone(), d.class.name.clone());
        p.status = Some(match d.state {
            State::Working => (GREEN, "This device is working.".into()),
            State::Idle => (MUTED, "No driver runs it, and none is missing.".into()),
            State::Absent => (
                MUTED,
                "Not connected. Windows remembers its settings.".into(),
            ),
            State::Disabled => (MUTED, "Turned off.".into()),
            State::Problem(code) => {
                let (what, help) = devices::problem_text(code);
                (AMBER, format!("{what} (code {code}). {help}"))
            }
        });
        if let Some(x) = self.details.get(&d.id) {
            let opt = |o: &Option<String>| o.clone().unwrap_or_default();
            p.fact("Made by", opt(&x.manufacturer));
            let mut driver = opt(&x.driver_provider);
            if let Some(v) = &x.driver_version {
                driver.push_str(if driver.is_empty() { "" } else { ", version " });
                driver.push_str(v);
            }
            if let Some(t) = x.driver_date.and_then(crow_win32::clock::from_file_time) {
                let date = String::from_utf16_lossy(&t.date_short());
                driver.push_str(&format!(", {date}"));
            }
            p.fact("Driver", driver);
            let mut files = opt(&x.driver_inf);
            if let Some(s) = &x.service {
                files.push_str(&format!(
                    "{}service {s}",
                    if files.is_empty() { "" } else { ", " }
                ));
            }
            p.fact("Driver package", files);
            p.fact("Location", opt(&x.location));
            p.fact("Connected to", opt(&x.parent));
            p.fact("Device instance", d.id.clone());
            p.fact("Hardware ids", x.hardware_ids.join("\n"));
            p.fact("Compatible ids", x.compatible_ids.join("\n"));
        }
        let shield = |g: char| {
            if crow_win32::elevation::elevated() {
                g
            } else {
                '\u{EA18}'
            }
        };
        if d.state == State::Disabled {
            p.buttons.push(button(
                Some(shield('\u{E7E8}')),
                "Turn on",
                Id::Ctl(CTL, C_POWER),
                Kind::Primary,
            ));
        } else if d.can_disable && d.state != State::Absent {
            p.buttons.push(self.armed.button(
                shield('\u{E7E8}'),
                "Turn off",
                &["Really turn off?"],
                &format!("off {}", d.id),
                Id::Ctl(CTL, C_POWER),
            ));
        }
        p.buttons.push(self.armed.button(
            shield('\u{E74D}'),
            if d.state == State::Absent {
                "Forget"
            } else {
                "Uninstall"
            },
            &["Really uninstall?"],
            &format!("uninstall {}", d.id),
            Id::Ctl(CTL, C_UNINSTALL),
        ));
        if d.state != State::Absent {
            p.buttons.push(button(
                Some(shield('\u{E896}')),
                "Install a driver",
                Id::Ctl(CTL, C_DRIVER),
                Kind::Normal,
            ));
            p.buttons.push(self.armed.button(
                shield('\u{E7A7}'),
                "Previous driver",
                &["Really go back?"],
                &format!("back {}", d.id),
                Id::Ctl(CTL, C_BACK),
            ));
        }
        p.buttons.push(button(
            Some('\u{E8C8}'),
            "Copy",
            Id::Ctl(CTL, C_COPY),
            Kind::Normal,
        ));
        p.buttons.push(button(
            Some('\u{E8A7}'),
            "Device Manager",
            Id::Ctl(CTL, C_OLD),
            Kind::Normal,
        ));
        self.pane.show(p);
    }

    /// Reads the details of the selected device, if that was not done yet.
    fn read_details(&mut self, win: Option<Win>) {
        if let Some(d) = self.selected()
            && !self.details.contains_key(&d.id)
            && self.reading.as_ref() != Some(&d.id)
        {
            let id = d.id.clone();
            self.reading = Some(id.clone());
            self.worker.run(win, move |send| {
                let r = devices::details(&id).map(Box::new).map_err(|e| e.message());
                send(Reply::Details(id, r));
            });
        }
        self.show_selected();
    }

    fn select(&mut self, i: usize, win: Option<Win>) {
        match self.items.get(i) {
            Some(Item::Group(key)) => {
                if !self.open.remove(key) {
                    self.open.insert(key.clone());
                }
                self.tree.selected = Some(self.tree.rows[i].key.clone());
                self.arrange();
            }
            Some(Item::Device(_)) => {
                let key = self.tree.rows[i].key.clone();
                if self.tree.selected.as_ref() != Some(&key) {
                    self.armed.clear();
                }
                self.tree.selected = Some(key);
                self.read_details(win);
            }
            None => {}
        }
    }

    /// Changes the selected device on a worker, then reads the list again.
    fn change(
        &mut self,
        win: Option<Win>,
        did: &'static str,
        could_not: &'static str,
        f: fn(&str) -> crow_win32::Result<Done>,
    ) {
        let Some(d) = self.selected() else { return };
        let (id, name, hidden) = (d.id.clone(), d.name.clone(), self.hidden);
        self.note = Some(Note::Info(format!("Working on {name}…")));
        self.worker.act(win, move |send| {
            send(Reply::Done(match f(&id) {
                Ok(Done::Now) => Note::Info(format!("{did} {name}.")),
                Ok(Done::AfterRestart) => {
                    Note::Info(format!("{did} {name}. Windows finishes with a restart."))
                }
                Err(e) => Note::failed(&format!("{could_not} {name}"), &e),
            }));
            send(Reply::List(devices::list(hidden).map_err(|e| e.message())));
        });
    }

    /// Whether the rights a change needs are there; says so otherwise.
    fn allowed(&mut self, what: &str) -> bool {
        let yes = crow_win32::elevation::elevated();
        if !yes {
            self.note = Some(Note::Admin(format!(
                "{what} a device needs administrator rights."
            )));
        }
        yes
    }

    fn power(&mut self, win: Option<Win>) {
        let Some(d) = self.selected() else { return };
        let (off, what) = (d.state != State::Disabled, format!("off {}", d.id));
        if off {
            if self.allowed("Turning off") && self.armed.press(&what, 2) {
                self.change(win, "Turned off", "Can't turn off", |id| {
                    devices::set_enabled(id, false)
                });
            }
        } else if self.allowed("Turning on") {
            self.change(win, "Turned on", "Can't turn on", |id| {
                devices::set_enabled(id, true)
            });
        }
        self.show_selected();
    }

    fn uninstall(&mut self, win: Option<Win>) {
        let Some(d) = self.selected() else { return };
        let what = format!("uninstall {}", d.id);
        if self.allowed("Uninstalling") && self.armed.press(&what, 2) {
            self.change(win, "Uninstalled", "Can't uninstall", devices::uninstall);
        }
        self.show_selected();
    }

    /// Installs the driver for the selected device from a folder the user chooses, or goes
    /// back to the one before.
    fn driver(&mut self, win: Option<Win>, back: bool) {
        let Some(d) = self.selected() else { return };
        let (id, name) = (d.id.clone(), d.name.clone());
        let what = format!("back {id}");
        if !self.allowed("Changing the driver of") || back && !self.armed.press(&what, 2) {
            self.show_selected();
            return;
        }
        let hidden = self.hidden;
        self.note = Some(Note::Info(match back {
            true => format!("Going back to the previous driver of {name}…"),
            false => "Choose the folder with the driver…".into(),
        }));
        self.details.remove(&id);
        self.worker.act(win, move |send| {
            let done = if back {
                devices::roll_back(&id)
            } else {
                let chosen = filesapp::pick(&Picker {
                    what: Pick::Folder,
                    title: format!("Driver of {name}"),
                    ..Default::default()
                });
                match chosen.ok().and_then(|v| v.into_iter().next()) {
                    Some(dir) => devices::install_driver(&id, &dir),
                    None => return send(Reply::Done(Note::Info("Nothing was changed.".into()))),
                }
            };
            send(Reply::Done(match done {
                Ok(Done::Now) => Note::Info(format!("{name} has another driver now.")),
                Ok(Done::AfterRestart) => {
                    Note::Info(format!("{name} has another driver after a restart."))
                }
                Err(e) => Note::Bad(format!("The driver stays: {e}")),
            }));
            send(Reply::List(devices::list(hidden).map_err(|e| e.message())));
        });
        self.show_selected();
    }

    fn scan(&mut self, win: Option<Win>) {
        let hidden = self.hidden;
        self.note = Some(Note::Info("Looking for devices…".into()));
        self.worker.run(win, move |send| {
            send(Reply::Done(match devices::rescan() {
                Ok(()) => Note::Info("Windows looked at every connection again.".into()),
                Err(e) => Note::failed("Can't scan", &e),
            }));
            send(Reply::List(devices::list(hidden).map_err(|e| e.message())));
        });
    }
}

impl Tool for Devices {
    fn refresh(&mut self, win: Option<Win>) {
        let hidden = self.hidden;
        self.details.clear();
        self.reading = None;
        self.worker.run(win, move |send| {
            send(Reply::List(devices::list(hidden).map_err(|e| e.message())));
        });
    }

    fn poll(&mut self, win: Option<Win>) {
        for r in self.worker.poll() {
            match r {
                Reply::List(Ok(list)) => {
                    self.error = None;
                    self.list = list;
                    self.first = false;
                    self.arrange();
                    self.read_details(win);
                }
                Reply::List(Err(e)) => {
                    self.first = false;
                    self.error = Some(e);
                }
                Reply::Details(id, r) => {
                    if self.reading.as_ref() == Some(&id) {
                        self.reading = None;
                    }
                    if let Ok(d) = r {
                        self.details.insert(id, *d);
                    }
                    self.show_selected();
                }
                Reply::Done(note) => self.note = Some(note),
            }
        }
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>, page: Page) {
        if self.armed.waiting() {
            self.show_selected(); // the question goes away by itself
        }
        let bar = page.bar;
        let w = 240.0_f32.min(bar.w);
        let field = Rect::new(bar.right() - w, bar.y, w, bar.h);
        let buttons = [
            button(
                Some('\u{E7B3}'),
                "Hidden",
                Id::Ctl(CTL, C_HIDDEN),
                Kind::Toggle(self.hidden),
            ),
            button(
                Some('\u{E72C}'),
                "Scan for devices",
                Id::Ctl(CTL, C_SCAN),
                Kind::Normal,
            ),
        ];
        ui.buttons_right(field.x - 8.0, bar.y, bar.h, &buttons);
        let id = Id::Ctl(CTL, C_SEARCH);
        self.search
            .draw(ui, field, id, true, Some('\u{E721}'), "Search devices");

        let b = page.body;
        let list = Rect::new(b.x, b.y, b.w - PANE_W - GAP, b.h);
        let pane = Rect::new(list.right() + GAP, b.y, PANE_W, b.h);
        if let Some(e) = &self.error {
            ui.empty(list, &format!("Windows does not list the devices: {e}"));
        } else if self.first {
            ui.empty(list, "Reading the devices…");
        } else if self.tree.rows.is_empty() {
            ui.empty(list, "No device matches.");
        }
        self.tree.draw(ui, list);
        if self.selected().is_some() {
            self.pane.draw(ui, pane);
        } else {
            Pane::draw_empty(ui, pane, "Select a device.");
        }
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            Id::Ctl(k, i) if k == TREE || k == TREE + 1 => self.select(i, cx.win),
            Id::Ctl(CTL, C_SEARCH) => self.search.click(cx),
            Id::Ctl(CTL, C_HIDDEN) => {
                self.hidden = !self.hidden;
                self.refresh(cx.win);
            }
            Id::Ctl(CTL, C_SCAN) => self.scan(cx.win),
            Id::Ctl(CTL, C_POWER) => self.power(cx.win),
            Id::Ctl(CTL, C_UNINSTALL) => self.uninstall(cx.win),
            Id::Ctl(CTL, C_DRIVER) => self.driver(cx.win, false),
            Id::Ctl(CTL, C_BACK) => self.driver(cx.win, true),
            Id::Ctl(CTL, C_COPY) => self.note = self.pane.copy(cx),
            Id::Ctl(CTL, C_OLD) => {
                if let Err(e) = crow_win32::shell::console("devmgmt.msc") {
                    self.note = Some(Note::failed("Can't open Device Manager", &e));
                }
            }
            _ => {}
        }
    }

    fn menu_key(&self) -> Option<(Id, (f32, f32))> {
        self.tree.menu_place()
    }

    fn menu(&mut self, id: Id, cx: &Cx<'_>) -> Vec<Entry> {
        let Id::Ctl(k, i) = id else {
            return Vec::new();
        };
        if !(k == TREE || k == TREE + 1) || !matches!(self.items.get(i), Some(Item::Device(_))) {
            return Vec::new();
        }
        self.select(i, cx.win);
        let Some(d) = self.selected() else {
            return Vec::new();
        };
        let item = |id, glyph, label: &str, danger| Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger,
        };
        let mut v = vec![Entry::Header(d.name.clone())];
        if d.state == State::Disabled {
            v.push(item(C_POWER, '\u{E7E8}', "Turn on", false));
        } else if d.can_disable && d.state != State::Absent {
            v.push(item(C_POWER, '\u{E7E8}', "Turn off…", true));
        }
        v.push(item(C_UNINSTALL, '\u{E74D}', "Uninstall…", true));
        v.push(Entry::Separator);
        v.push(item(C_COPY, '\u{E8C8}', "Copy", false));
        v
    }

    fn pick(&mut self, id: usize, cx: &Cx<'_>) {
        self.click(Id::Ctl(CTL, id), cx);
    }

    fn key(&mut self, vk: u16, _ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool {
        let step = match vk {
            k if k == VK_DOWN.0 => 1,
            k if k == VK_UP.0 => -1,
            k if k == VK_NEXT.0 => 14,
            k if k == VK_PRIOR.0 => -14,
            _ => 0,
        };
        if step != 0 {
            if self.tree.step(step) {
                self.armed.clear();
            }
            self.read_details(cx.win);
            return true;
        }
        if vk == VK_ESCAPE.0 {
            self.search.set("");
            self.arrange();
            return true;
        }
        // Left and right close and open a group, when there is nothing to edit.
        if self.search.text.is_empty()
            && (vk == VK_LEFT.0 || vk == VK_RIGHT.0)
            && let Some(i) = self.tree.selected_at()
            && let Item::Group(_) = self.items[i]
        {
            if self.tree.rows[i].open == Some(vk == VK_LEFT.0) {
                self.select(i, cx.win);
            }
            return true;
        }
        self.search.key(vk, shift) != Typed::No
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) -> bool {
        match self.search.char(c, cx.win) {
            Typed::Changed => {
                self.arrange();
                true
            }
            t => t != Typed::No,
        }
    }

    fn wheel(&mut self, notches: f32, x: f32, y: f32) {
        let _ = self.pane.wheel(notches, x, y) || self.tree.wheel(notches, x, y);
    }

    fn footer(&self) -> String {
        let shown = self.list.iter().filter(|d| self.hidden || !d.hidden);
        let bad = |d: &&Device| matches!(d.state, State::Problem(_));
        let (n, problems) = (shown.clone().count(), shown.filter(bad).count());
        let devices = kit::count(n, "device", "devices");
        match problems {
            _ if self.first => String::new(),
            0 => format!("{devices}, none with a problem"),
            p => format!("{devices}, {p} with a problem"),
        }
    }

    fn note(&mut self) -> &mut Option<Note> {
        &mut self.note
    }

    fn waiting(&self) -> bool {
        self.armed.waiting()
    }

    fn pane_text(&self, line: Option<usize>) -> Option<String> {
        match line {
            Some(i) => self.pane.facts.get(i).map(|f| f.1.clone()),
            None => Some(self.pane.as_text()),
        }
    }

    fn demo(&mut self) {
        self.open.insert("Display".into());
        self.open.insert("Net".into());
        self.arrange();
        let wanted = self.list.iter().find(|d| d.class.key == "Display");
        self.tree.selected = wanted.map(|d| d.id.clone());
        self.read_details(None);
    }
}
