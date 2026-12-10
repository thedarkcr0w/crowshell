//! What takes the place of the Devices & printers page for a while: a printer's queue, how
//! it prints, its name, and adding one.

use std::sync::mpsc::Receiver;

use crow_win32::Win;
use crow_win32::printers::{self, Change, Job, JobDo, Printer, Prints, Watch};
use crow_win32::printfind::{self, Found, Search, Seen};

use crate::page::{
    Form, Group, Note, Reply, Row, Tone, Typed, Worker, button, choice, primary, reply,
};
use crate::printers_page::{BACK, Devices, Msg as PageMsg, VIEWS, admin, said};
use crate::storage_page::size_text;

const PAUSE: usize = VIEWS;
const EMPTY: usize = VIEWS + 1;
/// The text boxes: `BOX` plus one of these.
const BOX: usize = VIEWS + 10;
const ADDRESS: usize = 0;
const NAME: usize = 1;
const SHARED: usize = 2;
const RENAME: usize = 3;
const ADD: usize = VIEWS + 20;
const DRIVERS: usize = VIEWS + 21;
const NETWORK: usize = VIEWS + 22;
const PORTS: usize = VIEWS + 23;
const CONNECT: usize = VIEWS + 24;
const WIZARD: usize = VIEWS + 25;
const SAVE: usize = VIEWS + 26;
const UPRIGHT: usize = VIEWS + 30;
const LYING: usize = VIEWS + 31;
const GRAY: usize = VIEWS + 32;
const COLOR: usize = VIEWS + 33;
const ONE_SIDE: usize = VIEWS + 34;
const BOTH_SIDES: usize = VIEWS + 35;
const PAPER: usize = 2000;
const DRIVER: usize = 3000;
const PORT: usize = 5000;
const FOUND: usize = 6000;
/// Document `i` in the queue: `JOB + 10 * i` plus one of these.
const JOB: usize = 10_000;
const J_PAUSE: usize = 0;
const J_AGAIN: usize = 1;
const J_CANCEL: usize = 2;

pub enum View {
    /// The page itself.
    All,
    /// What a printer prints.
    Queue(String),
    /// How a printer prints.
    Paper(Printer),
    Rename(String),
    Add,
}

pub enum Msg {
    Jobs(String, Result<Vec<Job>, String>),
    Prints(Result<Prints, String>),
    /// The drivers and the ports there are.
    Drivers(Vec<String>, Vec<String>),
}

/// From the threads that watch and look.
enum Event {
    Changed,
    Seen(Seen),
}

/// The list that is open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Nothing,
    Drivers,
    Ports,
}

pub struct Views {
    pub view: View,
    jobs: Option<Result<Vec<Job>, String>>,
    watch: Option<Watch>,
    prints: Option<Result<Prints, String>>,
    form: Form<4>,
    search: Option<Search>,
    /// Everything there is was found.
    looked: bool,
    found: Vec<Found>,
    drivers: Vec<String>,
    ports: Vec<String>,
    driver: Option<String>,
    /// A port of this PC's, rather than an address.
    port: Option<String>,
    open: Open,
    events: (Reply<Event>, Receiver<Event>),
}

type Work = Worker<PageMsg>;

fn read_jobs(name: &str) -> PageMsg {
    let jobs = printers::jobs(name).map_err(|e| e.message());
    PageMsg::View(Msg::Jobs(name.into(), jobs))
}

fn read_prints(p: &Printer) -> PageMsg {
    PageMsg::View(Msg::Prints(printers::prints(p).map_err(|e| e.message())))
}

