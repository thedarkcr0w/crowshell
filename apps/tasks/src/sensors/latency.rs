//! Latency and speed, measured when asked (never by itself): the caches and memory, between
//! cores, the timer and the scheduler, interruptions, and a drive. A few seconds in all, on
//! a worker, and it stops within a moment of being told to.
//!
//! Nothing here needs rights or leaves anything behind: the drive test writes one small file
//! in the temporary folder and deletes it.

use std::hint::black_box;
use std::sync::Arc;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_win32::Win;
use crow_win32::hw::cpu::{self, Logical};

/// Waits beyond this many microseconds count as an interruption of a busy thread.
const INTERRUPTED_US: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    pub median: f64,
    /// 99 of 100 are at or below this.
    pub p99: f64,
    pub worst: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Results {
    /// (bytes walked, nanoseconds per step).
    pub curve: Vec<(usize, f32)>,
    /// Sizes of one L1 data, L2 and L3 cache.
    pub caches: [Option<usize>; 3],
    /// Gigabytes per second over all cores: read, write, copy.
    pub bandwidth: Option<[f64; 3]>,
    pub bandwidth_one: Option<[f64; 3]>,
    /// Nanoseconds one way between logical processors, row to column.
    pub cores: Vec<Vec<f32>>,
    /// How long a sleep of 1 ms takes, ms.
    pub sleep: Option<Spread>,
    /// Waking a waiting thread, µs.
    pub wake: Option<Spread>,
    /// (interruptions per second, the longest in µs) of a busy thread on the first and the
    /// last processor.
    pub stalls: Vec<(u32, f64, f64)>,
    /// Reading 4 KB somewhere, µs; and the drive's letter.
    pub disk: Option<Result<Spread, String>>,
    pub disk_letter: String,
}

#[derive(Default)]
pub struct State {
    pub results: Results,
    /// What is being measured now.
    pub step: Option<String>,
    pub done: f32,
    /// When the last run ended, and why it stopped early.
    pub ended: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
    rx: Option<Receiver<Message>>,
}

enum Message {
    Step(String, f32),
    Result(Box<Results>),
    End(bool),
}

/// The running measurement's side of things.
struct Run {
    cancel: Arc<AtomicBool>,
    tx: Sender<Message>,
    notify: Option<Win>,
    r: Results,
}

impl Run {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn tell(&self, m: Message) {
        let _ = self.tx.send(m);
        if let Some(w) = self.notify {
            w.post(super::READY, 1, 0);
        }
    }

    fn step(&self, what: &str, done: f32) {
        self.tell(Message::Step(what.into(), done));
    }

    fn show(&self) {
        self.tell(Message::Result(Box::new(self.r.clone())));
    }
}

impl State {
    pub fn running(&self) -> bool {
        self.cancel.is_some()
    }

