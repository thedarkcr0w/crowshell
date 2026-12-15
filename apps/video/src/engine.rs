//! Playing one film: a thread that reads it (and decodes its subtitles), one that decodes its
//! pictures, and one that decodes its sound and keeps the sound device busy. The sound is the
//! clock the pictures are shown by ([`Clock`]); a film without sound runs on the PC's clock.
//! The pictures go to the screen's thread (`screen.rs`), which shows each when it is due.
//!
//! Everything waits on something: a queue, the device's event, a signal. Paused, nothing
//! runs. A seek counts up the serial number: what belongs to an older one is dropped wherever
//! it is met.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crow_render::ffmpeg::{
    self, Accel, AudioFilter, Decoder, Frame, Got, HwDevice, Input, Media, Packet, Resampler, Seek,
    StreamInfo, Subtitle, VideoFilter,
};
use crow_win32::playback::Output;
use crow_win32::{Win, com};

/// The device's rate: everything is converted to it.
pub const RATE: u32 = 48_000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What happened: `wparam` of the message posted to the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// The film is open ([`Shared::opened`]).
    Opened,
    /// It can't be played ([`Shared::trouble`]).
    Failed,
    /// It played to its end.
    Ended,
    /// New subtitles were read ([`Shared::take_subtitles`]).
    Subtitles,
    /// The first picture after a seek is shown.
    Shown,
}

impl Event {
    const ALL: [Event; 5] = [
        Event::Opened,
        Event::Failed,
        Event::Ended,
        Event::Subtitles,
        Event::Shown,
    ];

    pub fn of(wparam: usize) -> Option<Self> {
        Self::ALL.get(wparam).copied()
    }
}

/// A flag to wait for, set by others.
#[derive(Default)]
pub struct Signal {
    set: Mutex<bool>,
    cv: Condvar,
}

impl Signal {
    pub fn wake(&self) {
        *lock(&self.set) = true;
        self.cv.notify_all();
    }

