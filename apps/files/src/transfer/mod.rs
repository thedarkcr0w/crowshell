//! Copying, moving and deleting files: each operation runs on a thread of its own
//! ([`engine`]), and all of them show in one window ([`window`], class `CrowShell.Transfer`)
//! with a window thread of its own, which opens when one takes a moment or has a question.
//!
//! The window that started an operation may close meanwhile: [`finish`] keeps the process
//! until everything is done.

pub mod engine;
mod many;
mod window;

use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crow_win32::Win;
use crow_win32::msg::WM_APP;

pub use engine::{Outcome, PART, Task, Thrown, What};
pub use window::snapshot;

use engine::{Answer, Judge, Phase, Progress, Question};

/// Posted to the window when something changed, and when there is a question.
const UPDATE: u32 = WM_APP + 70;
const QUESTION: u32 = WM_APP + 71;
/// What is done sooner than this shows no window.
const PATIENCE: Duration = Duration::from_millis(500);
/// How often the speed is taken.
const SPEED_EVERY: Duration = Duration::from_millis(250);
const MAX_SAMPLES: usize = 240;
/// The room an operation's thread has to go down into folders, which may be 16,000 deep.
/// (Memory is only taken as it is used.)
const STACK: usize = 128 << 20;

/// How fast it went at a point of the way.
#[derive(Clone, Copy, Debug)]
struct Sample {
    /// 0 to 1.
    at: f32,
    /// Bytes a second.
    speed: f64,
}

#[derive(Default)]
struct Speed {
    samples: Vec<Sample>,
    /// Smoothed.
    now: f64,
    last: Option<(Instant, u64)>,
}

impl Speed {
    fn take(&mut self, p: &Progress) {
        let Some((t, bytes)) = self.last else {
            self.last = Some((Instant::now(), p.bytes_done));
            return;
        };
        let dt = t.elapsed();
        if dt < SPEED_EVERY || p.bytes == 0 {
            return;
        }
        self.last = Some((Instant::now(), p.bytes_done));
        let speed = p.bytes_done.saturating_sub(bytes) as f64 / dt.as_secs_f64();
        self.now = if self.samples.is_empty() {
            speed
        } else {
            self.now * 0.7 + speed * 0.3
        };
        let at = (p.bytes_done as f64 / p.bytes as f64) as f32;
        self.samples.push(Sample { at, speed });
        if self.samples.len() > MAX_SAMPLES {
            // Two become one.
            let half = self.samples.chunks(2).map(|c| Sample {
                at: c[c.len() - 1].at,
                speed: c.iter().map(|s| s.speed).sum::<f64>() / c.len() as f64,
            });
            self.samples = half.collect();
        }
    }
}

struct Op {
    id: u64,
    what: What,
    /// "Beach.jpg", "3 items".
    label: String,
    dest: Option<std::path::PathBuf>,
    progress: Progress,
    speed: Speed,
    paused: bool,
    stop: bool,
    question: Option<Arc<Question>>,
    answer: Option<Answer>,
}

#[derive(Default)]
struct State {
    ops: Vec<Op>,
    next: u64,
    /// Threads at work, until they reported.
    running: usize,
    window: Option<Win>,
    /// A window thread is there, or about to be.
    opening: bool,
    /// The window was told to look and hasn't yet.
    told: bool,
}

impl State {
    fn op(&mut self, id: u64) -> Option<&mut Op> {
        self.ops.iter_mut().find(|o| o.id == id)
    }
}

struct Hub {
    state: Mutex<State>,
    changed: Condvar,
}

static HUB: LazyLock<Hub> = LazyLock::new(|| Hub {
    state: Mutex::new(State::default()),
    changed: Condvar::new(),
});