impl Views {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            view: View::All,
            jobs: None,
            watch: None,
            prints: None,
            form: Form::default(),
            search: None,
            looked: false,
            found: Vec::new(),
            drivers: Vec::new(),
            ports: Vec::new(),
            driver: None,
            port: None,
            open: Open::Nothing,
            events: reply(win),
        }
    }

    fn go(&mut self, view: View) {
        self.view = view;
        self.watch = None;
        self.search = None;
        self.jobs = None;
        self.prints = None;
        self.open = Open::Nothing;
        self.form.clear();
    }

    pub fn refresh(&mut self, w: &mut Work) {
        if let View::Queue(name) = &self.view {
            let name = name.clone();
            w.then(move |r| r.send(read_jobs(&name)));
        }
    }

    /// Takes what the threads say; whether the queue is to be read again.
    pub fn changed(&mut self) -> bool {
        let mut again = false;
        for e in self.events.1.try_iter() {
            match e {
                Event::Changed => again = true,
                Event::Seen(Seen::Done) => self.looked = true,
                Event::Seen(Seen::Found(f)) => {
                    // Most printers announce themselves in several ways.
                    let same = |o: &&mut Found| {
                        o.id == f.id
                            || o.name == f.name
                            || (o.address.is_some() && o.address == f.address)
                    };
                    match self.found.iter_mut().find(same) {
                        Some(o) if o.languages.is_empty() && o.pairs() == f.pairs() => *o = f,
                        Some(_) => {}
                        None => self.found.push(f),
                    }
                }
            }
        }
        again
    }

    pub fn take(&mut self, m: Msg) {
        match m {
            Msg::Jobs(name, jobs) => {
                if matches!(&self.view, View::Queue(n) if *n == name) {
                    self.jobs = Some(jobs);
                }
            }
            Msg::Prints(p) => self.prints = Some(p),
            Msg::Drivers(drivers, ports) => {
                self.drivers = drivers;
                self.ports = ports;
            }
        }
    }

    pub fn queue(&mut self, name: &str) {
        self.go(View::Queue(name.into()));
        let to = self.events.0.clone();
        self.watch = Watch::start(name, move || to.send(Event::Changed)).ok();
    }

    pub fn paper(&mut self, p: &Printer) -> impl FnOnce(&Reply<PageMsg>) + Send + 'static + use<> {
        self.go(View::Paper(p.clone()));
        let p = p.clone();
        move |r| r.send(read_prints(&p))
    }

    pub fn rename(&mut self, name: &str) {
        self.go(View::Rename(name.into()));
        self.form.text[RENAME].0 = name.into();
        self.form.focus = Some(RENAME);
    }

    pub fn add(&mut self, _: Win) -> impl FnOnce(&Reply<PageMsg>) + Send + 'static + use<> {
        self.go(View::Add);
        self.found.clear();
        self.looked = false;
        let to = self.events.0.clone();
        self.search = Search::start(move |s| to.send(Event::Seen(s))).ok();
        |r| {
            let drivers = printers::drivers().unwrap_or_default();
            let ports = printers::ports().unwrap_or_default();
            r.send(PageMsg::View(Msg::Drivers(drivers, ports)));
        }
    }

    pub fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }

    /// What can be chosen as a driver: Windows' own for many printers first.
    fn driver_names(&self) -> Vec<String> {
        let mut v: Vec<String> = printers::CLASS_DRIVERS
            .iter()
            .map(|d| d.to_string())
            .collect();
        v.extend(
            self.drivers
                .iter()
                .filter(|d| !printers::CLASS_DRIVERS.contains(&d.as_str()))
                .cloned(),
        );
        v
    }

    // --- Rows ---

    fn queue_groups(
        &self,
        name: &str,
        p: Option<&Printer>,
        armed: crate::page::Button,
    ) -> Vec<Group> {
        let paused = p.is_some_and(|p| p.paused);
        let state = match p {
            Some(Printer {
                trouble: Some(t), ..
            }) => t.to_string(),
            Some(_) => "Ready".into(),
            None => "It is gone".into(),
        };
        let tone = match p {
            Some(Printer { trouble: None, .. }) => Tone::Plain,
            _ => Tone::Warning,
        };
        let top = Row::new('\u{E749}', name, state).tone(tone).with(vec![
            button("Back", BACK),
            button(if paused { "Resume" } else { "Pause" }, PAUSE),
            armed,
        ]);
        let rows = match &self.jobs {
            None => vec![Row::new('\u{E8A5}', "Reading\u{2026}", "")],
            Some(Err(e)) => vec![
                Row::new('\u{E7BA}', "What is being printed can't be read", e).tone(Tone::Danger),
            ],
            Some(Ok(jobs)) if jobs.is_empty() => {
                vec![Row::new('\u{E73E}', "Nothing is being printed", "")]
            }
            Some(Ok(jobs)) => jobs
                .iter()
                .enumerate()
                .map(|(i, j)| job_row(i, j))
                .collect(),
        };
        vec![Group::new("", vec![top]), Group::new("Documents", rows)]
    }

    fn paper_groups(&self, p: &Printer) -> Vec<Group> {
        let top = Row::new(
            '\u{E7C3}',
            &p.name,
            "How it prints for you, unless an app asks otherwise",
        )
        .with(vec![button("Back", BACK)]);
        let mut out = vec![Group::new("", vec![top])];
        let now = match &self.prints {
            None => {
                out.push(Group::new(
                    "",
                    vec![Row::new('\u{E895}', "Asking its driver\u{2026}", "")],
                ));
                return out;
            }
            Some(Err(e)) => {
                let row = Row::new('\u{E7BA}', "Its driver doesn't say", e).tone(Tone::Danger);
                out.push(Group::new("", vec![row]));
                return out;
            }
            Some(Ok(now)) => now,
        };
        let mut rows = vec![Row::new('\u{E7C2}', "Direction", "").with(vec![
            choice("Upright", !now.landscape, UPRIGHT),
            choice("Lying", now.landscape, LYING),
        ])];
        if let Some(on) = now.color {
            rows.push(
                Row::new('\u{E790}', "Color", "")
                    .with(vec![choice("Gray", !on, GRAY), choice("Color", on, COLOR)]),
            );
        }
        if let Some(on) = now.both_sides {
            rows.push(Row::new('\u{E7C5}', "Sides", "").with(vec![
                choice("One side", !on, ONE_SIDE),
                choice("Both sides", on, BOTH_SIDES),
            ]));
        }
        out.push(Group::new("", rows));
        let papers = now
            .papers
            .iter()
            .enumerate()
            .map(|(i, (n, name))| Row::pick(name, *n == now.paper, PAPER + i))
            .collect();
        out.push(Group::new("Paper", papers));
        out
    }

    fn rename_groups(&self, name: &str) -> Vec<Group> {
        let field = self.form.field(RENAME, "Name", BOX + RENAME, 240.0);
        let row = Row::new('\u{E8AC}', "The printer's name", name)
            .field(field)
            .with(vec![button("Back", BACK), primary("Rename", SAVE)]);
        vec![Group::new("", vec![row])]
    }

    fn add_groups(&self, doing: Option<&String>) -> Vec<Group> {
        let top = Row::new(
            '\u{E710}',
            "Add a printer",
            "One with a cable is added by Windows when it is plugged in",
        )
        .with(vec![button("Back", BACK)]);
        let mut first = vec![top];
        if let Some(d) = doing {
            first.push(Row::new('\u{E895}', d, "This can take a minute").tone(Tone::Warning));
        }
        let mut near: Vec<Row> = self
            .found
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let parts = [f.model.as_str(), f.address.as_deref().unwrap_or_default()];
                let parts: Vec<&str> = parts
                    .into_iter()
                    .filter(|p| !p.is_empty() && *p != f.name)
                    .collect();
                let label = if f.pairs() { "Add" } else { "Choose" };
                Row::new('\u{E749}', &f.name, parts.join(" \u{B7} "))
                    .with(vec![primary(label, FOUND + i)])
            })
            .collect();
        if !self.looked {
            let sub = "Printers on the network answer in half a minute";
            near.push(Row::new('\u{E721}', "Looking\u{2026}", sub));
        } else if near.is_empty() {
            let sub = "Type its address below: it is in the printer's menu, under network";
            near.push(Row::new('\u{E721}', "No printer answered", sub));
        }
        // By its address, or a port of this PC.
        let mut by = Vec::new();
        let place = Row::new('\u{E839}', "Where it is", "").with(vec![
            choice("On the network", self.port.is_none(), NETWORK),
            choice(
                self.port.as_deref().unwrap_or("On a port of this PC"),
                self.port.is_some(),
                PORTS,
            ),
        ]);
        by.push(place);
        if self.open == Open::Ports {
            by.extend(
                self.ports
                    .iter()
                    .enumerate()
                    .map(|(i, p)| Row::pick(p, self.port.as_ref() == Some(p), PORT + i)),
            );
        }
        if self.port.is_none() {
            let field = self
                .form
                .field(ADDRESS, "192.168.1.20", BOX + ADDRESS, 240.0);
            by.push(
                Row::new('\u{E774}', "Address", "Its number or name on the network").field(field),
            );
        }
        let driver = self.driver.as_deref();
        by.push(
            Row::new(
                '\u{E964}',
                "Driver",
                driver.unwrap_or("What the printer understands"),
            )
            .with(vec![button("Choose", DRIVERS)]),
        );
        if self.open == Open::Drivers {
            by.extend(
                self.driver_names()
                    .iter()
                    .enumerate()
                    .map(|(i, d)| Row::pick(d, driver == Some(d.as_str()), DRIVER + i)),
            );
        }
        let field = self.form.field(NAME, "Printer", BOX + NAME, 240.0);
        by.push(
            Row::new('\u{E8AC}', "Name", "")
                .field(field)
                .with(vec![primary("Add printer", ADD)]),
        );
        let field = self
            .form
            .field(SHARED, r"\\server\printer", BOX + SHARED, 260.0);
        let shared = Row::new('\u{E8AF}', "Shared printer", "Of another PC")
            .field(field)
            .with(vec![primary("Add", CONNECT)]);
        let wizard = Row::new(
            '\u{E7B8}',
            "With the maker's driver",
            "Windows asks for the driver's files",
        )
        .with(vec![button("Choose the files", WIZARD)]);
        vec![
            Group::new("", first),
            Group::new("Nearby", near),
            Group::new("By its address", by),
            Group::new("Other ways", vec![shared, wizard]),
        ]
    }
}