    /// Until woken, or `most` has gone by.
    pub fn wait(&self, most: Option<Duration>) {
        let mut set = lock(&self.set);
        let until = most.map(|m| Instant::now() + m);
        while !*set {
            match until {
                None => set = self.cv.wait(set).unwrap_or_else(PoisonError::into_inner),
                Some(u) => {
                    let left = u.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    set = self
                        .cv
                        .wait_timeout(set, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            }
        }
        *set = false;
    }
}

/// A queue between two threads, as large as `most` items or `bytes`.
pub struct Queue<T> {
    inner: Mutex<Inner<T>>,
    cv: Condvar,
    most: usize,
    bytes: usize,
}

struct Inner<T> {
    items: VecDeque<(T, usize)>,
    bytes: usize,
    ended: bool,
    /// Counts the nudges: who waits gives up when it changes.
    nudges: u64,
}

/// What a wait for an item gave.
pub enum Popped<T> {
    Item(T),
    /// Someone wants the waiting thread to look at something else.
    Nudged,
    /// The queue is closed for good.
    Ended,
}

impl<T> Queue<T> {
    pub fn new(most: usize, bytes: usize) -> Self {
        Self {
            inner: Mutex::new(Inner {
                items: VecDeque::new(),
                bytes: 0,
                ended: false,
                nudges: 0,
            }),
            cv: Condvar::new(),
            most,
            bytes,
        }
    }

    /// Adds an item, waiting while the queue is full and `wanted(item)`; gives it back when
    /// it was not added (not wanted any more, nudged, closed).
    pub fn push(&self, item: T, size: usize, wanted: impl Fn(&T) -> bool) -> Result<(), T> {
        let mut q = lock(&self.inner);
        let nudges = q.nudges;
        loop {
            if q.ended || !wanted(&item) {
                return Err(item);
            }
            let full =
                q.items.len() >= self.most || (q.bytes + size > self.bytes && !q.items.is_empty());
            if !full {
                q.items.push_back((item, size));
                q.bytes += size;
                self.cv.notify_all();
                return Ok(());
            }
            if q.nudges != nudges {
                return Err(item);
            }
            q = self.cv.wait(q).unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub fn pop(&self) -> Popped<T> {
        let mut q = lock(&self.inner);
        let nudges = q.nudges;
        loop {
            if let Some((t, size)) = q.items.pop_front() {
                q.bytes -= size;
                self.cv.notify_all();
                return Popped::Item(t);
            }
            if q.ended {
                return Popped::Ended;
            }
            if q.nudges != nudges {
                return Popped::Nudged;
            }
            q = self.cv.wait(q).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Adds an item however full the queue is (a marker).
    pub fn put(&self, item: T) {
        let mut q = lock(&self.inner);
        if !q.ended {
            q.items.push_back((item, 0));
            self.cv.notify_all();
        }
    }

    pub fn try_pop(&self) -> Option<T> {
        let mut q = lock(&self.inner);
        let (t, size) = q.items.pop_front()?;
        q.bytes -= size;
        self.cv.notify_all();
        Some(t)
    }

    /// Looks at the first item.
    pub fn front<R>(&self, f: impl FnOnce(Option<&T>) -> R) -> R {
        let q = lock(&self.inner);
        f(q.items.front().map(|(t, _)| t))
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        lock(&self.inner).items.len()
    }

    pub fn clear(&self) {
        let mut q = lock(&self.inner);
        q.items.clear();
        q.bytes = 0;
        q.nudges += 1;
        self.cv.notify_all();
    }

    /// Wakes whoever waits on it.
    pub fn nudge(&self) {
        lock(&self.inner).nudges += 1;
        self.cv.notify_all();
    }

    pub fn close(&self) {
        let mut q = lock(&self.inner);
        q.ended = true;
        q.items.clear();
        q.bytes = 0;
        self.cv.notify_all();
    }
}

/// Where the film is: a time and when it was, going on at the speed while it runs.
#[derive(Default)]
pub struct Clock {
    state: Mutex<ClockState>,
}

#[derive(Clone, Copy)]
struct ClockState {
    at: f64,
    when: Option<Instant>,
    running: bool,
    speed: f64,
}

impl Default for ClockState {
    fn default() -> Self {
        Self {
            at: 0.0,
            when: None,
            running: false,
            speed: 1.0,
        }
    }
}

impl Clock {
    pub fn now(&self) -> f64 {
        let s = *lock(&self.state);
        match (s.running, s.when) {
            (true, Some(w)) => s.at + w.elapsed().as_secs_f64() * s.speed,
            _ => s.at,
        }
    }

    pub fn running(&self) -> bool {
        lock(&self.state).running
    }

    pub fn set(&self, at: f64, running: bool) {
        let mut s = lock(&self.state);
        s.at = at;
        s.when = Some(Instant::now());
        s.running = running;
    }

    /// Stops it where it is.
    #[cfg(test)]
    pub fn hold(&self) {
        let now = self.now();
        self.set(now, false);
    }

    pub fn set_speed(&self, speed: f64) {
        let now = self.now();
        let mut s = lock(&self.state);
        s.at = now;
        s.when = Some(Instant::now());
        s.speed = speed;
    }

    pub fn speed(&self) -> f64 {
        lock(&self.state).speed
    }
}

/// Something read for a decoder.
pub enum Item {
    Packet(Packet, u64),
    /// From here on, `serial`; with a decoder to use from now on, when it changes.
    Flush(u64, Option<Decoder>),
    /// The film was read to its end.
    End(u64),
}

impl Item {
    fn serial(&self) -> u64 {
        match self {
            Item::Packet(_, s) | Item::Flush(s, _) | Item::End(s) => *s,
        }
    }

    fn size(&self) -> usize {
        match self {
            Item::Packet(p, _) => p.size() + 64,
            _ => 64,
        }
    }
}

/// A decoded picture.
pub struct Picture {
    pub frame: Frame,
    /// Seconds from the film's start, and how long it is shown.
    pub pts: f64,
    pub duration: f64,
    pub serial: u64,
}

pub enum Pic {
    Frame(Picture),
    /// No more pictures.
    End(u64),
}

impl Pic {
    pub fn serial(&self) -> u64 {
        match self {
            Pic::Frame(p) => p.serial,
            Pic::End(s) => *s,
        }
    }
}

/// How interlaced pictures are made whole.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Deinterlace {
    /// Pictures that say they are interlaced.
    #[default]
    Auto,
    On,
    Off,
}

/// What a film opened with.
pub struct Opened {
    pub url: String,
    pub streams: Vec<StreamInfo>,
    pub duration: Option<f64>,
    pub format: (String, String),
    pub bit_rate: i64,
    pub tags: Vec<(String, String)>,
    pub chapters: Vec<(f64, String)>,
    pub cover: Option<Vec<u8>>,
    pub video: Option<usize>,
    pub audio: Option<usize>,
    pub subtitle: Option<usize>,
    /// The decoder of the pictures, and whether it is on the graphics card.
    pub decoder: String,
    pub on_gpu: bool,
}

impl Opened {
    pub fn stream(&self, i: Option<usize>) -> Option<&StreamInfo> {
        self.streams.get(i?)
    }

    pub fn of(&self, media: Media) -> Vec<&StreamInfo> {
        self.streams
            .iter()
            .filter(|s| s.media == Some(media) && !s.picture)
            .collect()
    }
}

/// The equalizer and evening out the loudness.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Sound {
    /// Ten bands' gains in dB, or none.
    pub equalizer: Option<[f32; 10]>,
    pub normalize: bool,
}

/// The bands of the equalizer.
pub const BANDS: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];

impl Sound {
    fn chain(&self, speed: f64) -> String {
        let mut parts = Vec::new();
        let mut s = speed;
        // `atempo` goes from a half to a hundred times; a quarter is two halves.
        while s < 0.5 {
            parts.push("atempo=0.5".to_string());
            s /= 0.5;
        }
        if (s - 1.0).abs() > 1e-3 {
            parts.push(format!("atempo={s:.4}"));
        }
        if let Some(g) = &self.equalizer {
            for (f, g) in BANDS.iter().zip(g) {
                if g.abs() > 0.05 {
                    parts.push(format!("equalizer=f={f}:t=o:w=1:g={g:.1}"));
                }
            }
        }
        if self.normalize {
            parts.push("dynaudnorm=f=250:g=15".into());
        }
        parts.join(",")
    }
}

/// What the threads share, and the window's thread reads.
pub struct Shared {
    win: Option<Win>,
    msg: u32,
    pub stop: Arc<AtomicBool>,
    pub serial: AtomicU64,
    pub paused: AtomicBool,
    /// Show the next picture once, paused.
    pub step: AtomicBool,
    pub clock: Clock,
    pub vq: Queue<Item>,
    pub aq: Queue<Item>,
    pub pictures: Queue<Pic>,
    /// The screen's thread: woken when there is something for it.
    pub screen: Arc<Signal>,
    audio_wake: Signal,
    opened: Mutex<Option<Arc<Opened>>>,
    trouble: Mutex<String>,
    /// New subtitles, and how many times they were all let go of (a seek, another track).
    subtitles: Mutex<(u64, Vec<Subtitle>)>,
    /// The seek under way: its serial, where to, and whether exactly.
    target: Mutex<(u64, f64, bool)>,
    /// How far the film was read (seconds).
    buffered: AtomicU64,
    /// 0 to 2, and whether it is silent.
    volume: AtomicU32,
    pub muted: AtomicBool,
    /// Seconds the sound comes later than the pictures.
    audio_delay: AtomicU64,
    sound: Mutex<Sound>,
    /// Sound is being played (a track, and a device): the clock is the sound's.
    pub audible: AtomicBool,
    /// The sound of the current serial is all heard.
    pub audio_done: AtomicBool,
    pub dropped: AtomicU64,
    pub shown: AtomicU64,
    /// The pictures are decoded by the graphics card now.
    pub on_gpu: AtomicBool,
}

fn f64_of(a: &AtomicU64) -> f64 {
    f64::from_bits(a.load(Relaxed))
}

impl Shared {
    fn tell(&self, e: Event) {
        if let Some(w) = self.win {
            w.post(self.msg, e as usize, 0);
        }
    }

    pub fn opened(&self) -> Option<Arc<Opened>> {
        lock(&self.opened).clone()
    }

    pub fn trouble(&self) -> String {
        lock(&self.trouble).clone()
    }

    fn fail(&self, why: &str) {
        *lock(&self.trouble) = why.trim().to_string();
        self.tell(Event::Failed);
    }

    /// What was read since, and the count of times everything before was let go of.
    pub fn take_subtitles(&self) -> (u64, Vec<Subtitle>) {
        let mut s = lock(&self.subtitles);
        (s.0, std::mem::take(&mut s.1))
    }

    fn forget_subtitles(&self) {
        let mut s = lock(&self.subtitles);
        s.0 += 1;
        s.1.clear();
        drop(s);
        self.tell(Event::Subtitles);
    }

    pub fn buffered(&self) -> f64 {
        f64_of(&self.buffered)
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Relaxed))
    }

    pub fn audio_delay(&self) -> f64 {
        f64_of(&self.audio_delay)
    }

    /// The time the pictures are shown by: the sound's, as late as it is.
    pub fn video_clock(&self) -> f64 {
        let now = self.clock.now();
        match self.audible.load(Relaxed) {
            true => now + self.audio_delay(),
            false => now,
        }
    }

    pub fn target(&self) -> (u64, f64, bool) {
        *lock(&self.target)
    }

    pub fn tell_shown(&self) {
        self.tell(Event::Shown);
    }

    pub fn ended(&self) {
        self.tell(Event::Ended);
    }
}

/// What the reader is asked to do.
enum Cmd {
    Seek(f64, bool, u64),
    Audio(Option<usize>),
    Subtitle(Option<usize>),
    /// The pictures from now on in memory (the card can't, or deinterlacing).
    Software,
    Quit,
}

/// Where to begin, and how.
#[derive(Clone)]
pub struct Wish {
    pub start: f64,
    /// A track by number, or the usual.
    pub audio: Option<usize>,
    pub subtitle: Option<Option<usize>>,
    pub hardware: bool,
    pub deinterlace: Deinterlace,
    pub speed: f64,
    pub volume: f32,
    pub muted: bool,
    pub sound: Sound,
    pub paused: bool,
}

/// A film being played.
pub struct Engine {
    tx: Sender<Cmd>,
    pub shared: Arc<Shared>,
    reader: Option<JoinHandle<()>>,
}

impl Engine {
    /// Starts reading `url`. `msg` is posted to `win` ([`Event`]); `screen` is woken when
    /// there are pictures; `device` gives the graphics card to decode on, once FFmpeg is
    /// loaded.
    pub fn open(
        url: &str,
        wish: Wish,
        win: Option<Win>,
        msg: u32,
        screen: Arc<Signal>,
        device: impl FnOnce() -> Option<HwDevice> + Send + 'static,
    ) -> Self {
        let (tx, rx) = channel();
        let shared = Arc::new(Shared {
            win,
            msg,
            stop: Arc::new(AtomicBool::new(false)),
            serial: AtomicU64::new(1),
            paused: AtomicBool::new(wish.paused),
            step: AtomicBool::new(false),
            clock: Clock::default(),
            vq: Queue::new(2000, 48 << 20),
            aq: Queue::new(4000, 8 << 20),
            pictures: Queue::new(4, usize::MAX),
            screen,
            audio_wake: Signal::default(),
            opened: Mutex::new(None),
            trouble: Mutex::new(String::new()),
            subtitles: Mutex::new((0, Vec::new())),
            target: Mutex::new((1, wish.start, true)),
            buffered: AtomicU64::new(0f64.to_bits()),
            volume: AtomicU32::new(wish.volume.to_bits()),
            muted: AtomicBool::new(wish.muted),
            audio_delay: AtomicU64::new(0f64.to_bits()),
            sound: Mutex::new(wish.sound.clone()),
            audible: AtomicBool::new(false),
            audio_done: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
            shown: AtomicU64::new(0),
            on_gpu: AtomicBool::new(false),
        });
        shared.clock.set(wish.start, false);
        shared.clock.set_speed(wish.speed);
        let s = shared.clone();
        let url = url.to_string();
        let tx2 = tx.clone();
        let reader = std::thread::Builder::new()
            .name("film reader".into())
            .spawn(move || {
                let _com = com::init_mta();
                read(&s, &url, wish, tx2, rx, device);
                // Nothing goes on after the reader.
                s.vq.close();
                s.aq.close();
                s.screen.wake();
            })
            .ok();
        Self { tx, shared, reader }
    }