impl Hub {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, s: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(s).unwrap_or_else(PoisonError::into_inner)
    }

    /// The window is to draw again.
    fn tell(&self, s: &mut State) {
        if let Some(w) = s.window
            && !std::mem::replace(&mut s.told, true)
        {
            w.post(UPDATE, 0, 0);
        }
    }

    /// Opens the window, when there is none.
    fn open(&'static self, s: &mut State) {
        if s.window.is_some() || std::mem::replace(&mut s.opening, true) {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("transfer-window".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                loop {
                    if let Err(e) = window::run() {
                        eprintln!("no transfer window: {e}");
                        std::thread::sleep(Duration::from_secs(1)); // it is tried again
                    }
                    let mut s = self.lock();
                    s.window = None;
                    // Something may have begun while it closed.
                    if s.ops.iter().all(|o| o.question.is_none()) {
                        s.opening = false;
                        return;
                    }
                }
            });
        if let Err(e) = spawned {
            eprintln!("no transfer window: {e}");
            s.opening = false;
        }
    }

    /// The answer to question `q`. The next question may be there before the window knows of
    /// it: what is clicked or pressed once more then is no answer to that one.
    fn answer(&self, id: u64, q: &Arc<Question>, a: Answer) {
        let mut s = self.lock();
        if let Some(o) = s.op(id)
            && o.question.as_ref().is_some_and(|now| Arc::ptr_eq(now, q))
        {
            o.question = None;
            o.answer = Some(a);
        }
        self.changed.notify_all();
        self.tell(&mut s);
    }

    /// Stops one, or all.
    fn stop(&self, id: Option<u64>) {
        let mut s = self.lock();
        for o in s.ops.iter_mut().filter(|o| id.is_none_or(|id| o.id == id)) {
            o.stop = true;
            o.paused = false;
            if o.question.take().is_some() {
                o.answer = Some(Answer::Stop);
            }
        }
        self.changed.notify_all();
        self.tell(&mut s);
    }

    fn pause(&self, id: u64) {
        let mut s = self.lock();
        if let Some(o) = s.op(id) {
            o.paused = !o.paused;
            o.speed.last = None;
        }
        self.changed.notify_all();
        self.tell(&mut s);
    }
}

/// Passes on what an operation's engine says and asks.
struct Clerk {
    id: u64,
    started: Instant,
}

impl Judge for Clerk {
    fn ask(&mut self, q: Question) -> Answer {
        let mut s = HUB.lock();
        let Some(o) = s.op(self.id) else {
            return Answer::Stop;
        };
        if o.stop {
            return Answer::Stop;
        }
        o.answer = None;
        o.question = Some(Arc::new(q));
        HUB.open(&mut s);
        if let Some(w) = s.window {
            w.post(QUESTION, 0, 0);
        }
        loop {
            s = HUB.wait(s);
            let Some(o) = s.op(self.id) else {
                return Answer::Stop;
            };
            if let Some(a) = o.answer.take() {
                o.speed.last = None;
                return a;
            }
        }
    }

    fn heard(&mut self, p: &Progress) -> bool {
        let mut s = HUB.lock();
        if self.started.elapsed() > PATIENCE {
            HUB.open(&mut s);
        }
        if let Some(o) = s.op(self.id) {
            o.progress = p.clone();
            if p.phase == Phase::Working {
                o.speed.take(p);
            }
        }
        HUB.tell(&mut s);
        loop {
            match s.op(self.id) {
                Some(o) if o.paused && !o.stop => s = HUB.wait(s),
                Some(o) => return !o.stop,
                None => return false,
            }
        }
    }
}

/// Begins an operation; `done` hears, on its thread, what came of it. `label` says what it is
/// about: "Beach.jpg", "3 items".
pub fn submit(task: Task, label: String, done: impl FnOnce(Outcome) + Send + 'static) {
    let id = {
        let mut s = HUB.lock();
        s.next += 1;
        s.running += 1;
        let id = s.next;
        s.ops.push(Op {
            id,
            what: task.what,
            label,
            dest: task.dest.clone(),
            progress: Progress::default(),
            speed: Speed::default(),
            paused: false,
            stop: false,
            question: None,
            answer: None,
        });
        id
    };
    let work = move || {
        let _com = crow_win32::com::init_sta();
        let mut clerk = Clerk {
            id,
            started: Instant::now(),
        };
        let out = engine::run(&task, &mut clerk);
        {
            let mut s = HUB.lock();
            s.ops.retain(|o| o.id != id);
            HUB.tell(&mut s);
        }
        done(out);
        end();
    };
    let spawned = std::thread::Builder::new()
        .name("transfer".into())
        .stack_size(STACK)
        .spawn(work);
    if let Err(e) = spawned {
        eprintln!("nothing was done: {e}");
        HUB.lock().ops.retain(|o| o.id != id);
        end();
    }
}

