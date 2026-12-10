//! Settings > Agents: the PC helper, a language model that answers questions about this PC
//! (`crow_agent`; one talks to it in `crowshell-agent`). On or off, which model suits this
//! PC, installing it with one click, or asking one on another PC of the network, and what
//! it may do. Nothing is downloaded, looked for on the network or asked but by a click.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crow_agent::catalog::{self, Engine, Fit, MODELS, Model};
use crow_agent::config::{Config, Server};
use crow_agent::hardware::Hardware;
use crow_agent::install::{self, Progress, State};
use crow_agent::net::{self, Place};
use crow_agent::remote::{self, Found};
use crow_agent::{actions, size_text};
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::http::Url;
use crow_win32::{Win, files, signal, startup};

use crate::page::{
    Armed, Field, Form, Group, Note, Row, Slider, Source, Tone, Typed, Worker, button, choice,
    primary,
};

/// The name of this user's sign-in (Run) entry for the helper.
const RUN_NAME: &str = "CrowShell PC helper";

const ON: usize = 1;
const ASK: usize = 2;
const HERE: usize = 3;
const THERE: usize = 4;
const PAUSE: usize = 5;
const RESUME: usize = 6;
const CANCEL: usize = 7;
const EVERY: usize = 8;
const FIND: usize = 9;
const CONNECT: usize = 10;
const YES: usize = 11;
const NO: usize = 12;
const FOLDER: usize = 13;
const LOOK: usize = 14;
const FIXES: usize = 15;
const GAMES: usize = 16;
const SIGN_IN: usize = 17;
const THINK: usize = 18;
/// How long it keeps the memory: [`IDLE_TIMES`].
const IDLE: usize = 20;
/// The text boxes of [`Form`].
const BOX: usize = 30;
/// Drive `i` for models.
const DRIVE: usize = 40;
/// Models of the catalog.
const INSTALL: usize = 100;
const USE: usize = 200;
const REMOVE: usize = 300;
/// Saved servers.
const ASK_IT: usize = 400;
const TEST: usize = 500;
const FORGET: usize = 600;
/// Servers that were found.
const FOUND: usize = 700;
/// What the server that is asked has.
const OFFER: usize = 800;

const IDLE_TIMES: [(u32, &str); 3] = [(5, "5 min"), (30, "30 min"), (0, "Never")];

const ADDRESS: usize = 0;
const NAME: usize = 1;
const KEY: usize = 2;

const TICK_MS: u32 = 700;
/// An installation that was started runs after this time, at the latest.
const STARTS: Duration = Duration::from_secs(8);

struct Drive {
    letter: char,
    free: u64,
}

/// What came of calling a server.
enum Call {
    Good(Found),
    /// It is somewhere on the internet: its address.
    Far(String),
    Bad(String),
}

enum Msg {
    This(Hardware, Vec<Drive>),
    Folder(PathBuf),
    /// The installation that was given up is gone.
    Gone,
    Connected(Call),
    /// Of the saved server at an address.
    Tested(String, Call, Option<f32>),
    Find(remote::Step),
    FindDone,
}

/// A question to the user: ask that server?
struct Asking {
    address: String,
    /// It is not on this network.
    far: bool,
    /// What it answered, if it was asked already.
    found: Option<Found>,
}

pub struct AgentsPage {
    win: Option<Win>,
    worker: Worker<Msg>,
    /// What waits for other PCs.
    net: Worker<Msg>,
    config: Config,
    hardware: Option<Hardware>,
    drives: Vec<Drive>,
    /// Which models are there, as in [`MODELS`].
    there: Vec<bool>,
    progress: Option<Progress>,
    /// When the installation was last started, or seen to run. An interrupted one goes on by
    /// itself once.
    resumed: Option<Instant>,
    every: bool,
    /// "Another PC" is shown, though none is chosen yet.
    other: bool,
    form: Form<3>,
    wants_key: bool,
    stop: Arc<AtomicBool>,
    /// What is done on the network now: "Looking: 25 of 1778".
    doing: Option<String>,
    finding: bool,
    found: Vec<Found>,
    /// What is known of servers by their address: what they have, and how testing went.
    offers: HashMap<String, Vec<String>>,
    tests: HashMap<String, (String, Tone)>,
    asking: Option<Asking>,
    /// What went wrong with connecting.
    wrong: Option<String>,
    at_sign_in: bool,
    thinking: bool,
    armed: Armed,
}