    /// Starts a run, or stops the one that runs.
    pub fn toggle(&mut self, notify: Option<Win>) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let mut run = Run {
            cancel: cancel.clone(),
            tx,
            notify,
            r: Results::default(),
        };
        let started = std::thread::Builder::new()
            .name("latency".into())
            .spawn(move || {
                measure(&mut run);
                run.tell(Message::End(run.stopped()));
            });
        if started.is_ok() {
            self.results = Results::default();
            self.cancel = Some(cancel);
            self.rx = Some(rx);
            self.step = Some("Starting".into());
            self.done = 0.0;
            self.ended = None;
        }
    }

    /// Takes what the run has to say; whether it said something.
    pub fn take(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let all: Vec<Message> = rx.try_iter().collect();
        let any = !all.is_empty();
        for m in all {
            self.apply(m);
        }
        any
    }

    fn apply(&mut self, m: Message) {
        match m {
            Message::Step(s, d) => {
                self.step = Some(s);
                self.done = d;
            }
            Message::Result(r) => self.results = *r,
            Message::End(stopped) => {
                self.step = None;
                self.cancel = None;
                self.rx = None;
                self.ended = Some(if stopped {
                    "Stopped before the end".into()
                } else {
                    format!("Measured at {}", super::clock())
                });
            }
        }
    }

    /// Runs to the end (snapshots).
    pub fn run_now(&mut self) {
        self.toggle(None);
        while let Some(Ok(m)) = self
            .rx
            .as_ref()
            .map(|r| r.recv_timeout(Duration::from_secs(30)))
        {
            self.apply(m);
        }
    }

    /// Everything measured, as text.
    pub fn text(&self) -> String {
        let r = &self.results;
        let mut t = String::from("Latency and speed\n");
        for (b, ns) in &r.curve {
            t.push_str(&format!("{}\t{ns:.1} ns\n", size_text(*b)));
        }
        if let Some([a, b, c]) = r.bandwidth {
            t.push_str(&format!(
                "Memory, all cores\tread {a:.1}, write {b:.1}, copy {c:.1} GB/s\n"
            ));
        }
        if let Some([a, b, c]) = r.bandwidth_one {
            t.push_str(&format!(
                "Memory, one core\tread {a:.1}, write {b:.1}, copy {c:.1} GB/s\n"
            ));
        }
        for (name, s, unit) in [("Sleep of 1 ms", r.sleep, "ms"), ("Wake-up", r.wake, "µs")] {
            if let Some(s) = s {
                t.push_str(&format!(
                    "{name}\tmedian {:.2}, 99% {:.2}, worst {:.2} {unit}\n",
                    s.median, s.p99, s.worst
                ));
            }
        }
        if let Some(Ok(s)) = &r.disk {
            t.push_str(&format!(
                "Read 4 KB from {}\tmedian {:.0}, 99% {:.0}, worst {:.0} µs\n",
                r.disk_letter, s.median, s.p99, s.worst
            ));
        }
        if !r.cores.is_empty() {
            t.push_str("Between processors, ns\n");
            for row in &r.cores {
                let cells: Vec<String> = row.iter().map(|v| format!("{v:.0}")).collect();
                t.push_str(&cells.join("\t"));
                t.push('\n');
            }
        }
        t
    }
}

pub fn size_text(b: usize) -> String {
    if b >= 1 << 20 {
        format!("{} MB", b >> 20)
    } else {
        format!("{} KB", b >> 10)
    }
}

/// The middle, the 99th of a hundred and the worst of `v`.
fn spread(v: &mut [f64]) -> Option<Spread> {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    (n > 0).then(|| Spread {
        median: v[n / 2],
        p99: v[(n * 99 / 100).min(n - 1)],
        worst: v[n - 1],
    })
}

/// A small generator of even enough numbers (xorshift); results need not be secret.
struct Rng(u64);

impl Rng {
    fn new() -> Self {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        Self(t | 1)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 16) % n.max(1) as u64) as usize
    }

    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

/// One cache line; its first word is the index of the next to read.
#[repr(align(64))]
#[derive(Clone, Copy)]
struct Line([u32; 16]);

const LINE: usize = 64;
const LINES_PER_PAGE: usize = 4096 / LINE;
/// How many pages one stretch of the walk jumps about in: enough that no prefetcher follows,
/// few enough that their addresses stay translated (a page walk is not a cache miss).
const PAGES_PER_STRETCH: usize = 32;

/// Links the first `n` lines into one ring in an order no prefetcher guesses.
fn link(buf: &mut [Line], n: usize, rng: &mut Rng) {
    let pages = n.div_ceil(LINES_PER_PAGE);
    let mut order: Vec<usize> = (0..pages).collect();
    rng.shuffle(&mut order);
    let mut ring: Vec<u32> = Vec::with_capacity(n);
    for stretch in order.chunks(PAGES_PER_STRETCH) {
        let from = ring.len();
        for p in stretch {
            let first = p * LINES_PER_PAGE;
            ring.extend((first..(first + LINES_PER_PAGE).min(n)).map(|l| l as u32));
        }
        rng.shuffle(&mut ring[from..]);
    }
    for (i, at) in ring.iter().enumerate() {
        buf[*at as usize].0[0] = ring[(i + 1) % ring.len()];
    }
}