    fn tell(&self, c: Cmd) {
        let _ = self.tx.send(c);
        // A reader waiting for room in a queue looks at what it was told.
        self.shared.vq.nudge();
        self.shared.aq.nudge();
    }

    pub fn paused(&self) -> bool {
        self.shared.paused.load(Relaxed)
    }

    pub fn pause(&self, on: bool) {
        let s = &self.shared;
        s.paused.store(on, Relaxed);
        let now = s.clock.now();
        // The device goes on from where it stopped.
        s.clock.set(now, !on);
        s.audio_wake.wake();
        s.aq.nudge();
        s.screen.wake();
    }

    /// Goes to `at` seconds; `exact`: the picture there, not the key frame near it.
    pub fn seek(&self, at: f64, exact: bool) {
        let s = &self.shared;
        let at = match s.opened().and_then(|o| o.duration) {
            Some(d) => at.clamp(0.0, (d - 0.05).max(0.0)),
            None => at.max(0.0),
        };
        let serial = s.begin_serial(at, exact);
        self.tell(Cmd::Seek(at, exact, serial));
        s.audio_wake.wake();
        s.screen.wake();
    }

    /// The next picture, paused.
    pub fn step(&self) {
        self.shared.step.store(true, Relaxed);
        self.shared.screen.wake();
    }

    pub fn set_volume(&self, v: f32, muted: bool) {
        self.shared
            .volume
            .store(v.clamp(0.0, 2.0).to_bits(), Relaxed);
        self.shared.muted.store(muted, Relaxed);
    }

    pub fn set_audio_delay(&self, d: f64) {
        self.shared.audio_delay.store(d.to_bits(), Relaxed);
        self.shared.screen.wake();
    }

    /// A new speed: what was ready is played again at it.
    pub fn set_speed(&self, speed: f64) {
        let now = self.shared.clock.now();
        self.shared.clock.set_speed(speed);
        if self.shared.opened().is_some() {
            self.seek(now, true);
        }
    }

    pub fn set_sound(&self, sound: Sound) {
        *lock(&self.shared.sound) = sound;
    }

