//! The thread that plays: it reads sound files, runs the equalizer and keeps the device
//! busy. One song goes into the next without a gap. While nothing plays it sleeps.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crow_win32::decode::Decoder;
use crow_win32::playback::Output;
use crow_win32::{Win, com};

use crate::equalizer::{Equalizer, Gains};
use crate::spectrum::SIZE;
use crate::stretch::Stretch;

pub enum Order {
    /// Plays a file, from so many seconds on.
    Play(PathBuf, f64),
    /// What comes when this one ends.
    Next(Option<PathBuf>),
    Pause,
    Resume,
    Stop,
    Seek(f64),
    /// 0 to 1.
    Volume(f32),
    Equalizer(Option<Gains>),
    /// 1 is as it is; the pitch stays.
    Speed(f32),
}

/// What happened: `wparam` of the message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// It is the next one's turn, which plays already.
    WentOn,
    /// The last one ended.
    Ended,
    /// It cannot be played ([`Shared::trouble`]).
    Failed,
}

impl Event {
    const ALL: [Event; 3] = [Event::WentOn, Event::Ended, Event::Failed];

    pub fn of(wparam: usize) -> Option<Self> {
        Self::ALL.get(wparam).copied()
    }
}

/// What the thread tells.
#[derive(Default)]
pub struct Shared {
    /// Where it is, and how long it is, in seconds (the bits of an `f64`).
    at: AtomicU64,
    long: AtomicU64,
    pub playing: AtomicBool,
    pub rate: AtomicU32,
    /// The samples heard last, one channel.
    heard: Mutex<VecDeque<f32>>,
    trouble: Mutex<String>,
}

impl Shared {
    pub fn at(&self) -> f64 {
        f64::from_bits(self.at.load(Relaxed))
    }

    pub fn seconds(&self) -> f64 {
        f64::from_bits(self.long.load(Relaxed))
    }

    /// The last samples, for pictures.
    pub fn heard(&self) -> Vec<f32> {
        let h = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        h.iter().copied().collect()
    }

    pub fn trouble(&self) -> String {
        let t = self.trouble.lock().unwrap_or_else(PoisonError::into_inner);
        t.clone()
    }

    fn set_at(&self, s: f64) {
        self.at.store(s.max(0.0).to_bits(), Relaxed);
    }

    fn hear(&self, frames: &[f32]) {
        let mut h = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        for f in frames.as_chunks::<2>().0 {
            if h.len() >= SIZE {
                h.pop_front();
            }
            h.push_back((f[0] + f[1]) / 2.0);
        }
    }
}

pub struct Engine {
    tx: Sender<Order>,
    pub shared: Arc<Shared>,
}

impl Engine {
    /// `msg` is posted to the window when something happens ([`Event::of`]).
    pub fn new(win: Option<Win>, msg: u32) -> Self {
        let (tx, rx) = channel();
        let shared = Arc::new(Shared::default());
        if let Some(win) = win {
            let shared = shared.clone();
            let spawned = std::thread::Builder::new()
                .name("sound".into())
                .spawn(move || {
                    let _com = com::init_mta();
                    Thread::new(shared, move |e| {
                        win.post(msg, e as usize, 0);
                    })
                    .run(&rx);
                });
            if let Err(e) = spawned {
                eprintln!("sound: {e}");
            }
        }
        Self { tx, shared }
    }

    pub fn tell(&self, o: Order) {
        let _ = self.tx.send(o);
    }
}

struct Thread<F> {
    shared: Arc<Shared>,
    event: F,
    out: Option<Output>,
    song: Option<Decoder>,
    next: Option<PathBuf>,
    /// Ready for the device.
    queue: VecDeque<f32>,
    equalizer: Equalizer,
    stretch: Stretch,
    volume: f32,
    /// How loud the last samples were made, so changes are not heard as clicks.
    volume_now: f32,
    /// Frames put in the queue, and given to the device, since the last jump.
    made: u64,
    given: u64,
    /// The frame the song began at, and the time in it that was.
    base: (u64, f64),
    /// The frame the next song begins at, and how long that is.
    turn: Option<(u64, f64)>,
    /// The file is read to its end and there is no other.
    over: bool,
}

impl<F: Fn(Event)> Thread<F> {
    fn new(shared: Arc<Shared>, event: F) -> Self {
        Self {
            shared,
            event,
            out: None,
            song: None,
            next: None,
            queue: VecDeque::new(),
            equalizer: Equalizer::default(),
            stretch: Stretch::new(),
            volume: 1.0,
            volume_now: 1.0,
            made: 0,
            given: 0,
            base: (0, 0.0),
            turn: None,
            over: false,
        }
    }

    fn playing(&self) -> bool {
        self.shared.playing.load(Relaxed)
    }