impl AgentsPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self::blank(win);
        p.worker.run(|r| r.send(read_this()));
        p.read();
        p.demo();
        p
    }

    fn blank(win: Option<Win>) -> Self {
        Self {
            win,
            worker: Worker::new(win),
            net: Worker::new(win),
            config: Config::default(),
            hardware: None,
            drives: Vec::new(),
            there: Vec::new(),
            progress: None,
            resumed: None,
            every: std::env::var_os("CROWSHELL_SNAPSHOT_AGENTS").is_some_and(|v| v == "all"),
            other: std::env::var_os("CROWSHELL_SNAPSHOT_AGENTS").is_some_and(|v| v == "other"),
            form: Form::default(),
            wants_key: false,
            stop: Arc::default(),
            doing: None,
            finding: false,
            found: Vec::new(),
            offers: HashMap::new(),
            tests: HashMap::new(),
            asking: None,
            wrong: None,
            at_sign_in: false,
            thinking: false,
            armed: Armed::default(),
        }
    }

    /// CROWSHELL_SNAPSHOT_AGENTS=found: a search that found something, and a question.
    fn demo(&mut self) {
        let what = std::env::var("CROWSHELL_SNAPSHOT_AGENTS").unwrap_or_default();
        if self.win.is_some() || what != "found" {
            return;
        }
        let found = |address: &str, kind, models: &[&str]| Found {
            address: address.into(),
            kind,
            models: models.iter().map(|m| m.to_string()).collect(),
            wants_key: false,
        };
        self.other = true;
        self.doing = Some("Looking: 450 of 1771".into());
        self.finding = true;
        let ollama = found(
            "http://192.168.0.20:11434",
            remote::Kind::Ollama,
            &["qwen3.5:9b", "llama3.1:8b"],
        );
        self.asking = Some(Asking {
            address: ollama.address.clone(),
            far: false,
            found: Some(ollama.clone()),
        });
        self.found = vec![
            ollama,
            found(
                "http://192.168.0.31:1234",
                remote::Kind::LmStudio,
                &["qwen3.8-27b"],
            ),
        ];
    }

    /// Reads what changes outside this page.
    fn read(&mut self) {
        self.config = Config::load();
        self.there = MODELS
            .iter()
            .map(|m| install::installed(m, &self.config).is_some())
            .collect();
        self.progress = Progress::load();
        self.at_sign_in = startup::user_run(RUN_NAME).is_some();
        self.thinking = signal::Signal::raise_named(crow_agent::THINKING);
        let Some(win) = self.win else { return };
        let Some(p) = self.progress.as_mut().filter(|p| p.state.moves()) else {
            return;
        };
        if install::running() {
            self.resumed = Some(Instant::now());
        } else if self.resumed.is_none() {
            // It was interrupted, by a restart perhaps.
            self.start();
        } else if self.resumed.is_some_and(|t| t.elapsed() > STARTS) {
            // It ended, and could not say so.
            p.state = State::Paused;
            return;
        }
        win.set_timer(crate::TIMER_PAGE, TICK_MS);
    }

    /// Changes what is saved, and tells the helper's window.
    fn change(&mut self, f: impl FnOnce(&mut Config)) -> Note {
        // The installation may have written to it meanwhile.
        let mut c = Config::load();
        f(&mut c);
        let r = c.save();
        self.read();
        crow_agent::tell();
        r.err().map(|e| (format!("That can't be saved: {e}"), true))
    }

    fn program() -> Option<PathBuf> {
        filesapp::companion(crow_agent::PROGRAM)
    }

    /// Starts (or goes on with) the installation that is written down.
    fn start(&mut self) -> Note {
        let m = self
            .progress
            .as_ref()
            .and_then(|p| catalog::model(&p.model))?;
        self.install(m)
    }

    fn install(&mut self, m: &'static Model) -> Note {
        let Some(program) = Self::program() else {
            let words = format!("{} is not next to Settings.", crow_agent::PROGRAM);
            return Some((words, true));
        };
        if let Err(e) = install::start(&program.to_string_lossy(), m) {
            return Some((format!("It can't be started: {e}"), true));
        }
        self.resumed = Some(Instant::now());
        self.read();
        None
    }

    fn engine(&self) -> Engine {
        self.hardware.as_ref().map_or(Engine::Processor, Engine::of)
    }

    /// The model that is asked on this PC, if it is there.
    fn model(&self) -> Option<&'static Model> {
        let i = MODELS.iter().position(|m| m.id == self.config.model)?;
        self.there[i].then(|| &MODELS[i])
    }

    /// The server that is asked.
    fn server(&self) -> Option<&Server> {
        self.config.server()
    }

    /// The user looks at other PCs, or asks one.
    fn elsewhere(&self) -> bool {
        self.other || self.config.at.is_some()
    }

    // --- What shows ---

    fn helper(&self) -> Vec<Row> {
        let c = &self.config;
        let loading = self.progress.as_ref().filter(|p| p.state.moves());
        let (sub, tone) = match (c.on, self.server(), self.model()) {
            (false, ..) => ("Off. Nothing of it runs".into(), Tone::Plain),
            (..) if self.thinking => ("Thinking".into(), Tone::Good),
            (_, Some(s), _) => (
                format!("Ready. It asks {}{}", s.name, with_model(&s.model)),
                Tone::Good,
            ),
            (_, None, Some(m)) => (format!("Ready, with {}", m.name), Tone::Good),
            (..) if let Some(p) = loading => (p.short(), Tone::Plain),
            _ => (
                "Needs a model: one click on Install, below".into(),
                Tone::Warning,
            ),
        };
        let row = Row::new('\u{E99A}', "PC helper", sub)
            .tone(tone)
            .with(vec![match c.on {
                true => primary("Ask", ASK),
                false => button("Ask", ASK),
            }])
            .switched(c.on, ON);
        let mut rows = vec![row];
        if let Some(p) = &self.progress {
            rows.push(self.installing(p));
        }
        rows
    }

    fn installing(&self, p: &Progress) -> Row {
        let name = catalog::model(&p.model).map_or("", |m| m.name);
        let cancel = self.armed.button("Cancel", CANCEL);
        let (title, buttons) = match p.state {
            State::Paused => ("Paused", vec![primary("Go on", RESUME), cancel]),
            State::Failed => (
                "Could not install",
                vec![primary("Try again", RESUME), cancel],
            ),
            _ => ("Installing", vec![button("Pause", PAUSE), cancel]),
        };
        let row = Row::new('\u{E896}', format!("{title} {name}"), p.words())
            .tone(match p.state {
                State::Failed => Tone::Danger,
                State::Paused => Tone::Warning,
                _ => Tone::Plain,
            })
            .with(buttons);
        if p.state == State::Failed {
            return row;
        }
        let part = p.done as f32 / p.total as f32;
        row.slider(Slider {
            meter: true,
            ..Slider::new(part, format!("{}%", p.percent()), usize::MAX)
        })
    }

    /// A model, with what can be done with it.
    fn model_row(&self, m: &'static Model, why: Option<&str>, fit: Result<&Fit, &str>) -> Row {
        let i = index(m);
        let there = self.there[i];
        let used = there && self.config.model == m.id && self.config.at.is_none();
        let title = match why {
            Some(w) => format!("{w}: {}", m.name),
            None => m.name.to_string(),
        };
        let mut buttons = Vec::new();
        if there {
            buttons.push(choice(if used { "In use" } else { "Use" }, used, USE + i));
            buttons.push(self.armed.button("Remove", REMOVE + i));
        }
        let size = size_text(m.size());
        let detail = match (fit, there) {
            (Err(why), _) => {
                return Row::new('\u{E711}', title, format!("This PC can't run it. {why}"))
                    .with(buttons);
            }
            (Ok(f), true) => format!("{size} on this PC. {}", catalog::runs(f)),
            (Ok(f), false) => format!("{size} to download. {}", catalog::runs(f)),
        };
        let busy = self.progress.as_ref().filter(|p| p.model == m.id).is_some();
        if !there && !busy {
            buttons.push(match why {
                None if !self.every => primary("Install", INSTALL + i),
                _ => button("Install", INSTALL + i),
            });
        }
        Row::new('\u{E950}', title, format!("By {}. {}", m.maker, m.about))
            .detail(detail)
            .with(buttons)
    }

    fn here(&self, out: &mut Vec<Group>) {
        let Some(h) = &self.hardware else {
            let row = Row::new('\u{E977}', "This PC", "Looking at what it has\u{2026}");
            out.push(Group::new("What this PC can run", vec![row]));
            return;
        };
        let row = Row::new('\u{E977}', h.text(), h.verdict());
        out.push(Group::new("What this PC can run", vec![row]));
        let best = catalog::recommend(h);
        if let Some((m, f)) = &best {
            let mut row = self.model_row(m, None, Ok(f));
            row.large = true;
            row.glyph = '\u{E735}';
            let engine = install::size(m, self.engine()) - m.size();
            let group = Group::new("Recommended for this PC", vec![row]);
            let there = MODELS
                .iter()
                .zip(&self.there)
                .any(|(x, t)| x.id == m.id && *t);
            out.push(match (there, engine) {
                (true, _) | (_, 0) => group,
                _ if self.progress.is_some() => group,
                (false, n) => group.about(format!(
                    "One click downloads it, and the program that runs it ({}). It goes on \
                     when Settings is closed, and where it was after a restart.",
                    size_text(n)
                )),
            });
        }
        let is_best = |m: &Model| best.as_ref().is_some_and(|b| b.0.id == m.id);
        let mut rows = Vec::new();
        let few = catalog::choices(h);
        if self.every {
            for m in MODELS.iter().filter(|m| !is_best(m)) {
                let f = catalog::fit(m, h);
                rows.push(self.model_row(m, None, f.as_ref().map_err(String::as_str)));
            }
        } else {
            for (why, m, f) in &few {
                rows.push(self.model_row(m, Some(why), Ok(f)));
            }
            // What is there shows in any case.
            for (m, there) in MODELS.iter().zip(&self.there) {
                if *there && !is_best(m) && !few.iter().any(|c| c.1.id == m.id) {
                    let f = catalog::fit(m, h);
                    rows.push(self.model_row(m, None, f.as_ref().map_err(String::as_str)));
                }
            }
        }
        let (label, sub) = match self.every {
            true => ("Show fewer", "Only what is worth a look on this PC"),
            false => ("Show all", "Also those that are too big for this PC"),
        };
        rows.push(
            Row::new('\u{E71D}', format!("All {} models", MODELS.len()), sub)
                .with(vec![button(label, EVERY)]),
        );
        out.push(Group::new("Other choices", rows));
    }

    fn there(&self, out: &mut Vec<Group>) {
        if let Some(a) = &self.asking {
            let name = remote::usual_name(&a.address);
            let safe = a.address.starts_with("https://");
            let what = match safe {
                true => "encrypted",
                false => "not encrypted: whoever is on the same network could read it",
            };
            let mut about = format!(
                "What you ask, and what the helper looks up about this PC to answer it (names \
                 of programs, drives, crashes), is sent to {name}, {what}."
            );
            if a.far {
                about.push_str(
                    " It is NOT on your own network but somewhere on the internet: only go on \
                     if it is yours.",
                );
            }
            let sub = match &a.found {
                Some(f) => f.words(),
                None => a.address.clone(),
            };
            let row = Row::new('\u{E7BA}', format!("Ask {name}?"), sub)
                .tone(Tone::Warning)
                .with(vec![button("No", NO), primary("Yes, ask it", YES)]);
            out.push(Group::new("Another PC", vec![row]).about(about));
        }
        let mut rows = Vec::new();
        for (i, s) in self.config.servers.iter().enumerate() {
            let on = self.config.at.as_ref() == Some(&s.address);
            let (sub, tone) = match self.tests.get(&s.address) {
                Some((t, tone)) => (t.clone(), *tone),
                None => (
                    format!("{}{}", s.address, with_model(&s.model)),
                    Tone::Plain,
                ),
            };
            rows.push(
                Row::new('\u{E977}', s.name.clone(), sub)
                    .tone(tone)
                    .with(vec![
                        choice(if on { "In use" } else { "Use" }, on, ASK_IT + i),
                        button("Test", TEST + i),
                        self.armed.button("Remove", FORGET + i),
                    ]),
            );
            if on && let Some(models) = self.offers.get(&s.address).filter(|m| m.len() > 1) {
                for (k, m) in models.iter().enumerate() {
                    rows.push(Row::pick(m.clone(), *m == s.model, OFFER + k));
                }
            }
        }
        if !rows.is_empty() {
            out.push(Group::new("Your other PCs", rows));
        }
        let mut rows = Vec::new();
        let busy = self.doing.is_some();
        let status = match (&self.doing, &self.wrong) {
            (Some(d), _) if !self.finding => (d.clone(), Tone::Plain),
            (_, Some(w)) => (format!("It didn't work: {w}"), Tone::Danger),
            _ => (
                "For example 192.168.0.20:11434, or the PC's name".into(),
                Tone::Plain,
            ),
        };
        let field = |i, hint: &str, w| -> Field { self.form.field(i, hint, BOX + i, w) };
        rows.push(
            Row::new('\u{E774}', "Address", status.0)
                .tone(status.1)
                .field(field(ADDRESS, "Address of the PC", 240.0))
                .with(vec![match busy && !self.finding {
                    true => button("Stop", NO),
                    false => button("Connect", CONNECT),
                }]),
        );
        if !self.form.get(ADDRESS).is_empty() || self.wants_key {
            rows.push(
                Row::new('\u{E8AC}', "Name", "What you call it")
                    .field(field(NAME, "Media PC", 240.0)),
            );
        }
        if self.wants_key {
            rows.push(
                Row::new(
                    '\u{E8D7}',
                    "Key",
                    "It asks for one. Windows' Credential Manager keeps it",
                )
                .tone(Tone::Warning)
                .field(field(KEY, "Key", 240.0).secret()),
            );
        }
        let sub = match (&self.doing, self.finding, self.found.len()) {
            (Some(d), true, _) => d.clone(),
            (_, _, 0) => "Looks for llama.cpp, Ollama, LM Studio and the like on your own \
                          network, for some seconds"
                .into(),
            (_, _, n) => format!("{n} found"),
        };
        rows.push(
            Row::new('\u{E721}', "Find it", sub).with(vec![match self.finding {
                true => button("Stop", FIND),
                false => button("Find", FIND),
            }]),
        );
        for (i, f) in self.found.iter().enumerate() {
            rows.push(
                Row::new('\u{E73E}', remote::usual_name(&f.address), f.words())
                    .tone(Tone::Good)
                    .with(vec![button("Use", FOUND + i)]),
            );
        }
        out.push(Group::new("Connect to another PC", rows).about(
            "A PC that runs llama.cpp, Ollama, LM Studio or another program with the same kind \
             of access, and lets others on your network use it.",
        ));
    }

    fn settings(&self) -> Vec<Group> {
        let c = &self.config;
        let mut rows = Vec::new();
        if !self.elsewhere() {
            let times = IDLE_TIMES
                .iter()
                .enumerate()
                .map(|(i, (m, label))| choice(*label, c.idle == *m, IDLE + i));
            rows.push(
                Row::new(
                    '\u{E916}',
                    "Let go of the memory",
                    "When nobody asked anything for so long. It always does when its window closes",
                )
                .with(times.collect()),
            );
            rows.push(
                Row::new(
                    '\u{E7FC}',
                    "Make way for games",
                    "Lets go of the memory when something fills the screen",
                )
                .switched(c.games, GAMES),
            );
            rows.push(
                Row::new(
                    '\u{E9D9}',
                    "Take more time",
                    "Thinks before it answers: slower, and better at hard questions",
                )
                .switched(c.think, THINK),
            );
        }
        rows.push(
            Row::new(
                '\u{E7B5}',
                "Start with Windows",
                "Its window waits, minimized. Off: it starts when you ask",
            )
            .switched(self.at_sign_in, SIGN_IN),
        );
        if !self.elsewhere() {
            let folder = c.folder();
            let mut buttons: Vec<_> = self
                .drives
                .iter()
                .take(5)
                .enumerate()
                .map(|(i, d)| {
                    // As Storage and Files count it.
                    let free = crate::storage_page::size_text(d.free);
                    let label = format!("{}: {free}", d.letter);
                    choice(label, on_drive(&folder, d.letter), DRIVE + i)
                })
                .collect();
            buttons.push(button("Folder\u{2026}", FOLDER));
            rows.push(
                Row::new('\u{EDA2}', "Keep models on", "What is free on each drive")
                    .detail(match c.folder {
                        None => "Now: in CrowShell's own folder".into(),
                        Some(_) => format!("Now: {}", folder.display()),
                    })
                    .with(buttons),
            );
        }
        let how = Group::new("How it works", rows);
        let may = vec![
            Row::new(
                '\u{E721}',
                "Look things up on this PC",
                "Programs, drives, crashes, devices, network, sound. It only reads, and never \
                 your files",
            )
            .switched(c.look, LOOK),
            Row::new(
                '\u{E90F}',
                "Suggest fixes",
                "A card says what a fix does. Nothing happens until you click Run on it",
            )
            .switched(c.fixes, FIXES),
        ];
        let private = match self.server() {
            Some(s) => format!(
                "What you ask, and what it looks up, is sent to {}{}. Your conversations are \
                 kept on this PC only.",
                s.name,
                if s.address.starts_with("https://") {
                    ""
                } else {
                    ", not encrypted"
                }
            ),
            None => "Everything stays on this PC. The only thing from the internet is what you \
                     install: models from huggingface.co, and llama.cpp, which runs them, from \
                     github.com."
                .into(),
        };
        vec![how, Group::new("What it may do", may).about(private)]
    }

    // --- Other PCs ---

    /// Calls a server by what was typed.
    fn connect(&mut self) -> Note {
        let list = match remote::addresses(self.form.get(ADDRESS)) {
            Ok(l) => l,
            Err(e) => {
                self.wrong = None;
                return Some((e, true));
            }
        };
        self.call(list, false);
        None
    }

    fn call(&mut self, list: Vec<String>, far: bool) {
        self.wrong = None;
        self.doing = Some("Calling it\u{2026}".into());
        self.stop = Arc::default();
        let stop = self.stop.clone();
        let key = self.form.get(KEY).trim().to_string();
        let key = (!key.is_empty()).then_some(key);
        self.net.then(move |r| {
            r.send(Msg::Connected(call(&list, key.as_deref(), far, &stop)));
        });
    }

    fn connected(&mut self, c: Call) -> Note {
        self.doing = None;
        match c {
            Call::Bad(why) => {
                self.wrong = Some(why);
                None
            }
            Call::Far(address) => {
                self.asking = Some(Asking {
                    address,
                    far: true,
                    found: None,
                });
                None
            }
            Call::Good(f) if f.wants_key => {
                self.wants_key = true;
                self.form.focus = Some(KEY);
                let tried = !self.form.get(KEY).is_empty();
                self.wrong = tried.then(|| "that is not its key".into());
                None
            }
            Call::Good(f) => self.choose(f, false),
        }
    }

    /// Asks this server from now on; the first time, only after a question.
    fn choose(&mut self, f: Found, sure: bool) -> Note {
        if !sure && !self.config.told {
            self.asking = Some(Asking {
                address: f.address.clone(),
                far: false,
                found: Some(f),
            });
            return None;
        }
        self.asking = None;
        let typed = self.form.get(NAME).trim().to_string();
        let name = match typed.is_empty() {
            true => remote::usual_name(&f.address),
            false => typed,
        };
        let far = Url::parse(&f.address).is_some_and(|u| !net::all_near(&u).unwrap_or(true));
        let key = self.form.get(KEY).trim().to_string();
        let mut note = None;
        self.offers.insert(f.address.clone(), f.models.clone());
        self.tests
            .insert(f.address.clone(), (f.words(), Tone::Good));
        let bad = self.change(|c| {
            let i = match c.servers.iter().position(|s| s.address == f.address) {
                Some(i) => i,
                None => {
                    c.servers.push(Server {
                        name: name.clone(),
                        address: f.address.clone(),
                        ..Default::default()
                    });
                    c.servers.len() - 1
                }
            };
            let s = &mut c.servers[i];
            s.far |= far;
            if !f.models.contains(&s.model) {
                s.model = f.models.first().cloned().unwrap_or_default();
            }
            if !key.is_empty()
                && let Err(e) = s.set_secret(Some(&key))
            {
                note = Some((format!("Its key can't be kept: {}", e.message()), true));
            }
            c.at = Some(f.address.clone());
            c.told = true;
            c.on = true;
        });
        self.form.clear();
        self.wants_key = false;
        self.found.retain(|x| x.address != f.address);
        let good = format!("The helper asks {name} now");
        bad.or(note).or(Some((good, false)))
    }

    fn test(&mut self, i: usize) {
        let Some(s) = self.config.servers.get(i).cloned() else {
            return;
        };
        self.tests
            .insert(s.address.clone(), ("Testing\u{2026}".into(), Tone::Plain));
        self.stop = Arc::default();
        let stop = self.stop.clone();
        self.net.then(move |r| {
            let key = s.secret();
            let c = call(
                std::slice::from_ref(&s.address),
                key.as_deref(),
                s.far,
                &stop,
            );
            let model = match &c {
                Call::Good(f) if f.models.contains(&s.model) => Some(s.model.clone()),
                Call::Good(f) => f.models.first().cloned(),
                _ => None,
            };
            let place = Url::parse(&s.address).map(|url| Place {
                url,
                key,
                far: s.far,
            });
            let speed = place
                .zip(model)
                .and_then(|(p, m)| remote::speed(&p, &m, &stop));
            r.send(Msg::Tested(s.address, c, speed));
        });
    }

    fn tested(&mut self, address: String, c: Call, speed: Option<f32>) {
        let said = match c {
            Call::Good(f) => {
                let mut t = f.words();
                if let Some(s) = speed {
                    let n = (s * 0.75).round().max(1.0);
                    t.push_str(&format!(". It writes about {n} words a second"));
                }
                let tone = match f.wants_key || f.models.is_empty() {
                    true => Tone::Warning,
                    false => Tone::Good,
                };
                self.offers.insert(address.clone(), f.models);
                (t, tone)
            }
            Call::Far(_) => ("It is not on this network any more".into(), Tone::Danger),
            Call::Bad(why) => (format!("It didn't work: {why}"), Tone::Danger),
        };
        self.tests.insert(address, said);
    }

    fn find(&mut self) {
        if self.finding {
            self.stop.store(true, Ordering::Relaxed);
            return;
        }
        self.found.clear();
        self.finding = true;
        self.doing = Some("Looking\u{2026}".into());
        self.stop = Arc::default();
        let stop = self.stop.clone();
        self.net.then(move |r| {
            let at = remote::places();
            let reply = std::sync::Mutex::new(r.clone());
            remote::find(&at, &stop, &|s| {
                if let Ok(r) = reply.lock() {
                    r.send(Msg::Find(s));
                }
            });
            r.send(Msg::FindDone);
        });
    }

    fn cancel_install(&mut self) {
        install::stop();
        self.worker.then(|r| {
            // It lets go of its files first.
            for _ in 0..100 {
                if !install::running() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            install::discard();
            r.send(Msg::Gone);
        });
    }

    /// A button of a model.
    fn on_model(&mut self, id: usize, win: Win) -> Note {
        let m = MODELS.get(id % 100)?;
        match id / 100 * 100 {
            INSTALL if self.ticking() => Some((
                "One at a time: another one is being installed".into(),
                false,
            )),
            INSTALL => {
                let need = install::size(m, self.engine()) + 2_000_000_000;
                let folder = self.config.folder();
                // The folder may not be there yet: the drive is.
                let root: PathBuf = folder.components().take(2).collect();
                let free = files::free_space(&root.to_string_lossy());
                if let Some((free, _)) = free.filter(|f| f.0 < need) {
                    return Some((
                        format!(
                            "It needs {}, and {} are free on that drive: choose another one \
                             below, at \u{201c}Keep models on\u{201d}",
                            size_text(need),
                            size_text(free)
                        ),
                        true,
                    ));
                }
                let bad = self.change(|c| c.on = true);
                bad.or_else(|| self.install(m))
            }
            USE => self.change(|c| {
                c.model = m.id.into();
                c.at = None;
                c.on = true;
            }),
            _ => {
                if !self.armed.click(id, win) {
                    return None;
                }
                let r = install::remove(m, &self.config);
                self.read();
                crow_agent::tell();
                Some(match r {
                    Ok(()) => (format!("{} was removed", m.name), false),
                    Err(e) => (
                        format!("It can't be removed while the helper uses it: {e}"),
                        true,
                    ),
                })
            }
        }
    }
}