/// How a document in the queue is doing (pure; unit tested).
fn job_text(j: &Job) -> String {
    let mut t = j.state().0;
    let mut add = |more: String| {
        t.push_str(" \u{B7} ");
        t.push_str(&more);
    };
    if !j.owner.is_empty() {
        add(j.owner.clone());
    }
    match (j.pages, j.printed) {
        (0, _) => {}
        (1, _) => add("1 page".into()),
        (n, 0) => add(format!("{n} pages")),
        (n, k) => add(format!("{k} of {n} pages")),
    }
    if j.size > 0 {
        add(size_text(j.size.into()));
    }
    t
}

fn job_row(i: usize, j: &Job) -> Row {
    let id = JOB + 10 * i;
    let tone = match j.state() {
        (_, true) => Tone::Warning,
        _ => Tone::Plain,
    };
    Row::new('\u{E8A5}', &j.document, job_text(j))
        .tone(tone)
        .with(vec![
            button(if j.paused() { "Resume" } else { "Pause" }, id + J_PAUSE),
            button("Again", id + J_AGAIN),
            button("Cancel", id + J_CANCEL),
        ])
}

/// What a printer's languages are called by the drivers that speak them (pure; unit tested).
fn driver_for(f: &Found, installed: &[String]) -> Option<String> {
    let model = f.model.to_lowercase();
    let own = installed
        .iter()
        .find(|d| !model.is_empty() && d.to_lowercase().contains(&model));
    if let Some(d) = own {
        return Some(d.clone());
    }
    let l = f.languages.to_lowercase();
    let at = match () {
        _ if l.contains("pclxl") || l.contains("pcl") => 0,
        _ if l.contains("postscript") => 1,
        _ => return None,
    };
    Some(printers::CLASS_DRIVERS[at].into())
}