    pub fn choose_audio(&self, track: Option<usize>) {
        self.tell(Cmd::Audio(track));
    }

    pub fn choose_subtitle(&self, track: Option<usize>) {
        self.tell(Cmd::Subtitle(track));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let s = &self.shared;
        s.stop.store(true, Relaxed);
        let _ = self.tx.send(Cmd::Quit);
        s.vq.close();
        s.aq.close();
        s.pictures.close();
        s.audio_wake.wake();
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

/// The video stream to play: the largest picture that is not a song's cover.
fn best_video(streams: &[StreamInfo]) -> Option<usize> {
    streams
        .iter()
        .filter(|s| s.media == Some(Media::Video) && !s.picture)
        .max_by_key(|s| (s.default, u64::from(s.width) * u64::from(s.height)))
        .map(|s| s.index)
}

fn best_audio(streams: &[StreamInfo]) -> Option<usize> {
    let all: Vec<&StreamInfo> = streams
        .iter()
        .filter(|s| s.media == Some(Media::Audio))
        .collect();
    all.iter()
        .find(|s| s.default)
        .or(all.first())
        .map(|s| s.index)
}

/// The subtitles shown at first: those marked as forced or as the usual ones.
fn best_subtitle(streams: &[StreamInfo]) -> Option<usize> {
    streams
        .iter()
        .filter(|s| s.media == Some(Media::Subtitle))
        .find(|s| s.forced || s.default)
        .map(|s| s.index)
}

/// Whether the graphics card is worth trying for a stream: what Direct3D 11 decodes is
/// 4:2:0 in 8 or 10 bits, and progressive pictures (the card's own check comes after).
fn card_can(s: &StreamInfo, deint: Deinterlace) -> bool {
    let progressive = match deint {
        Deinterlace::Off => true,
        Deinterlace::On => false,
        Deinterlace::Auto => !s.interlaced,
    };
    let format = matches!(
        s.pixel_format.as_str(),
        "yuv420p" | "yuvj420p" | "yuv420p10le" | "nv12" | "p010le" | ""
    );
    let h264_10 = s.codec == "h264" && s.bit_depth > 8;
    progressive && format && !h264_10
}

/// Which queue a packet goes to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum To {
    Pictures,
    Sound,
}

impl Shared {
    fn queue(&self, to: To) -> &Queue<Item> {
        match to {
            To::Pictures => &self.vq,
            To::Sound => &self.aq,
        }
    }

    /// Everything from now on belongs to a new serial, at `at`.
    fn begin_serial(&self, at: f64, exact: bool) -> u64 {
        let serial = self.serial.fetch_add(1, Relaxed) + 1;
        *lock(&self.target) = (serial, at, exact);
        self.vq.clear();
        self.aq.clear();
        self.pictures.clear();
        self.audio_done.store(!self.audible.load(Relaxed), Relaxed);
        self.clock.set(at, false);
        serial
    }
}

/// The reader: opens the film, starts the decoders' threads and feeds them.
fn read(
    s: &Arc<Shared>,
    url: &str,
    wish: Wish,
    tx: Sender<Cmd>,
    rx: Receiver<Cmd>,
    device: impl FnOnce() -> Option<HwDevice>,
) {
    if let Err(e) = ffmpeg::api() {
        return s.fail(&e.to_string());
    }
    let mut input = match Input::open(url, s.stop.clone()) {
        Ok(i) => i,
        Err(_) if s.stop.load(Relaxed) => return,
        Err(e) => return s.fail(&format!("This can't be played: {e}.")),
    };
    let streams = input.streams();
    let video = best_video(&streams);
    let is = |i: usize, m: Media| streams.get(i).is_some_and(|s| s.media == Some(m));
    let audio = wish
        .audio
        .filter(|&a| is(a, Media::Audio))
        .or_else(|| best_audio(&streams));
    let subtitle = match wish.subtitle {
        Some(choice) => choice.filter(|&i| is(i, Media::Subtitle)),
        None => best_subtitle(&streams),
    };
    if video.is_none() && audio.is_none() {
        return s.fail("There are no pictures or sound in this file that Video can play.");
    }
    let hw = match (wish.hardware, video.and_then(|v| streams.get(v))) {
        (true, Some(v)) if card_can(v, wish.deinterlace) => device(),
        _ => None,
    };
    let vdec = video.and_then(|v| {
        let accel = match &hw {
            Some(h) => Accel::Hardware(h),
            None => Accel::Software { threads: 0 },
        };
        Decoder::open(&input, v, accel)
            .inspect_err(|e| eprintln!("video decoder: {e}"))
            .ok()
    });
    let adec = audio.and_then(|a| Decoder::open(&input, a, Accel::Software { threads: 1 }).ok());
    if vdec.is_none() && adec.is_none() {
        return s.fail("Video has no decoder for what is in this file.");
    }
    let sdec = subtitle.and_then(|i| Decoder::open(&input, i, Accel::Software { threads: 1 }).ok());
    let on_gpu = vdec.as_ref().is_some_and(|d| d.on_gpu);
    s.on_gpu.store(on_gpu, Relaxed);
    let opened = Arc::new(Opened {
        url: url.to_string(),
        duration: input.duration(),
        format: input.format(),
        bit_rate: input.bit_rate(),
        tags: input.tags(),
        chapters: input.chapters(),
        cover: input.cover(),
        video: video.filter(|_| vdec.is_some()),
        audio: audio.filter(|_| adec.is_some()),
        subtitle: subtitle.filter(|_| sdec.is_some()),
        decoder: vdec.as_ref().map(|d| d.name.clone()).unwrap_or_default(),
        on_gpu,
        streams,
    });
    *lock(&s.opened) = Some(opened.clone());
    s.audible.store(opened.audio.is_some(), Relaxed);
    s.audio_done.store(opened.audio.is_none(), Relaxed);
    if wish.start > 0.5 {
        let _ = input.seek(wish.start, Seek::Before);
    }
    s.tell(Event::Opened);

    let start = input.start();
    let mut threads = Vec::new();
    if let (Some(d), Some(v)) = (vdec, opened.video) {
        let info = &opened.streams[v];
        let times = Times {
            tb: input.time_base(v),
            tb_pair: info.time_base,
            start,
            frame: 1.0 / info.fps.unwrap_or(25.0).max(1.0),
            deint: wish.deinterlace,
        };
        let (s2, tx2) = (s.clone(), tx.clone());
        threads.extend(
            std::thread::Builder::new()
                .name("film pictures".into())
                .spawn(move || pictures(&s2, d, times, &tx2))
                .ok(),
        );
    }
    if let (Some(d), Some(a)) = (adec, opened.audio) {
        let (s2, tb) = (s.clone(), input.time_base(a));
        threads.extend(
            std::thread::Builder::new()
                .name("film sound".into())
                .spawn(move || {
                    let _com = com::init_mta();
                    sound(&s2, d, tb, start)
                })
                .ok(),
        );
    }
    let mut r = Reader {
        s,
        input,
        opened: opened.clone(),
        audio: opened.audio,
        subtitle: opened.subtitle,
        sdec,
        serial: s.serial.load(Relaxed),
        start,
        software: !on_gpu,
        new_video: None,
        new_audio: None,
        pending: None,
        ended: false,
    };
    r.run(&rx);
    s.vq.close();
    s.aq.close();
    s.pictures.close();
    for t in threads {
        let _ = t.join();
    }
}

struct Reader<'a> {
    s: &'a Shared,
    input: Input,
    opened: Arc<Opened>,
    audio: Option<usize>,
    subtitle: Option<usize>,
    sdec: Option<Decoder>,
    serial: u64,
    start: f64,
    software: bool,
    /// Decoders that go to their threads with the next flush.
    new_video: Option<Decoder>,
    new_audio: Option<Decoder>,
    /// A packet that waits for room in its queue.
    pending: Option<(To, Item)>,
    ended: bool,
}

impl Reader<'_> {
    fn keep(&mut self) {
        let keep: Vec<usize> = [self.opened.video, self.audio, self.subtitle]
            .into_iter()
            .flatten()
            .collect();
        self.input.keep_only(&keep);
    }