    fn run(&mut self, rx: &Receiver<Order>) {
        loop {
            let order = match self.playing() {
                true => rx.try_recv(),
                false => rx.recv().map_err(|_| TryRecvError::Disconnected),
            };
            match order {
                Ok(o) => {
                    self.order(o);
                    continue;
                }
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            if let Err(e) = self.step() {
                // The device went away (headphones unplugged): the new default one.
                self.out = None;
                if self.step().is_err() {
                    self.fail(&e);
                }
            }
        }
    }

    fn fail(&mut self, e: &crow_win32::Error) {
        let mut t = self
            .shared
            .trouble
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *t = e.message().trim().to_string();
        drop(t);
        self.halt(false);
        (self.event)(Event::Failed);
    }

    /// Nothing plays any more; `going`: something else will at once.
    fn halt(&mut self, going: bool) {
        self.shared.playing.store(false, Relaxed);
        if let Some(o) = &mut self.out {
            let _ = o.pause();
            let _ = o.forget();
        }
        if !going {
            self.out = None;
            self.song = None;
        }
        self.queue.clear();
        self.stretch.clear();
        (self.made, self.given) = (0, 0);
        self.turn = None;
        self.over = false;
    }

    fn order(&mut self, o: Order) {
        match o {
            Order::Play(path, from) => {
                self.halt(true);
                self.next = None;
                match Decoder::open(&path) {
                    Ok(mut d) => {
                        if from > 0.0 {
                            let _ = d.seek(from);
                        }
                        self.base = (0, from);
                        self.shared.set_at(from);
                        self.shared.long.store(d.seconds.to_bits(), Relaxed);
                        self.song = Some(d);
                        self.shared.playing.store(true, Relaxed);
                    }
                    Err(e) => self.fail(&e),
                }
            }
            Order::Next(p) => self.next = p,
            Order::Pause => {
                if let Some(o) = &mut self.out {
                    let _ = o.pause();
                }
                self.shared.playing.store(false, Relaxed);
            }
            Order::Resume if self.song.is_some() => {
                if let Some(o) = &mut self.out {
                    let _ = o.resume();
                }
                self.shared.playing.store(true, Relaxed);
            }
            Order::Resume => {}
            Order::Stop => self.halt(false),
            Order::Seek(s) => {
                let was = self.playing();
                let Some(d) = &mut self.song else { return };
                let s = s.clamp(0.0, (d.seconds - 0.2).max(0.0));
                let _ = d.seek(s);
                self.halt(true);
                self.base = (0, s);
                self.shared.set_at(s);
                self.shared.playing.store(was, Relaxed);
            }
            Order::Volume(v) => self.volume = v.clamp(0.0, 1.0),
            Order::Equalizer(g) => self.equalizer.set(g),
            Order::Speed(v) if v != self.stretch.speed() => {
                let at = self.shared.at();
                self.stretch.set(v);
                // What was made ready has the old speed.
                if self.song.is_some() && self.turn.is_none() {
                    self.order(Order::Seek(at));
                }
            }
            Order::Speed(_) => {}
        }
    }

    /// Reads until there is enough for a sixth of a second.
    fn read(&mut self) -> crow_win32::Result<()> {
        loop {
            let Some(song) = &mut self.song else {
                self.over = true;
                return Ok(());
            };
            let rate = song.rate;
            if self.queue.len() >= rate as usize / 3 || self.over {
                return Ok(());
            }
            match song.read()? {
                Some(mut p) => {
                    self.equalizer.run(rate, &mut p.samples);
                    let samples = self.stretch.run(rate, p.samples);
                    self.made += samples.len() as u64 / 2;
                    self.queue.extend(samples);
                }
                None => match self.next.take().map(|f| Decoder::open(&f)) {
                    // Right after this one, if the device can go on as it is.
                    Some(Ok(d)) if d.rate == rate && self.turn.is_none() => {
                        self.turn = Some((self.made, d.seconds));
                        self.song = Some(d);
                    }
                    _ => self.over = true,
                },
            }
        }
    }

    fn step(&mut self) -> crow_win32::Result<()> {
        self.read()?;
        let Some(rate) = self.song.as_ref().map(|s| s.rate) else {
            self.halt(false);
            return Ok(());
        };
        if self.out.as_ref().is_none_or(|o| o.rate != rate) {
            let mut o = Output::open(rate)?;
            o.resume()?;
            self.out = Some(o);
        }
        let Some(out) = &mut self.out else {
            return Ok(());
        };
        self.shared.rate.store(rate, Relaxed);
        let n = (out.room()? * 2).min(self.queue.len());
        let mut block: Vec<f32> = self.queue.drain(..n).collect();
        self.shared.hear(&block);
        let frames = (block.len() / 2).max(1) as f32;
        let (from, to) = (self.volume_now, self.volume);
        for (i, f) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            // Quiet numbers sound louder than they are.
            let v = from + (to - from) * i as f32 / frames;
            f.iter_mut()
                .for_each(|s| *s = (*s * v * v).clamp(-1.0, 1.0));
        }
        self.volume_now = to;
        let first = self.given == 0;
        out.write(&block)?;
        self.given += block.len() as u64 / 2;
        if first {
            out.resume()?;
        }
        let waiting = out.queued()?;
        let heard = self.given - u64::from(waiting).min(self.given);
        if let Some((turn, long)) = self.turn
            && heard >= turn
        {
            self.turn = None;
            self.base = (turn, 0.0);
            self.shared.long.store(long.to_bits(), Relaxed);
            (self.event)(Event::WentOn);
        }
        let since = heard.saturating_sub(self.base.0) as f64 / f64::from(rate);
        let speed = f64::from(self.stretch.speed());
        self.shared.set_at(self.base.1 + since * speed);
        if self.over && self.queue.is_empty() && waiting == 0 {
            self.halt(false);
            (self.event)(Event::Ended);
            return Ok(());
        }
        out.wait(Duration::from_millis(100));
        Ok(())
    }
}