impl Devices {
    /// The rows of the view that is shown.
    pub fn view_groups(&self) -> Vec<Group> {
        match &self.views.view {
            View::All => Vec::new(),
            View::Queue(name) => {
                let p = self.find_printer(name);
                let cancel = self.armed.button("Cancel all", EMPTY);
                self.views.queue_groups(name, p, cancel)
            }
            View::Paper(p) => self.views.paper_groups(p),
            View::Rename(name) => self.views.rename_groups(name),
            View::Add => self.views.add_groups(self.doing.as_ref()),
        }
    }

    pub fn view_typed(&mut self, c: char) -> Option<Note> {
        match self.views.form.typed(c) {
            Typed::Nothing => None,
            Typed::Done => Some(match self.views.form.focus {
                Some(SHARED) => self.view_do(CONNECT),
                Some(RENAME) => self.view_do(SAVE),
                _ => None,
            }),
            _ => Some(None),
        }
    }

    pub fn view_click(&mut self, id: usize, win: Win) -> Note {
        if id == EMPTY && !self.armed.click(id, win) {
            return None;
        }
        self.view_do(id)
    }

    fn view_do(&mut self, id: usize) -> Note {
        let v = &mut self.views;
        match id {
            n if (BOX..BOX + 4).contains(&n) => {
                v.form.focus = Some(n - BOX);
                return None;
            }
            DRIVERS | PORTS => {
                let list = if id == DRIVERS {
                    Open::Drivers
                } else {
                    Open::Ports
                };
                v.open = if v.open == list { Open::Nothing } else { list };
                return None;
            }
            NETWORK => {
                v.port = None;
                v.open = Open::Nothing;
                return None;
            }
            n if (DRIVER..PORT).contains(&n) => {
                v.driver = v.driver_names().get(n - DRIVER).cloned();
                v.open = Open::Nothing;
                return None;
            }
            n if (PORT..FOUND).contains(&n) => {
                v.port = v.ports.get(n - PORT).cloned();
                v.open = Open::Nothing;
                return None;
            }
            WIZARD => {
                let e = printers::add().err()?;
                return Some((format!("Can't ask for them: {}", e.message()), true));
            }
            n if (FOUND..JOB).contains(&n) => return self.use_found(n - FOUND),
            CONNECT => return self.connect(),
            ADD => return self.add(),
            _ => {}
        }
        match &self.views.view {
            View::Queue(name) => {
                let name = name.clone();
                self.queue_click(&name, id);
            }
            View::Paper(p) => {
                let p = p.clone();
                return self.paper_click(p, id);
            }
            View::Rename(name) if id == SAVE => {
                let (name, to) = (name.clone(), self.views.form.get(RENAME).trim().to_string());
                if to.is_empty() || to == name {
                    return None;
                }
                if to.contains(['\\', ',', '"']) {
                    let sorry = "A printer's name can't have \\ , or \" in it";
                    return Some((sorry.into(), true));
                }
                self.views.view = View::All;
                self.after("Changing its name\u{2026}".into(), move || {
                    let good = format!("It is called {to} now");
                    said(admin("rename", &[&name, &to]), &good, &name)
                });
            }
            _ => {}
        }
        None
    }

