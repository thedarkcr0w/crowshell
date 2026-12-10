//! Installing a model, and the program that runs it: a process of its own without a window
//! (`crowshell-agent --install <model>`) downloads both, so that it goes on when Settings is
//! closed. Where it is, it writes into a file that anybody may read ([`Progress`]).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crow_win32::process::Only;
use crow_win32::signal::{Signal, wait_any};
use crow_win32::{files, shell};

use crate::catalog::{self, Engine, File, Model};
use crate::config::{self, Config};
use crate::download::{self, Failure, Item, Step};
use crate::hardware::Hardware;
use crate::{size_text, time_text, zip};

/// The argument of `crowshell-agent` that runs [`run`]; the model follows.
pub const ARGUMENT: &str = "--install";

/// Only one process downloads.
const ONE: &str = r"Local\CrowShell.Agent.Install";
/// There while one does.
const ALIVE: &str = r"Local\CrowShell.Agent.Install.Alive";
/// Raised to make it stop.
const STOP: &str = r"Local\CrowShell.Agent.Install.Stop";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Downloading,
    Checking,
    Unpacking,
    /// By the user.
    Paused,
    Failed,
}

impl State {
    const ALL: [(State, &'static str); 5] = [
        (State::Downloading, "downloading"),
        (State::Checking, "checking"),
        (State::Unpacking, "unpacking"),
        (State::Paused, "paused"),
        (State::Failed, "failed"),
    ];

    fn word(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(s, _)| *s == self)
            .map_or("", |s| s.1)
    }

    /// It should be going on.
    pub fn moves(self) -> bool {
        !matches!(self, State::Paused | State::Failed)
    }
}

/// How far an installation is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub model: String,
    pub state: State,
    /// Bytes, of everything.
    pub done: u64,
    pub total: u64,
    /// Bytes a second.
    pub speed: u64,
    /// Why it failed.
    pub error: String,
}

impl Progress {
    fn path() -> PathBuf {
        config::dir().join("install.ini")
    }

    fn parse(text: &str) -> Option<Self> {
        let get = |key: &str| {
            text.lines()
                .filter_map(|l| l.split_once('='))
                .find(|(k, _)| k.trim() == key)
                .map(|(_, v)| v.trim())
        };
        let number = |key| get(key).and_then(|v| v.parse().ok()).unwrap_or(0);
        Some(Self {
            model: catalog::model(get("model")?)?.id.into(),
            state: State::ALL.iter().find(|s| Some(s.1) == get("state"))?.0,
            done: number("done"),
            total: number("total").max(1),
            speed: number("speed"),
            error: get("error").unwrap_or_default().into(),
        })
    }

    fn to_text(&self) -> String {
        format!(
            "model = {}\nstate = {}\ndone = {}\ntotal = {}\nspeed = {}\nerror = {}\n",
            self.model,
            self.state.word(),
            self.done,
            self.total,
            self.speed,
            self.error.replace(['\r', '\n'], " ")
        )
    }

    /// The installation that goes on, or that was interrupted.
    pub fn load() -> Option<Self> {
        Self::parse(&std::fs::read_to_string(Self::path()).ok()?)
    }

    fn save(&self) {
        // Read all the time by others, which may be in the way for a moment.
        let _ = config::write(&Self::path(), &self.to_text());
    }

    pub fn percent(&self) -> u64 {
        (self.done * 100 / self.total.max(1)).min(99)
    }

    /// How long it goes on, seconds.
    fn left(&self) -> Option<u64> {
        (self.speed > 10_000).then(|| self.total.saturating_sub(self.done) / self.speed)
    }

    /// "Downloading 43 %, 2 min left".
    pub fn short(&self) -> String {
        match (self.state, self.left()) {
            (State::Downloading, Some(s)) => {
                format!("Downloading {} %, {} left", self.percent(), time_text(s))
            }
            _ => self.words(),
        }
    }