    fn run(&mut self, rx: &Receiver<Cmd>) {
        self.keep();
        loop {
            // What was asked; of several seeks, the last.
            let waiting = self.ended && self.pending.is_none();
            let mut next = if waiting {
                rx.recv().ok()
            } else {
                rx.try_recv().ok()
            };
            if waiting && next.is_none() {
                return;
            }
            let mut seek: Option<(f64, bool, u64)> = None;
            let mut again = false;
            while let Some(c) = next.take() {
                match c {
                    Cmd::Quit => return,
                    Cmd::Seek(at, exact, n) => seek = Some((at, exact, n)),
                    Cmd::Audio(a) => again |= self.choose_audio(a),
                    Cmd::Subtitle(t) => again |= self.choose_subtitle(t),
                    Cmd::Software => again |= self.decode_in_memory(),
                }
                next = rx.try_recv().ok();
            }
            if again && seek.is_none() {
                let at = self.s.clock.now();
                seek = Some((at, true, self.s.begin_serial(at, true)));
            }
            if let Some((at, exact, n)) = seek {
                self.seek(at, exact, n);
            }
            if let Some((to, item)) = self.pending.take()
                && !self.deliver(to, item)
            {
                continue;
            }
            if !self.ended && !self.read_one() {
                return;
            }
        }
    }

    fn choose_audio(&mut self, a: Option<usize>) -> bool {
        if a == self.audio {
            return false;
        }
        let d = a.and_then(|i| Decoder::open(&self.input, i, Accel::Software { threads: 1 }).ok());
        if a.is_some() && d.is_none() {
            return false;
        }
        self.audio = a;
        self.s.audible.store(a.is_some(), Relaxed);
        self.new_audio = d;
        self.keep();
        true
    }

    fn choose_subtitle(&mut self, t: Option<usize>) -> bool {
        if t == self.subtitle {
            return false;
        }
        self.sdec =
            t.and_then(|i| Decoder::open(&self.input, i, Accel::Software { threads: 1 }).ok());
        self.subtitle = t.filter(|_| self.sdec.is_some());
        self.keep();
        self.s.forget_subtitles();
        true
    }

    fn decode_in_memory(&mut self) -> bool {
        if self.software {
            return false;
        }
        self.software = true;
        let Some(v) = self.opened.video else {
            return false;
        };
        match Decoder::open(&self.input, v, Accel::Software { threads: 0 }) {
            Ok(d) => {
                self.s.on_gpu.store(false, Relaxed);
                self.new_video = Some(d);
                true
            }
            Err(e) => {
                eprintln!("video decoder: {e}");
                false
            }
        }
    }

    fn seek(&mut self, at: f64, exact: bool, n: u64) {
        let how = if exact { Seek::Before } else { Seek::Nearest };
        if let Err(e) = self.input.seek(at, how) {
            eprintln!("seek: {e}");
        }
        self.serial = n;
        self.pending = None;
        self.ended = false;
        if let Some(d) = &mut self.sdec {
            d.flush();
        }
        self.s.forget_subtitles();
        self.s.buffered.store(at.to_bits(), Relaxed);
        let (v, a) = (self.new_video.take(), self.new_audio.take());
        self.s.vq.put(Item::Flush(n, v));
        self.s.aq.put(Item::Flush(n, a));
        self.s.audio_wake.wake();
    }

    /// Puts a packet in its queue, waiting for room; false when it has to wait for a
    /// command first (it is kept in `pending`).
    fn deliver(&mut self, to: To, item: Item) -> bool {
        let s = self.s;
        let size = item.size();
        let fresh = |i: &Item| i.serial() >= s.serial.load(Relaxed);
        match s.queue(to).push(item, size, fresh) {
            Ok(()) => true,
            Err(i) if fresh(&i) && !s.stop.load(Relaxed) => {
                self.pending = Some((to, i));
                false
            }
            Err(_) => true,
        }
    }