    fn queue_click(&mut self, name: &str, id: usize) {
        let printer = name.to_string();
        match id {
            PAUSE => {
                let paused = self.find_printer(name).is_some_and(|p| p.paused);
                self.pause(name, !paused);
            }
            EMPTY => self.after("Cancelling\u{2026}".into(), move || {
                let good = "Everything is cancelled; what the printer has already, it prints";
                said(admin("empty", &[&printer]), good, &printer)
            }),
            n if n >= JOB => {
                let Some(Ok(jobs)) = &self.views.jobs else {
                    return;
                };
                let Some(j) = jobs.get((n - JOB) / 10) else {
                    return;
                };
                let what = match (n - JOB) % 10 {
                    J_PAUSE if j.paused() => JobDo::Resume,
                    J_PAUSE => JobDo::Pause,
                    J_AGAIN => JobDo::Restart,
                    _ => JobDo::Cancel,
                };
                let (id, document) = (j.id, j.document.clone());
                self.worker.then(move |r| {
                    let done = printers::job(&printer, id, what).err();
                    r.send(read_jobs(&printer));
                    r.send(PageMsg::Note(
                        done.map(|e| (format!("{document}: {}", e.message()), true)),
                    ));
                });
            }
            _ => {}
        }
    }

    fn paper_click(&mut self, p: Printer, id: usize) -> Note {
        let Some(Ok(now)) = &self.views.prints else {
            return None;
        };
        let change = match id {
            UPRIGHT | LYING => Change::Landscape(id == LYING),
            GRAY | COLOR => Change::Color(id == COLOR),
            ONE_SIDE | BOTH_SIDES => Change::BothSides(id == BOTH_SIDES),
            n => Change::Paper(now.papers.get(n.checked_sub(PAPER)?)?.0),
        };
        self.worker.then(move |r| {
            let done = printers::set_prints(&p.name, change).err();
            r.send(read_prints(&p));
            r.send(PageMsg::Note(
                done.map(|e| (format!("{}: {}", p.name, e.message()), true)),
            ));
        });
        None
    }

    /// A printer that was found: Windows adds it, or the form is filled in.
    fn use_found(&mut self, i: usize) -> Note {
        let v = &mut self.views;
        let f = v.found.get(i)?.clone();
        if !f.pairs() {
            v.form.text[ADDRESS].0 = f.address.clone().unwrap_or_default();
            v.form.text[NAME].0 = f.name.clone();
            v.port = None;
            v.driver = driver_for(&f, &v.drivers).or(v.driver.take());
            let note = match v.driver {
                Some(_) => "Look over what is below, then click Add printer",
                None => "Choose its driver below, then click Add printer",
            };
            return Some((note.into(), false));
        }
        // Looking and adding at once disturb each other.
        v.search = None;
        v.looked = true;
        self.after(format!("Adding {}\u{2026}", f.name), move || {
            Some(match printfind::add(&f) {
                Ok(()) => (format!("{} was added", f.name), false),
                Err(e) => (format!("{} was not added: {e}", f.name), true),
            })
        });
        None
    }