    /// "Downloading: 43 % of 16.6 GB, 92 MB/s, 2 min left".
    pub fn words(&self) -> String {
        let p = self.percent();
        match self.state {
            State::Downloading => {
                let of = size_text(self.total);
                match self.left() {
                    Some(s) => format!(
                        "Downloading: {p} % of {of}, {:.0} MB/s, {} left",
                        (self.speed as f64 / 1e6).max(1.0),
                        time_text(s)
                    ),
                    None => format!("Downloading: {p} % of {of}"),
                }
            }
            State::Checking => "Checking that it is whole and unchanged\u{2026}".into(),
            State::Unpacking => "Unpacking\u{2026}".into(),
            State::Paused => format!("Paused at {p} % of {}", size_text(self.total)),
            State::Failed => self.error.clone(),
        }
    }
}

/// Where a model is, when all of it is there: its first file, the one that is opened.
pub fn installed(m: &Model, c: &Config) -> Option<PathBuf> {
    let whole = |d: &Path| {
        m.files
            .iter()
            .all(|f| std::fs::metadata(d.join(f.name())).is_ok_and(|x| x.len() == f.size))
    };
    let d = c.all_folders().into_iter().find(|d| whole(d))?;
    Some(d.join(m.files.first()?.name()))
}

/// The program that runs models, if it is there.
pub fn engine(e: Engine) -> Option<PathBuf> {
    let dir = config::dir().join("engine").join(e.folder());
    let name = "llama-server.exe";
    let inside = std::fs::read_dir(&dir).ok()?.flatten().map(|d| d.path());
    [dir.join(name)]
        .into_iter()
        .chain(inside.map(|d| d.join(name)))
        .find(|p| p.is_file())
}

/// What is still to be downloaded for a model, bytes.
pub fn size(m: &Model, e: Engine) -> u64 {
    m.size() + if engine(e).is_some() { 0 } else { e.size() }
}

/// An installation runs.
pub fn running() -> bool {
    Signal::raise_named(ALIVE)
}

/// Makes it stop; what was downloaded stays.
pub fn stop() {
    Signal::raise_named(STOP);
}

/// Starts installing (or goes on). `program` is `crowshell-agent.exe`.
pub fn start(program: &str, m: &Model) -> Result<(), String> {
    let mut p = Progress::load().unwrap_or(Progress {
        model: String::new(),
        state: State::Downloading,
        done: 0,
        total: 0,
        speed: 0,
        error: String::new(),
    });
    if p.model != m.id {
        (p.done, p.total) = (0, m.size());
    }
    p.model = m.id.into();
    (p.state, p.speed, p.error) = (State::Downloading, 0, String::new());
    p.save();
    shell::run(program, &format!("{ARGUMENT} {}", m.id)).map_err(|e| e.message())
}

/// Forgets an installation that stopped, and what was downloaded of it.
pub fn discard() {
    let Some(m) = Progress::load().and_then(|p| catalog::model(&p.model)) else {
        return;
    };
    for dir in Config::load().all_folders() {
        for f in m.files {
            let _ = std::fs::remove_file(download::part(&dir.join(f.name())));
        }
    }
    let _ = std::fs::remove_file(Progress::path());
}