    /// Reads a packet; false when the reader is to end.
    fn read_one(&mut self) -> bool {
        let s = self.s;
        match self.input.read() {
            Ok(Some(p)) => {
                let i = p.stream();
                let tb = self.input.time_base(i);
                if let Some(t) = p.pts() {
                    let at = t as f64 * tb - self.start;
                    if at > s.buffered() {
                        s.buffered.store(at.to_bits(), Relaxed);
                    }
                }
                if Some(i) == self.opened.video {
                    self.deliver(To::Pictures, Item::Packet(p, self.serial));
                } else if Some(i) == self.audio {
                    self.deliver(To::Sound, Item::Packet(p, self.serial));
                } else if Some(i) == self.subtitle
                    && let Some(d) = &mut self.sdec
                {
                    match d.subtitle(&p, tb) {
                        Ok(Some(mut sub)) => {
                            sub.start -= self.start;
                            sub.end = sub.end.map(|e| e - self.start);
                            lock(&s.subtitles).1.push(sub);
                            s.tell(Event::Subtitles);
                        }
                        Ok(None) => {}
                        Err(e) => eprintln!("subtitle: {e}"),
                    }
                }
                true
            }
            Err(_) if s.stop.load(Relaxed) => false,
            r => {
                if let Err(e) = r {
                    // A broken stream: what was read is played.
                    eprintln!("reading: {e}");
                }
                self.ended = true;
                if let Some(d) = self.opened.duration {
                    s.buffered.store(d.to_bits(), Relaxed);
                }
                s.vq.put(Item::End(self.serial));
                s.aq.put(Item::End(self.serial));
                true
            }
        }
    }
}

/// How a stream's times are read.
#[derive(Clone, Copy)]
struct Times {
    tb: f64,
    tb_pair: (i32, i32),
    start: f64,
    /// A picture's time when it doesn't say.
    frame: f64,
    deint: Deinterlace,
}

/// The thread that decodes pictures.
fn pictures(s: &Shared, mut dec: Decoder, t: Times, tx: &Sender<Cmd>) {
    let mut p = Decoding {
        s,
        serial: s.serial.load(Relaxed),
        frame: match Frame::new() {
            Ok(f) => f,
            Err(_) => return,
        },
        filter: None,
        asked: false,
        interlaced: false,
        t,
        tx,
    };
    loop {
        let item = match s.vq.pop() {
            Popped::Item(i) => i,
            Popped::Nudged => continue,
            Popped::Ended => return,
        };
        match item {
            Item::Flush(n, d) => {
                match d {
                    Some(d) => dec = d,
                    None => dec.flush(),
                }
                p.serial = n;
                p.filter = None;
                continue;
            }
            Item::End(n) if n == p.serial => {
                let _ = dec.send(None);
            }
            Item::Packet(packet, n) if n == p.serial => loop {
                match dec.send(Some(&packet)) {
                    Ok(true) => break,
                    // The decoder is full: what it has first.
                    Ok(false) => {
                        if !p.drain(&mut dec) {
                            break;
                        }
                    }
                    Err(e) => {
                        eprintln!("decoding: {e}");
                        break;
                    }
                }
            },
            _ => continue,
        }
        if !p.drain(&mut dec) {
            let serial = p.serial;
            let _ = s.pictures.push(Pic::End(serial), 0, |x| {
                x.serial() >= s.serial.load(Relaxed)
            });
            s.screen.wake();
        }
    }
}

struct Decoding<'a> {
    s: &'a Shared,
    serial: u64,
    frame: Frame,
    filter: Option<VideoFilter>,
    /// The reader was asked to decode in memory.
    asked: bool,
    /// A picture said it is interlaced.
    interlaced: bool,
    t: Times,
    tx: &'a Sender<Cmd>,
}

impl Decoding<'_> {
    /// Takes what the decoder has; false at its end.
    fn drain(&mut self, dec: &mut Decoder) -> bool {
        loop {
            match dec.receive(&mut self.frame) {
                Ok(Got::Frame) => {}
                Ok(Got::More) => return true,
                Ok(Got::End) => return false,
                Err(e) => {
                    eprintln!("decoding: {e}");
                    return true;
                }
            }
            // Once a picture said it is interlaced, all are deinterlaced: those that say
            // nothing in between would come out of order.
            self.interlaced |= self.frame.interlaced();
            let deint = match self.t.deint {
                Deinterlace::On => true,
                Deinterlace::Auto => self.interlaced,
                Deinterlace::Off => false,
            };
            // The card couldn't (FFmpeg decoded in memory, one thread), or the picture is
            // interlaced: decoded in memory with all threads, from here.
            if dec.on_gpu && (!self.frame.on_gpu() || deint) && !self.asked {
                self.asked = true;
                let _ = self.tx.send(Cmd::Software);
                self.s.vq.nudge();
                self.s.aq.nudge();
            }
            let Ok(fresh) = Frame::new() else {
                return false;
            };
            let mut out = std::mem::replace(&mut self.frame, fresh);
            if deint && !out.on_gpu() {
                if self.filter.as_ref().is_none_or(|f| !f.fits(&out)) {
                    let chain = "bwdif=mode=send_field:parity=auto:deint=all";
                    self.filter = VideoFilter::new(&out, self.t.tb_pair, chain)
                        .inspect_err(|e| eprintln!("deinterlacing: {e}"))
                        .ok();
                }
                if let Some(f) = &mut self.filter {
                    let _ = f.push(&mut out);
                    let tb = f.time_base();
                    loop {
                        let Ok(mut g) = Frame::new() else {
                            return false;
                        };
                        if !matches!(f.pull(&mut g), Ok(true)) {
                            break;
                        }
                        if !give(self.s, g, tb, self.t.start, self.t.frame / 2.0, self.serial) {
                            return true;
                        }
                    }
                    continue;
                }
            }
            if !give(
                self.s,
                out,
                self.t.tb,
                self.t.start,
                self.t.frame,
                self.serial,
            ) {
                return true;
            }
        }
    }
}

/// Hands a picture to the screen; false when it was not wanted any more.
fn give(s: &Shared, f: Frame, tb: f64, start: f64, frame_time: f64, serial: u64) -> bool {
    let Some(pts) = f.pts() else { return true };
    let pts = pts as f64 * tb - start;
    let duration = match f.duration() {
        d if d > 0 => d as f64 * tb,
        _ => frame_time,
    };
    let (n, target, exact) = s.target();
    if n == serial && exact && pts + duration * 0.5 < target {
        return true;
    }
    let pic = Pic::Frame(Picture {
        frame: f,
        pts,
        duration,
        serial,
    });
    let r = s
        .pictures
        .push(pic, 1, |p| p.serial() >= s.serial.load(Relaxed));
    s.screen.wake();
    r.is_ok()
}