/// Which one a model is, in [`MODELS`].
fn index(m: &Model) -> usize {
    let i = MODELS.iter().position(|x| x.id == m.id);
    i.unwrap_or_else(|| unreachable!("{} is in the catalog", m.id))
}

fn with_model(model: &str) -> String {
    match model {
        "" => String::new(),
        m => format!(", with {m}"),
    }
}

fn on_drive(folder: &Path, letter: char) -> bool {
    let f = folder.to_string_lossy();
    f.chars()
        .next()
        .is_some_and(|c| c.eq_ignore_ascii_case(&letter))
}

/// Looks at this PC: takes a moment.
fn read_this() -> Msg {
    let drives = files::drives()
        .into_iter()
        .filter(|d| files::is_on_fixed_drive(&d.root))
        .filter_map(|d| {
            Some(Drive {
                letter: d.root.chars().next()?,
                free: d.free?,
            })
        })
        .collect();
    Msg::This(Hardware::read(), drives)
}

/// Calls the first of these that answers.
fn call(list: &[String], key: Option<&str>, far: bool, stop: &AtomicBool) -> Call {
    let mut why = String::new();
    for address in list {
        if stop.load(Ordering::Relaxed) {
            return Call::Bad("it was stopped".into());
        }
        let Some(url) = Url::parse(address) else {
            continue;
        };
        if !far {
            match net::all_near(&url) {
                Ok(true) => {}
                Ok(false) => return Call::Far(address.clone()),
                Err(e) => return Call::Bad(e.words()),
            }
        }
        let place = Place {
            url,
            key: key.map(String::from),
            far,
        };
        match remote::identify(&place, address, stop) {
            Ok(f) => return Call::Good(f),
            // What the first one says is as good as what the others do.
            Err(e) if why.is_empty() => why = e.words(),
            Err(_) => {}
        }
    }
    if list.len() > 1 {
        why = "nothing like that answers there. Is it on, and may others on the network use it? \
               You can also type its port"
            .into();
    }
    Call::Bad(why)
}

