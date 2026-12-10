//! Many files at once. Most of the time a small file takes is spent asking Windows, the drive
//! and the antivirus for things, one after the other; a drive without moving parts answers
//! several at the same time. Only files nobody has to be asked about are copied here: what
//! doesn't work is left as it was, and the engine does it again, one by one, and asks.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use crow_win32::copying::{self, Step};
use crow_win32::fileinfo::long;

/// More at once is no faster.
const THREADS: usize = 8;

/// Files up to this size are written in one go, under the name they are to have.
pub const SMALL: u64 = 256 << 10;

/// A file to be copied to a name that isn't taken.
pub struct Job {
    pub from: PathBuf,
    pub to: PathBuf,
    /// What it is called until it is whole.
    pub part: Option<PathBuf>,
    pub size: u64,
}

/// What became of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum End {
    /// Nothing is there that wasn't.
    #[default]
    Not,
    Done,
    /// It was to be moved: the copy is whole, but the file itself can't be deleted.
    Kept,
}

struct Shared<'a> {
    jobs: &'a [Job],
    ends: Vec<Mutex<End>>,
    moving: bool,
    next: AtomicUsize,
    bytes: AtomicU64,
    files: AtomicU64,
    stop: AtomicBool,
    /// Held while the user has it paused: everyone waits at it.
    gate: Mutex<()>,
    /// How many threads are at work.
    busy: Mutex<usize>,
    ended: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Copies files, or moves them to another drive: what became of each, and whether the user let
/// it go on. `hear` is told of bytes, files and the file being worked on, about as often as
/// `every`, and answers false to stop; as long as it takes to answer, nothing goes on.
pub fn run(
    jobs: &[Job],
    moving: bool,
    quick: bool,
    every: Duration,
    hear: &mut dyn FnMut(u64, u64, &Path) -> bool,
) -> (Vec<End>, bool) {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let threads = match quick {
        true => THREADS.min(cores).min(jobs.len()),
        false => 1,
    };
    let s = Shared {
        jobs,
        ends: jobs.iter().map(|_| Mutex::default()).collect(),
        moving,
        next: AtomicUsize::new(0),
        bytes: AtomicU64::new(0),
        files: AtomicU64::new(0),
        stop: AtomicBool::new(false),
        gate: Mutex::new(()),
        busy: Mutex::new(threads),
        ended: Condvar::new(),
    };
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| s.work());
        }
        loop {
            let busy = lock(&s.busy);
            let r = s.ended.wait_timeout_while(busy, every, |n| *n > 0);
            let over = r.is_ok_and(|(n, _)| *n == 0);
            if !s.stop.load(Relaxed) {
                let at = s.next.load(Relaxed).clamp(1, jobs.len().max(1)) - 1;
                let now = jobs.get(at).map_or(Path::new(""), |j| &j.from);
                let _shut = lock(&s.gate);
                if !hear(s.bytes.load(Relaxed), s.files.load(Relaxed), now) {
                    s.stop.store(true, Relaxed);
                }
            }
            if over {
                break;
            }
        }
    });
    let ends = s.ends.iter().map(|e| *lock(e)).collect();
    (ends, !s.stop.load(Relaxed))
}

impl Shared<'_> {
    /// Waits while it is paused. False: stop.
    fn go_on(&self) -> bool {
        drop(lock(&self.gate));
        !self.stop.load(Relaxed)
    }

    fn work(&self) {
        while self.go_on() {
            let i = self.next.fetch_add(1, Relaxed);
            let Some(job) = self.jobs.get(i) else { break };
            let mut told = 0;
            let end = job.run(self.moving, &mut |n| {
                // Wraps around to less, if Windows should ever say less.
                self.bytes.fetch_add(n.wrapping_sub(told), Relaxed);
                told = n;
                self.go_on()
            });
            let whole = match end {
                End::Not => 0,
                _ => job.size,
            };
            self.bytes.fetch_add(whole.wrapping_sub(told), Relaxed);
            if end != End::Not {
                self.files.fetch_add(1, Relaxed);
            }
            *lock(&self.ends[i]) = end;
        }
        *lock(&self.busy) -= 1;
        self.ended.notify_one();
    }
}

impl Job {
    fn run(&self, moving: bool, on: &mut dyn FnMut(u64) -> bool) -> End {
        let first = self.part.as_deref().unwrap_or(&self.to);
        let delete = |p: &Path| Step::DeleteFile(p.to_path_buf()).run(&mut |_| true);
        match copying::copy(&self.from, first, on) {
            Ok(true) => {}
            // Windows deletes what it didn't finish. A name of our own is looked after once
            // more; any other may be somebody else's file, which is in the way.
            Ok(false) => return End::Not,
            Err(e) => {
                if self.part.is_some() && !copying::exists(&e) {
                    let _ = delete(first);
                }
                return End::Not;
            }
        }
        // From here on it is there, and ours.
        let len = std::fs::symlink_metadata(long(first)).map(|m| m.len());
        let mut whole = len.is_ok_and(|n| n == self.size);
        if whole && moving {
            // On the disk, before the other one is deleted.
            let f = std::fs::OpenOptions::new().write(true).open(long(first));
            whole = f.map_or(true, |f| f.sync_all().is_ok());
        }
        if let Some(part) = &self.part
            && whole
        {
            whole = copying::rename(part, &self.to, false).is_ok();
        }
        if !whole {
            let _ = delete(first);
            return End::Not;
        }
        match moving && delete(&self.from).is_err() {
            true => End::Kept,
            false => End::Done,
        }
    }
}