/// Nanoseconds per step along the ring.
fn walk(buf: &[Line], n: usize, time: Duration) -> f32 {
    let mut at = 0usize;
    // Once around first (when that is quick), so the caches hold what they can.
    for _ in 0..n.min(2 << 20) {
        at = buf[at].0[0] as usize;
    }
    let steps = 1 << 14;
    let start = Instant::now();
    let mut done = 0u64;
    let mut best = f32::MAX;
    loop {
        let lap = Instant::now();
        for _ in 0..steps / 8 {
            at = buf[at].0[0] as usize;
            at = buf[at].0[0] as usize;
            at = buf[at].0[0] as usize;
            at = buf[at].0[0] as usize;
            at = buf[at].0[0] as usize;
            at = buf[at].0[0] as usize;
            at = buf[at].0[0] as usize;
            at = buf[at].0[0] as usize;
        }
        done += 1;
        // The best lap: interruptions only ever add.
        best = best.min(lap.elapsed().as_nanos() as f32 / steps as f32);
        if start.elapsed() >= time && done >= 3 {
            break;
        }
    }
    black_box(at);
    best
}

/// A core away from the first one, which takes most interrupts.
fn quiet(t: &cpu::Topology) -> Option<Logical> {
    let l = &t.logical;
    l.get(l.len() * 3 / 4).or(l.last()).copied()
}

fn measure(run: &mut Run) {
    let t = cpu::topology();
    for (i, level) in [1u8, 2, 3].into_iter().enumerate() {
        run.r.caches[i] = t.cache(level).map(|c| c.size as usize);
    }
    caches(run, &t);
    bandwidth(run, &t);
    between_cores(run, &t);
    timers(run, &t);
    interruptions(run, &t);
    disk(run);
}

/// The sizes to walk: powers of two from 4 KB, and half-way points around the last cache.
fn sizes(l3: usize, most: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (12..30).map(|p| 1usize << p).collect();
    v.extend([l3 / 2, l3 * 3 / 4, l3].iter().map(|b| b & !4095));
    v.retain(|b| (4096..=most).contains(b));
    v.sort();
    v.dedup();
    v
}

fn caches(run: &mut Run, t: &cpu::Topology) {
    let l3 = run.r.caches[2].or(run.r.caches[1]).unwrap_or(8 << 20);
    // Beyond the last cache, but never more than an eighth of what is free.
    let free = crow_win32::procs::memory().map_or(256 << 20, |m| m.available as usize);
    let most = (l3 * 3).clamp(64 << 20, 512 << 20).min(free / 8);
    let all = sizes(l3, most);
    let Some(&last) = all.last() else { return };
    let mut rng = Rng::new();
    let pin = quiet(t);
    // A thread of its own: it stays pinned until it ends.
    std::thread::scope(|s| {
        s.spawn(|| {
            if let Some(l) = pin {
                cpu::pin_this_thread(l);
            }
            let mut buf = vec![Line([0; 16]); last / LINE];
            for (i, b) in all.iter().enumerate() {
                if run.stopped() {
                    return;
                }
                run.step(
                    &format!("Reading {} at random", size_text(*b)),
                    0.4 * i as f32 / all.len() as f32,
                );
                let n = b / LINE;
                link(&mut buf, n, &mut rng);
                let ms = if *b > l3 / 2 { 60 } else { 15 };
                let ns = walk(&buf, n, Duration::from_millis(ms));
                run.r.curve.push((*b, ns));
                run.show();
            }
        });
    });
}