/// The thread that plays the sound.
fn sound(s: &Shared, dec: Decoder, tb: f64, start: f64) {
    let Ok(frame) = Frame::new() else { return };
    let mut a = Sounding {
        s,
        dec,
        frame,
        tb,
        start,
        out: None,
        resampler: None,
        chain: None,
        ready: VecDeque::new(),
        serial: s.serial.load(Relaxed),
        given_end: None,
        ended: false,
        volume_now: 0.0,
        no_device: false,
        scratch: Vec::new(),
    };
    a.run();
}

struct Sounding<'a> {
    s: &'a Shared,
    dec: Decoder,
    frame: Frame,
    tb: f64,
    start: f64,
    out: Option<Output>,
    resampler: Option<Resampler>,
    chain: Option<(AudioFilter, String)>,
    /// Left, right, ... at the device's rate, ready for it.
    ready: VecDeque<f32>,
    serial: u64,
    /// The film's time at the end of what the device was given.
    given_end: Option<f64>,
    ended: bool,
    volume_now: f32,
    no_device: bool,
    scratch: Vec<f32>,
}

impl Sounding<'_> {
    fn run(&mut self) {
        let s = self.s;
        loop {
            if s.stop.load(Relaxed) {
                return;
            }
            if s.paused.load(Relaxed) {
                if let Some(o) = &mut self.out {
                    let _ = o.pause();
                }
                s.audio_wake.wait(None);
                continue;
            }
            // Read until a fifth of a second is ready.
            while self.ready.len() < (RATE as usize / 5) * 2 && !self.ended {
                let Some(item) = s.aq.try_pop() else { break };
                self.take(item);
            }
            if self.ready.is_empty() {
                let queued = self.out.as_ref().and_then(|o| o.queued().ok()).unwrap_or(0);
                if self.ended && queued > 0 {
                    // The last of it is heard.
                    if let Some(o) = &self.out {
                        o.wait(Duration::from_millis(100));
                    }
                    self.clock();
                    continue;
                }
                if self.ended && !s.audio_done.swap(true, Relaxed) {
                    s.screen.wake();
                }
                // Nothing to play: wait for the reader, or a nudge.
                match s.aq.pop() {
                    Popped::Item(item) => self.take(item),
                    Popped::Nudged => {}
                    Popped::Ended => return,
                }
                continue;
            }
            self.play();
        }
    }

    /// Gives the device what it has room for.
    fn play(&mut self) {
        let s = self.s;
        if self.out.is_none() && !self.no_device {
            match Output::open(RATE) {
                Ok(o) => self.out = Some(o),
                Err(e) => {
                    // No device: the pictures run on the PC's clock.
                    eprintln!("sound device: {e}");
                    self.no_device = true;
                    s.audible.store(false, Relaxed);
                    let now = s.clock.now();
                    s.clock.set(now, !s.paused.load(Relaxed));
                    s.screen.wake();
                }
            }
        }
        let Some(o) = &mut self.out else {
            // Read and let go of.
            self.ready.clear();
            if self.ended {
                s.audio_done.store(true, Relaxed);
                s.screen.wake();
            }
            return;
        };
        let n = o.room().unwrap_or(0).min(self.ready.len() / 2);
        if n > 0 {
            let mut block: Vec<f32> = self.ready.drain(..n * 2).collect();
            let v = if s.muted.load(Relaxed) {
                0.0
            } else {
                s.volume()
            };
            // Quiet numbers sound louder than they are.
            let to = v * v;
            let from = self.volume_now;
            for (i, f) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let g = from + (to - from) * i as f32 / n as f32;
                for x in f.iter_mut() {
                    *x = limit(*x * g);
                }
            }
            self.volume_now = to;
            if o.write(&block).is_err() {
                // The device went away (headphones unplugged): the new default one.
                self.out = None;
                return;
            }
            let speed = s.clock.speed();
            self.given_end = self
                .given_end
                .map(|g| g + n as f64 * speed / f64::from(RATE));
            let _ = o.resume();
        }
        self.clock();
        if let Some(o) = &self.out {
            o.wait(Duration::from_millis(100));
        }
    }

    /// Sets the clock to what is heard now.
    fn clock(&self) {
        let s = self.s;
        let (Some(o), Some(end)) = (&self.out, self.given_end) else {
            return;
        };
        if s.paused.load(Relaxed) {
            return;
        }
        let queued = o.queued().unwrap_or(0);
        let at = end - f64::from(queued) * s.clock.speed() / f64::from(RATE);
        let was = s.clock.running();
        s.clock.set(at, true);
        if !was {
            s.screen.wake();
        }
    }

    fn take(&mut self, item: Item) {
        match item {
            Item::Flush(n, d) => {
                match d {
                    Some(d) => {
                        self.dec = d;
                        self.resampler = None;
                    }
                    None => self.dec.flush(),
                }
                self.serial = n;
                self.ready.clear();
                self.chain = None;
                self.given_end = None;
                self.ended = false;
                if let Some(o) = &mut self.out {
                    let _ = o.pause();
                    let _ = o.forget();
                }
                return;
            }
            Item::End(n) if n == self.serial => {
                let _ = self.dec.send(None);
                self.ended = true;
            }
            Item::Packet(p, n) if n == self.serial => {
                if self.dec.send(Some(&p)).is_err() {
                    return;
                }
            }
            _ => return,
        }
        let wanted = lock(&self.s.sound).chain(self.s.clock.speed());
        while let Ok(Got::Frame) = self.dec.receive(&mut self.frame) {
            self.decoded(&wanted);
            self.frame.clear();
        }
    }

    /// A decoded frame of sound, made ready for the device.
    fn decoded(&mut self, wanted: &str) {
        let Some(pts) = self.frame.pts() else { return };
        let pts = pts as f64 * self.tb - self.start;
        let rate = self.frame.sample_rate().max(1);
        let long = self.frame.samples() as f64 / f64::from(rate);
        let (n, target, exact) = self.s.target();
        let target = if n == self.serial && exact {
            target
        } else {
            f64::MIN
        };
        if pts + long <= target {
            return;
        }
        if self
            .resampler
            .as_ref()
            .is_none_or(|r| !r.fits(&self.frame, RATE))
        {
            self.resampler = Resampler::new(&self.frame, RATE).ok();
        }
        let Some(r) = &mut self.resampler else { return };
        self.scratch.clear();
        if r.run(&self.frame, &mut self.scratch).is_err() {
            return;
        }
        let mut from = pts;
        // What comes before the place sought is not heard.
        if target > pts {
            let skip = (((target - pts) * f64::from(RATE)) as usize * 2).min(self.scratch.len());
            self.scratch.drain(..skip);
            from = target;
        }
        if self.given_end.is_none() {
            self.given_end = Some(from);
        }
        if wanted.is_empty() {
            self.chain = None;
            self.ready.extend(self.scratch.iter().copied());
            return;
        }
        if self.chain.as_ref().is_none_or(|(_, c)| c != wanted) {
            self.chain = AudioFilter::new(wanted, RATE)
                .inspect_err(|e| eprintln!("sound filters: {e}"))
                .ok()
                .map(|f| (f, wanted.to_string()));
        }
        match &mut self.chain {
            Some((f, _)) => {
                let _ = f.push(&self.scratch);
                let mut got = Vec::new();
                let _ = f.pull(&mut got);
                self.ready.extend(got);
            }
            None => self.ready.extend(self.scratch.iter().copied()),
        }
    }
}