impl Source for AgentsPage {
    fn window(&mut self, win: Win) {
        self.win = Some(win);
        self.worker.set_window(win);
        self.net.set_window(win);
    }

    fn refresh(&mut self) {
        self.read();
        self.worker.run(|r| r.send(read_this()));
    }

    fn busy(&self) -> bool {
        self.worker.busy() || self.net.busy()
    }

    fn ticking(&self) -> bool {
        self.progress.as_ref().is_some_and(|p| p.state.moves())
    }

    fn tick(&mut self) -> Note {
        let was = self.progress.take();
        self.read();
        // It is done when nothing is written down of it any more.
        let done = was.filter(|_| self.progress.is_none())?;
        crow_agent::tell();
        let m = catalog::model(&done.model)?;
        Some((format!("{} is ready: ask it something", m.name), false))
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        let mut all = self.worker.take();
        all.extend(self.net.take());
        for m in all {
            match m {
                Msg::This(h, d) => {
                    self.hardware = Some(h);
                    self.drives = d;
                }
                Msg::Folder(p) => note = self.change(|c| c.set_folder(Some(p))),
                Msg::Gone => self.read(),
                Msg::Connected(c) => note = self.connected(c),
                Msg::Tested(a, c, s) => self.tested(a, c, s),
                Msg::Find(remote::Step::At(n, all)) => {
                    self.doing = Some(format!("Looking: {n} of {all}"));
                }
                Msg::Find(remote::Step::Found(f)) => {
                    let known = self.found.iter().any(|x| x.address == f.address);
                    if !known {
                        self.found.push(f);
                    }
                }
                Msg::FindDone => {
                    self.finding = false;
                    self.doing = None;
                    if self.found.is_empty() {
                        note = Some((
                            "Nothing was found. Is the program running there, and may others \
                             on the network use it?"
                                .into(),
                            false,
                        ));
                    }
                }
            }
        }
        note
    }