/// Gigabytes per second of reading, writing and copying with one thread on each of `on`.
fn bandwidth_on(run: &Run, on: &[Logical], bytes: usize) -> Option<[f64; 3]> {
    const TIME: Duration = Duration::from_millis(140);
    let words = bytes / 8;
    let gate = Barrier::new(on.len());
    let cancel = &run.cancel;
    let each: Vec<[f64; 3]> = std::thread::scope(|s| {
        let hands: Vec<_> = on
            .iter()
            .map(|l| {
                let gate = &gate;
                s.spawn(move || {
                    cpu::pin_this_thread(*l);
                    let mut a = vec![1u64; words];
                    let mut out = [0.0; 3];
                    for (k, rate) in out.iter_mut().enumerate() {
                        gate.wait();
                        let start = Instant::now();
                        let mut moved = 0usize;
                        while start.elapsed() < TIME && !cancel.load(Ordering::Relaxed) {
                            match k {
                                0 => {
                                    let mut sum = [0u64; 16];
                                    for c in a.as_chunks::<16>().0 {
                                        for (x, y) in sum.iter_mut().zip(c) {
                                            *x = x.wrapping_add(*y);
                                        }
                                    }
                                    black_box(sum);
                                }
                                1 => {
                                    a.fill(black_box(moved as u64));
                                    black_box(&mut a);
                                }
                                _ => {
                                    // Half of it onto the other half: half as many copied.
                                    let (x, y) = a.split_at_mut(words / 2);
                                    y.copy_from_slice(x);
                                    black_box(&mut a);
                                    moved += words * 4;
                                    continue;
                                }
                            }
                            moved += words * 8;
                        }
                        *rate = moved as f64 / start.elapsed().as_secs_f64() / 1e9;
                    }
                    out
                })
            })
            .collect();
        hands.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    (each.len() == on.len() && !run.stopped()).then(|| {
        let mut sum = [0.0; 3];
        for e in each {
            for (s, v) in sum.iter_mut().zip(e) {
                *s += v;
            }
        }
        sum
    })
}

fn bandwidth(run: &mut Run, t: &cpu::Topology) {
    if run.stopped() {
        return;
    }
    run.step("Memory bandwidth", 0.42);
    let l3 = run.r.caches[2].unwrap_or(8 << 20);
    // One logical processor of each core.
    let mut on: Vec<Logical> = Vec::new();
    for l in &t.logical {
        if !on.iter().any(|o| o.core == l.core) {
            on.push(*l);
        }
    }
    let free = crow_win32::procs::memory().map_or(0, |m| m.available as usize);
    // Together well past the last cache, or it would be the cache that is measured.
    let each = (l3 * 5 / on.len().max(1)).clamp(16 << 20, 128 << 20);
    if on.is_empty() || each * on.len() > free / 4 {
        return;
    }
    run.r.bandwidth = bandwidth_on(run, &on, each);
    run.show();
    if run.stopped() {
        return;
    }
    let one = quiet(t).unwrap_or(on[0]);
    run.r.bandwidth_one = bandwidth_on(run, &[one], (l3 * 4).clamp(32 << 20, 384 << 20));
    run.show();
}

#[repr(align(128))]
struct Padded(AtomicU32);

/// Nanoseconds one way between two processors: a word handed back and forth.
fn hand_over(a: Logical, b: Logical, cancel: &AtomicBool) -> Option<f32> {
    const ROUNDS: u32 = 1500;
    const LAPS: u32 = 4;
    let word = Padded(AtomicU32::new(0));
    let give_up = AtomicBool::new(false);
    let wait = |v: u32| -> bool {
        let mut spins = 0u32;
        while word.0.load(Ordering::Acquire) != v {
            spins += 1;
            // Someone took a processor away: do not burn it.
            if spins > 40_000_000 || (spins.is_multiple_of(4096) && give_up.load(Ordering::Relaxed))
            {
                give_up.store(true, Ordering::Relaxed);
                return false;
            }
        }
        true
    };
    let total = ROUNDS * LAPS;
    std::thread::scope(|s| {
        s.spawn(|| {
            cpu::pin_this_thread(b);
            for i in 0..total {
                if !wait(2 * i + 1) {
                    return;
                }
                word.0.store(2 * i + 2, Ordering::Release);
            }
        });
        let best = s
            .spawn(|| {
                cpu::pin_this_thread(a);
                let mut best = f32::MAX;
                for lap in 0..LAPS {
                    if cancel.load(Ordering::Relaxed) {
                        give_up.store(true, Ordering::Relaxed);
                        return None;
                    }
                    let start = Instant::now();
                    for i in lap * ROUNDS..(lap + 1) * ROUNDS {
                        word.0.store(2 * i + 1, Ordering::Release);
                        if !wait(2 * i + 2) {
                            return None;
                        }
                    }
                    best = best.min(start.elapsed().as_nanos() as f32 / (2 * ROUNDS) as f32);
                }
                Some(best)
            })
            .join();
        best.ok().flatten()
    })
}

fn between_cores(run: &mut Run, t: &cpu::Topology) {
    let l: Vec<Logical> = t.logical.iter().copied().take(32).collect();
    let n = l.len();
    if n < 2 || run.stopped() {
        return;
    }
    run.r.cores = vec![vec![0.0; n]; n];
    let pairs = n * (n - 1) / 2;
    let mut done = 0;
    for a in 0..n {
        run.step("Between cores", 0.5 + 0.25 * done as f32 / pairs as f32);
        for b in a + 1..n {
            if run.stopped() {
                run.r.cores.clear();
                return;
            }
            // Another program may hold one of the two for a while: try again.
            let ns = (0..4)
                .find_map(|_| hand_over(l[a], l[b], &run.cancel))
                .unwrap_or(f32::NAN);
            run.r.cores[a][b] = ns;
            run.r.cores[b][a] = ns;
            done += 1;
        }
        run.show();
    }
}

fn timers(run: &mut Run, t: &cpu::Topology) {
    if run.stopped() {
        return;
    }
    run.step("Timer and scheduler", 0.78);
    let mut v: Vec<f64> = (0..80)
        .map(|_| {
            let s = Instant::now();
            std::thread::sleep(Duration::from_millis(1));
            s.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    run.r.sleep = spread(&mut v);
    run.show();
    if run.stopped() || t.logical.len() < 2 {
        return;
    }
    // Two threads waking each other: each one sleeps until the other wakes it.
    const ROUNDS: usize = 1500;
    let turn = AtomicU32::new(0);
    let gone = AtomicBool::new(false);
    let cancel = &run.cancel;
    let mut v = Vec::with_capacity(ROUNDS);
    let me = std::thread::current();
    std::thread::scope(|s| {
        let other = s.spawn(|| {
            while !gone.load(Ordering::Acquire) {
                if turn.load(Ordering::Acquire) == 1 {
                    turn.store(0, Ordering::Release);
                    me.unpark();
                } else {
                    std::thread::park_timeout(Duration::from_millis(50));
                }
            }
        });
        for _ in 0..ROUNDS {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            // Let the other one go to sleep first.
            let s = Instant::now();
            while s.elapsed() < Duration::from_micros(20) {
                std::hint::spin_loop();
            }
            let s = Instant::now();
            turn.store(1, Ordering::Release);
            other.thread().unpark();
            while turn.load(Ordering::Acquire) == 1 {
                std::thread::park_timeout(Duration::from_millis(50));
            }
            v.push(s.elapsed().as_secs_f64() * 1e6 / 2.0);
        }
        gone.store(true, Ordering::Release);
        other.thread().unpark();
    });
    run.r.wake = spread(&mut v);
    run.show();
}

/// Watches the clock on one processor with a thread nothing ordinary outranks: every jump is
/// time the hardware, a driver (its interrupts and DPCs) or a hypervisor took.
fn interruptions(run: &mut Run, t: &cpu::Topology) {
    let (Some(first), Some(last)) = (t.logical.first(), t.logical.last()) else {
        return;
    };
    for (i, l) in [first, last].into_iter().enumerate() {
        if run.stopped() || (i == 1 && first == last) {
            return;
        }
        run.step("Interruptions", 0.85 + 0.03 * i as f32);
        let l = *l;
        let got = std::thread::spawn(move || {
            cpu::pin_this_thread(l);
            cpu::raise_this_thread();
            let time = Duration::from_millis(250);
            let start = Instant::now();
            let mut last = start;
            let (mut n, mut worst) = (0u32, 0f64);
            while last.duration_since(start) < time {
                let now = Instant::now();
                let us = now.duration_since(last).as_nanos() as f64 / 1000.0;
                if us > INTERRUPTED_US {
                    n += 1;
                    worst = worst.max(us);
                }
                last = now;
            }
            (n, worst)
        })
        .join();
        if let Ok((n, worst)) = got {
            run.r.stalls.push((l.number as u32, n as f64 * 4.0, worst));
            run.show();
        }
    }
}

/// A part of `v` that starts at a multiple of 4096, `len` bytes long.
fn aligned(v: &mut [u8], len: usize) -> &mut [u8] {
    let off = v.as_ptr().align_offset(4096);
    &mut v[off..off + len]
}

/// Deletes the file when dropped, whatever happened.
struct Temporary(std::path::PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn disk(run: &mut Run) {
    if run.stopped() {
        return;
    }
    run.step("Reading 4 KB from the drive", 0.92);
    let dir = std::env::temp_dir();
    run.r.disk_letter = dir
        .to_string_lossy()
        .chars()
        .take(2)
        .collect::<String>()
        .to_uppercase();
    run.r.disk = disk_reads(run, &dir);
    run.show();
}

fn disk_reads(run: &Run, dir: &std::path::Path) -> Option<Result<Spread, String>> {
    use std::io::Write;
    use std::os::windows::fs::{FileExt, OpenOptionsExt};
    const SIZE: usize = 64 << 20;
    const CHUNK: usize = 1 << 20;
    /// CreateFile's FILE_FLAG_NO_BUFFERING: past Windows' cache, to the drive itself.
    const NO_BUFFERING: u32 = 0x2000_0000;
    let path = dir.join(format!("crowshell-latency-{}.tmp", std::process::id()));
    let file = Temporary(path);
    let go = || -> std::io::Result<Option<Spread>> {
        let mut space = vec![0x5Au8; CHUNK + 4096];
        let mut rng = Rng::new();
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(NO_BUFFERING)
            .open(&file.0)?;
        for _ in 0..SIZE / CHUNK {
            if run.stopped() {
                return Ok(None);
            }
            let b = aligned(&mut space, CHUNK);
            // Not all alike, so a drive that compresses has work to do.
            for k in (0..b.len()).step_by(16) {
                b[k] = rng.below(256) as u8;
            }
            f.write_all(b)?;
        }
        f.sync_all()?;
        drop(f);
        let f = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(NO_BUFFERING)
            .open(&file.0)?;
        let b = aligned(&mut space, 4096);
        let mut v = Vec::with_capacity(2000);
        let start = Instant::now();
        while v.len() < 2000 && start.elapsed() < Duration::from_millis(600) {
            if run.stopped() {
                return Ok(None);
            }
            let at = rng.below(SIZE / 4096) as u64 * 4096;
            let s = Instant::now();
            f.seek_read(b, at)?;
            v.push(s.elapsed().as_secs_f64() * 1e6);
        }
        Ok(spread(&mut v))
    };
    match go() {
        Ok(Some(s)) => Some(Ok(s)),
        Ok(None) => None,
        Err(e) => Some(Err(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_visits_every_line_once() {
        for n in [64usize, 100, 5000] {
            let mut b = vec![Line([0; 16]); n];
            link(&mut b, n, &mut Rng(7));
            let (mut at, mut seen) = (0usize, vec![false; n]);
            for _ in 0..n {
                assert!(!seen[at], "a short ring of {n}");
                seen[at] = true;
                at = b[at].0[0] as usize;
            }
            assert_eq!(at, 0);
        }
    }

    #[test]
    fn spreads_and_sizes() {
        let mut v: Vec<f64> = (1..=100).rev().map(f64::from).collect();
        let s = spread(&mut v).unwrap();
        assert_eq!((s.median, s.p99, s.worst), (51.0, 100.0, 100.0));
        assert_eq!(spread(&mut []), None);
        assert_eq!(size_text(48 << 10), "48 KB");
        assert_eq!(size_text(96 << 20), "96 MB");
        let z = sizes(96 << 20, 240 << 20);
        assert!(z.contains(&4096) && z.contains(&(48 << 20)) && z.contains(&(128 << 20)));
        assert!(z.iter().all(|b| *b <= 240 << 20));
    }

    #[test]
    fn aligned_buffers() {
        let mut v = vec![0u8; 3 * 4096];
        assert_eq!(aligned(&mut v, 4096).as_ptr() as usize % 4096, 0);
    }

    #[test]
    fn stops_when_told() {
        let mut s = State::default();
        s.toggle(None);
        assert!(s.running());
        s.toggle(None); // stop
        let start = Instant::now();
        while s.running() && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(10));
            s.take();
        }
        assert!(!s.running());
        assert!(s.ended.as_deref().is_some_and(|e| e.starts_with("Stopped")));
    }
}