/// Removes a model that was downloaded (its own files, which [`catalog`] knows by name).
pub fn remove(m: &Model, c: &Config) -> std::io::Result<()> {
    for dir in c.all_folders() {
        for f in m.files {
            match std::fs::remove_file(dir.join(f.name())) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
    }
    Ok(())
}

/// What there is to fetch: the program's parts, and then the model's.
fn items(m: &Model, e: Engine, models: &Path, zips: &Path) -> (Vec<Item>, Vec<Item>) {
    let item = |url: String, dir: &Path, f: &File| Item {
        url,
        to: dir.join(f.name()),
        size: f.size,
        sha256: f.sha256.into(),
    };
    let program = match engine(e) {
        Some(_) => Vec::new(),
        None => e
            .files()
            .iter()
            .map(|f| item(Engine::url(f), zips, f))
            .collect(),
    };
    let model = m
        .files
        .iter()
        .map(|f| item(m.url(f), models, f))
        .collect::<Vec<_>>();
    (program, model)
}

/// Writes down how far it is, now and then.
struct Teller {
    p: Progress,
    /// Bytes of the files before this one.
    before: u64,
    said: Instant,
    /// When and where the speed was last measured.
    from: (Instant, u64),
}

impl Teller {
    fn on(&mut self, step: Step, n: u64) {
        let state = match step {
            Step::Downloading => State::Downloading,
            Step::Checking => State::Checking,
        };
        if state == State::Downloading {
            self.p.done = self.before + n;
        }
        if state == self.p.state && self.said.elapsed() < Duration::from_millis(500) {
            return;
        }
        let (then, done) = self.from;
        let t = then.elapsed().as_secs_f64();
        if state == State::Downloading && t > 0.4 {
            let now = self.p.done.saturating_sub(done) as f64 / t;
            // Smoothed, or the time left jumps about.
            self.p.speed = match self.p.speed {
                0 => now as u64,
                s => (s as f64 * 0.8 + now * 0.2) as u64,
            };
            self.from = (Instant::now(), self.p.done);
        }
        self.p.state = state;
        self.said = Instant::now();
        self.p.save();
    }

    fn say(&mut self, state: State) {
        self.p.state = state;
        self.p.save();
    }
}

/// Downloads and unpacks. `stop` says when to.
fn install(
    m: &Model,
    e: Engine,
    c: &Config,
    stop: &dyn Fn() -> bool,
    t: &mut Teller,
) -> Result<(), Failure> {
    let said = |what: &str, e: std::io::Error| Failure::Said(format!("{what}: {e}"));
    let engines = config::dir().join("engine");
    let zips = engines.join("download");
    let models = c.folder();
    std::fs::create_dir_all(&models).map_err(|e| said("The folder can't be made", e))?;
    std::fs::create_dir_all(&zips).map_err(|e| said("The folder can't be made", e))?;
    let (program, model) = items(m, e, &models, &zips);
    let all = || program.iter().chain(&model);
    t.p.total = all().map(|i| i.size).sum();
    let left: u64 = all().map(|i| i.size - download::have(i)).sum();
    if let Some((free, _)) = files::free_space(&models.to_string_lossy())
        && free < left + 2_000_000_000
    {
        return Err(Failure::Said(format!(
            "Not enough room: it needs {}, and {} are free there",
            size_text(left + 2_000_000_000),
            size_text(free)
        )));
    }
    t.from = (Instant::now(), all().map(download::have).sum());
    let fetch = |i: &Item, t: &mut Teller| {
        t.before = all().take_while(|x| x.to != i.to).map(download::have).sum();
        download::fetch(i, Duration::from_secs(1), |s, n| {
            t.on(s, n);
            !stop()
        })
    };
    for i in &program {
        fetch(i, t)?;
    }
    if !program.is_empty() {
        t.say(State::Unpacking);
        // It counts only when all of it is there.
        let new = engines.join("new");
        let _ = std::fs::remove_dir_all(&new);
        std::fs::create_dir_all(&new).map_err(|e| said("The folder can't be made", e))?;
        for i in &program {
            zip::unpack(&i.to, &new).map_err(Failure::Said)?;
        }
        let to = engines.join(e.folder());
        let _ = std::fs::remove_dir_all(&to);
        std::fs::rename(&new, &to).map_err(|e| said("It can't be unpacked", e))?;
        if engine(e).is_none() {
            return Err(Failure::Said("The program is not in what came".into()));
        }
    }
    for i in &model {
        fetch(i, t)?;
    }
    // Not needed any more, once everything worked.
    for i in &program {
        let _ = std::fs::remove_file(&i.to);
    }
    Ok(())
}

/// The process that installs.
pub fn run(id: &str) -> Result<(), String> {
    let m = catalog::model(id).ok_or("There is no such model")?;
    let words = |e: crow_win32::Error| e.message();
    let Some(_one) = Only::one(ONE, 3000) else {
        return Ok(());
    };
    let _alive = Signal::named(ALIVE).map_err(words)?;
    let stop = Signal::named(STOP).map_err(words)?;
    // What was raised before does not count.
    let stopped = std::cell::Cell::new(false);
    wait_any(&[&stop], Some(Duration::ZERO));
    let asked = || {
        if wait_any(&[&stop], Some(Duration::ZERO)).is_some() {
            stopped.set(true);
        }
        stopped.get()
    };
    let mut t = Teller {
        p: Progress {
            model: m.id.into(),
            state: State::Downloading,
            done: 0,
            total: m.size(),
            speed: 0,
            error: String::new(),
        },
        before: 0,
        said: Instant::now(),
        from: (Instant::now(), 0),
    };
    let e = Engine::of(&Hardware::read());
    match install(m, e, &Config::load(), &asked, &mut t) {
        Ok(()) => {
            let mut c = Config::load();
            c.model = m.id.into();
            let _ = c.save();
            let _ = std::fs::remove_file(Progress::path());
            Ok(())
        }
        Err(Failure::Stopped) => {
            t.say(State::Paused);
            Ok(())
        }
        Err(Failure::Said(why)) => {
            t.p.error = why.clone();
            t.say(State::Failed);
            Err(why)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::tests::temp;

    #[test]
    fn progress() {
        let mut p = Progress {
            model: "qwen3.8-27b".into(),
            state: State::Downloading,
            done: 7_200_000_000,
            total: 16_564_259_744,
            speed: 92_000_000,
            error: String::new(),
        };
        assert_eq!(Progress::parse(&p.to_text()), Some(p.clone()));
        assert_eq!(
            p.words(),
            "Downloading: 43 % of 16.6 GB, 92 MB/s, 2 min left"
        );
        assert_eq!(p.short(), "Downloading 43 %, 2 min left");
        p.state = State::Paused;
        assert_eq!(p.words(), "Paused at 43 % of 16.6 GB");
        p.state = State::Failed;
        p.error = "The download\nstopped".into();
        let q = Progress::parse(&p.to_text()).unwrap();
        assert_eq!(q.words(), "The download stopped");
        assert!(!q.state.moves());
        assert_eq!(Progress::parse("model = nothing we know"), None);
        assert_eq!(Progress::parse(""), None);
    }

    #[test]
    fn finds_what_is_installed() {
        let dir = temp("models");
        std::fs::create_dir_all(&dir).unwrap();
        let c = Config {
            folder: Some(dir.clone()),
            ..Config::default()
        };
        const FILES: &[File] = &[
            File {
                path: "x/crow-test-one.gguf",
                size: 3,
                sha256: "",
            },
            File {
                path: "x/crow-test-two.gguf",
                size: 2,
                sha256: "",
            },
        ];
        let m = Model {
            files: FILES,
            ..Model {
                id: "t",
                name: "T",
                maker: "",
                about: "",
                repo: "o/r",
                commit: "c",
                files: &[],
                licence: "",
                memory: 1.0,
                active: 1.0,
                talk: 1.0,
                good: 1.0,
                aside: false,
            }
        };
        assert_eq!(
            m.url(&m.files[0]),
            "https://huggingface.co/o/r/resolve/c/x/crow-test-one.gguf"
        );
        std::fs::write(dir.join("crow-test-one.gguf"), "abc").unwrap();
        assert_eq!(installed(&m, &c), None);
        std::fs::write(dir.join("crow-test-two.gguf"), "ab").unwrap();
        assert_eq!(installed(&m, &c), Some(dir.join("crow-test-one.gguf")));
        // Something else of the user's stays.
        std::fs::write(dir.join("mine.gguf"), "x").unwrap();
        remove(&m, &c).unwrap();
        assert_eq!(installed(&m, &c), None);
        assert!(dir.join("mine.gguf").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