    fn groups(&mut self) -> Vec<Group> {
        let mut out = vec![Group::new("", self.helper())];
        let there = self.elsewhere();
        out.push(Group::new(
            "",
            vec![
                Row::new(
                    '\u{E968}',
                    "Where it runs",
                    match (there, self.config.at.is_some()) {
                        (true, true) => "On another PC of your network",
                        (true, false) => "Connect to one below. Until then, it is this PC",
                        (false, _) => "On this PC: private, and without the internet",
                    },
                )
                .with(vec![
                    choice("This PC", !there, HERE),
                    choice("Another PC", there, THERE),
                ]),
            ],
        ));
        match there {
            true => self.there(&mut out),
            false => self.here(&mut out),
        }
        out.extend(self.settings());
        out
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        if !(BOX..BOX + 3).contains(&id) {
            self.form.focus = None;
        }
        match id {
            ON => {
                let on = !self.config.on;
                let note = self.change(|c| c.on = on);
                if !on && self.at_sign_in {
                    let _ = startup::set_user_run(RUN_NAME, None);
                    self.read();
                }
                note
            }
            ASK => actions::open(crow_agent::PROGRAM, "")
                .err()
                .map(|e| (format!("Can't open it: {e}"), true)),
            HERE => {
                self.other = false;
                self.asking = None;
                match self.config.at.is_some() {
                    true => self.change(|c| c.at = None),
                    false => None,
                }
            }
            THERE => {
                self.other = true;
                None
            }
            PAUSE => {
                install::stop();
                None
            }
            RESUME => self.start(),
            CANCEL => {
                if self.armed.click(id, win) {
                    self.cancel_install();
                }
                None
            }
            EVERY => {
                self.every = !self.every;
                None
            }
            FIND => {
                self.find();
                None
            }
            CONNECT => self.connect(),
            YES => {
                let a = self.asking.take()?;
                match a.found {
                    Some(f) => self.choose(f, true),
                    None => {
                        self.call(vec![a.address], true);
                        None
                    }
                }
            }
            NO => {
                self.asking = None;
                self.stop.store(true, Ordering::Relaxed);
                None
            }
            FOLDER => {
                let start = Some(self.config.folder());
                self.worker.then(move |r| {
                    let chosen = filesapp::pick(&Picker {
                        what: Pick::Folder,
                        title: "Keep models in which folder?".into(),
                        start,
                        ..Default::default()
                    });
                    if let Some(p) = chosen.ok().and_then(|v| v.into_iter().next()) {
                        r.send(Msg::Folder(p));
                    }
                });
                None
            }
            LOOK => self.change(|c| c.look = !c.look),
            FIXES => self.change(|c| c.fixes = !c.fixes),
            GAMES => self.change(|c| c.games = !c.games),
            THINK => self.change(|c| c.think = !c.think),
            SIGN_IN => {
                let command = Self::program()
                    .filter(|_| !self.at_sign_in)
                    .map(|p| format!("\"{}\" --minimized", p.display()));
                let r = startup::set_user_run(RUN_NAME, command.as_deref());
                self.read();
                r.err()
                    .map(|e| (format!("That didn't work: {}", e.message()), true))
            }
            i if (IDLE..IDLE + IDLE_TIMES.len()).contains(&i) => {
                self.change(|c| c.idle = IDLE_TIMES[i - IDLE].0)
            }
            i if (BOX..BOX + 3).contains(&i) => {
                self.form.focus = Some(i - BOX);
                None
            }
            i if (DRIVE..INSTALL).contains(&i) => {
                let letter = self.drives.get(i - DRIVE)?.letter;
                // The usual place, when that is on it.
                let to = match on_drive(&Config::usual_folder(), letter) {
                    true => None,
                    false => Some(PathBuf::from(format!("{letter}:\\CrowShell models"))),
                };
                self.change(|c| c.set_folder(to))
            }
            i if (INSTALL..ASK_IT).contains(&i) => self.on_model(i, win),
            i if (ASK_IT..TEST).contains(&i) => {
                let address = self.config.servers.get(i - ASK_IT)?.address.clone();
                self.change(|c| {
                    c.at = Some(address);
                    c.on = true;
                })
            }
            i if (TEST..FORGET).contains(&i) => {
                self.test(i - TEST);
                None
            }
            i if (FORGET..FOUND).contains(&i) => {
                if !self.armed.click(id, win) {
                    return None;
                }
                let address = self.config.servers.get(i - FORGET)?.address.clone();
                self.other = true;
                self.change(|c| {
                    if let Some(k) = c.servers.iter().position(|s| s.address == address) {
                        let mut s = c.servers.remove(k);
                        if s.key {
                            let _ = s.set_secret(None);
                        }
                    }
                    if c.at.as_ref() == Some(&address) {
                        c.at = None;
                    }
                })
            }
            i if (FOUND..OFFER).contains(&i) => {
                let f = self.found.get(i - FOUND)?.clone();
                if f.wants_key {
                    self.form.text[ADDRESS].0 = f.address;
                    self.form.focus = Some(KEY);
                    self.wants_key = true;
                    return None;
                }
                self.choose(f, false)
            }
            i if i >= OFFER && i != usize::MAX => {
                let at = self.config.at.clone()?;
                let model = self.offers.get(&at)?.get(i - OFFER)?.clone();
                self.change(|c| {
                    if let Some(s) = c.servers.iter_mut().find(|s| s.address == at) {
                        s.model = model;
                    }
                })
            }
            _ => None,
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Done => Some(self.connect()),
            Typed::Changed | Typed::Left => {
                self.wrong = None;
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text.trim());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A button installs the model it stands beside.
    #[test]
    fn buttons_are_of_their_models() {
        for m in MODELS {
            assert_eq!(MODELS[index(m)].id, m.id);
        }
        let h = Hardware {
            ram: 16 << 30,
            ..Default::default()
        };
        let (m, f) = catalog::recommend(&h).unwrap();
        let mut p = AgentsPage::blank(None);
        p.there = vec![false; MODELS.len()];
        let row = p.model_row(m, None, Ok(&f));
        assert_eq!(row.title, m.name);
        let id = row.buttons[0].id;
        assert_eq!(MODELS[id - INSTALL].id, m.id);
        p.there[index(m)] = true;
        let row = p.model_row(m, None, Ok(&f));
        assert_eq!(
            (row.buttons[0].id, row.buttons[0].on),
            (USE + index(m), false)
        );
        // One that it can't run has no button to install it.
        p.there[index(m)] = false;
        assert!(p.model_row(m, None, Err("Too big")).buttons.is_empty());
    }

    #[test]
    fn asks_before_it_sends_anything_elsewhere() {
        let mut p = AgentsPage::blank(None);
        let f = Found {
            address: "http://192.168.0.20:11434".into(),
            kind: remote::Kind::Ollama,
            models: vec!["m".into()],
            wants_key: false,
        };
        p.connected(Call::Good(f));
        assert!(p.asking.as_ref().is_some_and(|a| !a.far));
        assert!(p.config.servers.is_empty() && p.config.at.is_none());
        p.connected(Call::Far("http://8.8.8.8:80".into()));
        assert!(p.asking.as_ref().is_some_and(|a| a.far));
        p.connected(Call::Good(Found {
            address: "http://192.168.0.9:8080".into(),
            kind: remote::Kind::Other,
            models: vec![],
            wants_key: true,
        }));
        assert!(p.wants_key);
    }

    #[test]
    fn one_number_for_each_thing() {
        // No two kinds of buttons share their numbers.
        assert!(MODELS.len() < 100);
        let blocks = [
            IDLE, BOX, DRIVE, INSTALL, USE, REMOVE, ASK_IT, TEST, FORGET, FOUND, OFFER,
        ];
        assert!(blocks.is_sorted());
        assert!(THINK < IDLE && IDLE + IDLE_TIMES.len() <= BOX);
        assert!(on_drive(Path::new("d:\\x"), 'D') && !on_drive(Path::new(""), 'C'));
    }
}