    fn connect(&mut self) -> Note {
        let path = self.views.form.get(SHARED).trim().to_string();
        if !path.starts_with(r"\\") {
            return Some((r"It begins with \\ and the PC's name".into(), true));
        }
        self.after(format!("Adding {path}\u{2026}"), move || {
            Some(match printers::connect(&path) {
                Ok(()) => (format!("{path} was added"), false),
                Err(e) if printers::denied(&e) => {
                    let why = "Windows wants an administrator to install its driver";
                    (format!("{path} was not added: {why}"), true)
                }
                Err(e) => (format!("{path} was not added: {}", e.message()), true),
            })
        });
        None
    }

    fn add(&mut self) -> Note {
        let v = &self.views;
        let wrong = |t: &str| Some((t.to_string(), true));
        let address = v.form.get(ADDRESS).trim().to_string();
        let name = v.form.get(NAME).trim().to_string();
        let Some(driver) = v.driver.clone() else {
            return wrong("Choose a driver first");
        };
        if name.is_empty() || name.contains(['\\', ',', '"']) {
            return wrong("Give it a name, without \\ , or \"");
        }
        let place = match &v.port {
            Some(p) => ("port", p.clone()),
            None if address.is_empty() || address.contains([' ', '"', '\\', '/']) => {
                return wrong("Type its address: a number such as 192.168.1.20, or its name");
            }
            None => ("network", address),
        };
        self.after(format!("Adding {name}\u{2026}"), move || {
            let r = admin(place.0, &[&place.1, &driver, &name]);
            if r.as_ref().is_err_and(printers::name_taken) {
                return Some((format!("There is a printer called {name} already"), true));
            }
            said(
                r,
                &format!("{name} was added"),
                &format!("{name} was not added"),
            )
        });
        None
    }

    /// For snapshots: made-up printers (nothing is read or changed); `what` is "queue",
    /// "paper", "add", "rename" or a picture's name, to be selected.
    pub fn show(&mut self, what: &str) {
        if what.is_empty() {
            return;
        }
        let printer = |name: &str, driver: &str, jobs, trouble, default| Printer {
            name: name.into(),
            driver: driver.into(),
            port: "IP_192.168.1.20".into(),
            jobs,
            trouble,
            default,
            paused: false,
            shared: false,
            location: "Upstairs".into(),
            comment: String::new(),
        };
        let laser = printer("Crow Laser 400", "Crow Laser 400 PCL 6", 2, None, true);
        let ink = printer(
            "Ink in the kitchen",
            "Microsoft PS Class Driver",
            0,
            Some("Out of paper"),
            false,
        );
        let job = |id, document: &str, pages, printed, status| Job {
            id,
            document: document.into(),
            owner: "Vlad".into(),
            pages,
            printed,
            size: 1_482_000,
            status,
            says: String::new(),
        };
        if what != "off" {
            self.set_printers(vec![laser.clone(), ink]);
        }
        match what {
            "queue" => {
                self.views.go(View::Queue(laser.name.clone()));
                self.views.jobs = Some(Ok(vec![
                    job(1, "Holiday plans.docx", 12, 3, 0x10),
                    job(2, "Boarding pass.pdf", 1, 0, 0),
                    job(3, "Poster A3.pdf", 2, 0, 0x1),
                ]));
            }
            "paper" => {
                self.views.go(View::Paper(laser));
                let papers = ["A4", "A5", "Letter", "Legal", "Envelope DL"];
                self.views.prints = Some(Ok(Prints {
                    papers: (1..).zip(papers.map(String::from)).collect(),
                    paper: 1,
                    landscape: false,
                    color: Some(true),
                    both_sides: Some(false),
                }));
            }
            "rename" => self.views.rename(&laser.name),
            "add" => {
                self.views.go(View::Add);
                self.views.driver = Some(printers::CLASS_DRIVERS[0].into());
                self.views.form.text[ADDRESS].0 = "192.168.1.20".into();
                self.views.form.focus = Some(NAME);
            }
            name => self.select_named(name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_say_how_they_are() {
        let mut j = Job {
            id: 1,
            document: "A".into(),
            owner: "Vlad".into(),
            pages: 12,
            printed: 3,
            size: 0,
            status: 0x10,
            says: String::new(),
        };
        assert_eq!(job_text(&j), "Printing \u{B7} Vlad \u{B7} 3 of 12 pages");
        j.pages = 1;
        j.owner.clear();
        j.status = 0;
        assert_eq!(job_text(&j), "Waiting \u{B7} 1 page");
    }
}