fn end() {
    let mut s = HUB.lock();
    s.running -= 1;
    HUB.changed.notify_all();
}

/// Whether the program that gave a file its name while it isn't whole ([`PART`]) is still
/// there: it may be working on it.
pub fn is_at_work(name: &str) -> bool {
    let pid = name.strip_prefix('~').and_then(|n| n.split('-').next());
    let Some(pid) = pid.and_then(|p| u32::from_str_radix(p, 16).ok()) else {
        return false;
    };
    if pid == std::process::id() {
        return true;
    }
    // Another program may have its number by now.
    let own = std::env::current_exe().ok();
    let own = own.as_deref().and_then(std::path::Path::file_name);
    match crow_win32::process::image_path(pid) {
        Ok(p) => std::path::Path::new(&p).file_name() == own,
        // There is one, and it doesn't say which.
        Err(e) => crow_win32::elevation::denied(&e),
    }
}

/// Waits until everything that was begun is done.
pub fn finish() {
    let mut s = HUB.lock();
    while s.running > 0 {
        s = HUB.wait(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_is_taken_now_and_then() {
        let mut s = Speed::default();
        let p = |done| Progress {
            bytes: 1000,
            bytes_done: done,
            ..Default::default()
        };
        s.take(&p(0));
        s.take(&p(100));
        assert!(s.samples.is_empty()); // too soon
        for i in 1..=MAX_SAMPLES as u64 + 1 {
            s.last = Some((Instant::now() - SPEED_EVERY, (i - 1) * 2));
            s.take(&p(i * 2));
        }
        assert!(s.samples.len() < MAX_SAMPLES && s.now > 0.0);
        let mut at = s.samples.windows(2);
        assert!(at.all(|w| w[0].at < w[1].at));
    }

    /// Two operations through the hub, and one that asks (its window stays hidden).
    #[test]
    fn operations_report() {
        let d = std::env::temp_dir().join(format!("crow-hub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("to")).unwrap();
        std::fs::write(d.join("a.txt"), "a").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..2 {
            let tx = tx.clone();
            let task = Task {
                what: What::Copy,
                items: vec![d.join("a.txt")],
                dest: Some(d.join("to")),
            };
            // The second one copies into a folder of its own.
            let _ = std::fs::create_dir(d.join("to"));
            submit(task, "a.txt".into(), move |o| tx.send(o).unwrap());
            let out = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(!out.stopped);
            assert_eq!(out.created.len(), 1);
            let _ = std::fs::rename(d.join("to"), d.join("done"));
        }
        finish();
        assert!(HUB.lock().ops.is_empty() && HUB.lock().window.is_none());

        let until = |f: &dyn Fn(&State) -> bool| {
            let t = Instant::now();
            while !f(&HUB.lock()) {
                assert!(t.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        for (answer, gone) in [(Answer::Stop, false), (Answer::Yes, true)] {
            let task = Task {
                what: What::Delete,
                items: vec![d.join("a.txt")],
                dest: None,
            };
            let tx = tx.clone();
            submit(task, "a.txt".into(), move |o| tx.send(o).unwrap());
            until(&|s| s.window.is_some() && s.ops.iter().any(|o| o.question.is_some()));
            let (id, q) = {
                let s = HUB.lock();
                (s.ops[0].id, s.ops[0].question.clone().unwrap())
            };
            // To a question before this one.
            let old = Arc::new(Question::Nuke(engine::Why::Asked, Vec::new()));
            HUB.answer(id, &old, Answer::Yes);
            std::thread::sleep(Duration::from_millis(20));
            assert!(d.join("a.txt").exists());
            HUB.answer(id, &q, answer);
            let out = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!((out.stopped, d.join("a.txt").exists()), (!gone, !gone));
            // The window goes when there is nothing more to show.
            until(&|s| s.window.is_none() && !s.opening);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