/// Keeps loud sound (the volume over 100 %) under 1, softly.
pub fn limit(x: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let a = x.abs();
    if a <= KNEE {
        return x;
    }
    let over = (a - KNEE) / (1.0 - KNEE);
    x.signum() * (KNEE + (1.0 - KNEE) * over.tanh())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limiter_keeps_under_one() {
        assert_eq!(limit(0.5), 0.5);
        assert!(limit(4.0) <= 1.0 && limit(4.0) > 0.95);
        assert!(limit(-4.0) >= -1.0);
        assert!((limit(0.81) - 0.81).abs() < 0.01);
    }

    #[test]
    fn chains_of_filters() {
        let s = Sound::default();
        assert_eq!(s.chain(1.0), "");
        assert_eq!(s.chain(0.25), "atempo=0.5,atempo=0.5000");
        assert_eq!(s.chain(2.0), "atempo=2.0000");
        let s = Sound {
            equalizer: Some([3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -2.0]),
            normalize: true,
        };
        assert_eq!(
            s.chain(1.0),
            "equalizer=f=31:t=o:w=1:g=3.0,equalizer=f=16000:t=o:w=1:g=-2.0,dynaudnorm=f=250:g=15"
        );
    }

    #[test]
    fn a_queue_waits_and_is_cleared() {
        let q: Arc<Queue<u32>> = Arc::new(Queue::new(2, usize::MAX));
        q.push(1, 1, |_| true).unwrap();
        q.push(2, 1, |_| true).unwrap();
        let q2 = q.clone();
        let t = std::thread::spawn(move || q2.push(3, 1, |_| true).is_ok());
        std::thread::sleep(Duration::from_millis(50));
        assert!(matches!(q.pop(), Popped::Item(1)));
        assert!(t.join().unwrap());
        q.clear();
        assert_eq!(q.len(), 0);
        let q3 = q.clone();
        let t = std::thread::spawn(move || matches!(q3.pop(), Popped::Ended));
        std::thread::sleep(Duration::from_millis(50));
        q.close();
        assert!(t.join().unwrap());
    }

    /// The first picture that comes after the last seek.
    fn first_picture(e: &Engine, signal: &Signal) -> Option<f64> {
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            let serial = e.shared.serial.load(Relaxed);
            match e.shared.pictures.try_pop() {
                Some(Pic::Frame(p)) if p.serial == serial => return Some(p.pts),
                Some(_) => continue,
                None => signal.wait(Some(Duration::from_millis(50))),
            }
        }
        None
    }

    /// A film opened without a window, paused (so nothing is heard): its pictures come, a
    /// seek lands where it was asked to, another sound track can be chosen.
    #[test]
    fn plays_a_film_paused_and_seeks() {
        if ffmpeg::api().is_err() {
            eprintln!("skipped: no FFmpeg");
            return;
        }
        let dir = std::env::temp_dir().join(format!("crow-video-engine-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let film = dir.join("e.mkv");
        let t = ffmpeg::TestFilm {
            frames: 75,
            subtitles: vec![(0.5, 1.5, "Hi".into()), (2.2, 2.6, "There".into())],
            ..Default::default()
        };
        ffmpeg::write_test_film(&film, &t).unwrap();
        let signal: Arc<Signal> = Arc::default();
        let wish = Wish {
            start: 0.0,
            audio: None,
            subtitle: Some(Some(2)),
            hardware: false,
            deinterlace: Deinterlace::Auto,
            speed: 1.0,
            volume: 0.0,
            muted: true,
            sound: Sound::default(),
            paused: true,
        };
        let e = Engine::open(
            &film.to_string_lossy(),
            wish,
            None,
            0,
            signal.clone(),
            || None,
        );
        let first = first_picture(&e, &signal).expect("a picture");
        assert!(first.abs() < 0.05, "{first}");
        let o = e.shared.opened().unwrap();
        assert_eq!((o.video, o.audio, o.subtitle), (Some(0), Some(1), Some(2)));
        assert!((o.duration.unwrap() - 3.0).abs() < 0.1);
        for at in [2.2, 0.8, 1.96] {
            e.seek(at, true);
            let p = first_picture(&e, &signal).expect("a picture after the seek");
            assert!((p - at).abs() < 0.041, "{at}: {p}");
        }
        // The subtitles read from there.
        std::thread::sleep(Duration::from_millis(300));
        let (_, subs) = e.shared.take_subtitles();
        assert!(
            subs.iter()
                .any(|s| s.parts == [ffmpeg::SubPart::Text("There".into())])
        );
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_clock_runs_at_its_speed() {
        let c = Clock::default();
        c.set(10.0, false);
        assert_eq!(c.now(), 10.0);
        c.set_speed(2.0);
        c.set(10.0, true);
        std::thread::sleep(Duration::from_millis(100));
        let n = c.now();
        assert!(n > 10.15 && n < 10.4, "{n}");
        c.hold();
        let held = c.now();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(c.now(), held);
    }
}
