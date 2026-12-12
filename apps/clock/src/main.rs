//! CrowShell Clock: stopwatch, timers, alarms, the time elsewhere, and focus sessions.
//!
//! Space starts and pauses, L takes a lap, R starts over, Ctrl+C copies the laps; digits set the timer, Enter starts
//! it, and set the alarm that is open (A and P: in the morning, after noon). Alarms and timers ring though Clock is closed: the dock starts it again in time (what
//! is to come is in `clock-next`, see `due.rs`). Without the dock, closing it asks.
//!
//! ```text
//! crowshell-clock [stopwatch|timer|alarm|world|focus]
//! crowshell-clock --ring          what the dock starts: rings what is due, or ends at once
//! crowshell-clock --snapshot out.png [page] [ring | compare | a city]
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod due;
mod focus;
mod world;

use std::f32::consts::{PI, TAU};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use crow_render::{
    Align, Backend, Color, Pen, Rect, Renderer, TextStyle, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_theme::window::{BORDER, CARD};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, GREEN, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui};
use crow_ui::menu::Entry;
use crow_win32::clock::{self, LocalTime};
use crow_win32::msg::*;
use crow_win32::{Hwnd, console, dpi, record};

use due::{What, unix};
use focus::{Focus, Turn};
use world::World;

const CLASS: &str = "CrowShell.Clock";
const SIZE: (f32, f32) = (520.0, 620.0);
const TITLE_H: f32 = 46.0;

const TAB: u16 = 1;
const DO: u16 = 2;
const PRESET: u16 = 3;
const ALARM: u16 = 4;
const SWITCH: u16 = 5;
const GONE: u16 = 6;
const DAY: u16 = 7;
const PART: u16 = 8;
const ASK: u16 = 9;
const CHIP: u16 = 10;
/// Of the alarm that is open: its name, its sound, and hearing it.
const NAME: Id = (11, 0);
const SOUND: Id = (12, 0);
const HEAR: Id = (13, 0);
const SNOOZE_LENGTH: Id = (14, 0);

const D_GO: usize = 1;
const D_LAP: usize = 2;
const D_RESET: usize = 3;
const D_ADD: usize = 4;
const D_STOP: usize = 5;
const D_SNOOZE: usize = 6;
const D_MORE: usize = 7;
const D_NEW: usize = 8;
const D_COPY: usize = 9;

/// Drawing what runs, while it is seen.
const T_TICK: usize = 1;
/// The next thing that rings.
const T_DUE: usize = 2;
/// Something is due right at the start.
const T_START: usize = 3;

/// How long an alarm can snooze, in minutes, as Windows' Alarms & Clock offers it; none is
/// none at all. Five unless chosen.
const SNOOZES: [u8; 7] = [0, 5, 10, 15, 20, 30, 60];
const SNOOZE: u8 = 5;
/// The menu of [`SNOOZES`], past the sounds'.
const PICK_SNOOZE: usize = 100;
/// An alarm, open to be changed.
const OPEN_H: f32 = 246.0;
const PRESETS: [u32; 7] = [1, 3, 5, 10, 15, 30, 60];
/// So many timers at once.
const TIMERS: usize = 10;
/// What came while nobody could ring still rings this many seconds later.
const LATE: u64 = 30 * 60;
const DAYS: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Stopwatch,
    Timer,
    Alarm,
    World,
    Focus,
}

impl Page {
    const ALL: [(Self, &'static str); 5] = [
        (Self::Stopwatch, "Stopwatch"),
        (Self::Timer, "Timer"),
        (Self::Alarm, "Alarm"),
        (Self::World, "World"),
        (Self::Focus, "Focus"),
    ];

    fn by_name(s: &str) -> Option<Self> {
        let find = |p: &&(Self, &str)| p.1.eq_ignore_ascii_case(s);
        Some(Self::ALL.iter().find(find)?.0)
    }
}

/// Time that can be paused.
#[derive(Clone, Copy, Default, Debug)]
struct Run {
    before: Duration,
    since: Option<Instant>,
}

impl Run {
    fn time(&self) -> Duration {
        self.before + self.since.map(|t| t.elapsed()).unwrap_or_default()
    }

    fn toggle(&mut self) {
        match self.since.take() {
            Some(t) => self.before += t.elapsed(),
            None => self.since = Some(Instant::now()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Timer {
    /// How long it is set to, in seconds.
    set: u32,
    /// When it rings, or (paused) how long it still has.
    ends: Option<Instant>,
    left: Option<Duration>,
}

impl Timer {
    fn new(set: u32) -> Self {
        Self {
            set,
            ends: None,
            left: None,
        }
    }

    fn idle(&self) -> bool {
        self.ends.is_none() && self.left.is_none()
    }

    fn time(&self) -> Duration {
        match (self.ends, self.left) {
            (Some(t), _) => t.saturating_duration_since(Instant::now()),
            (_, Some(d)) => d,
            _ => Duration::from_secs(self.set.into()),
        }
    }

    fn toggle(&mut self) {
        if let Some(t) = self.ends.take() {
            self.left = Some(t.saturating_duration_since(Instant::now()));
        } else {
            let d = self.left.take();
            let d = d.unwrap_or(Duration::from_secs(self.set.into()));
            if !d.is_zero() {
                self.ends = Some(Instant::now() + d);
            }
        }
    }
}

/// Seconds, as a clock shows them.
fn digits(s: u32) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Alarm {
    /// Minutes after midnight.
    at: u16,
    /// A bit for each day, from Sunday on; none for once.
    days: u8,
    on: bool,
    /// Which of [`sounds`].
    sound: usize,
    name: String,
    /// Minutes it snoozes for, one of [`SNOOZES`].
    snooze: u8,
}

impl Default for Alarm {
    fn default() -> Self {
        Self {
            at: 0,
            days: 0,
            on: false,
            sound: 0,
            name: String::new(),
            snooze: SNOOZE,
        }
    }
}

/// "10 minutes", or that it does not snooze.
fn snooze_text(minutes: u8) -> String {
    match minutes {
        0 => "Doesn't snooze".into(),
        m => format!("{m} minutes"),
    }
}

/// What Windows' own alarms sound like, its files and what they are called.
fn sounds() -> impl Iterator<Item = (String, String)> {
    let some = |file: &'static str, name: &'static str| {
        (1..=10).map(move |n| (format!("{file}{n:02}.wav"), format!("{name} {n}")))
    };
    some("Alarm", "Alarm").chain(some("Ring", "Ring"))
}

/// Plays one of [`sounds`], over and over with `again`.
fn play_sound(sound: usize, again: bool) {
    let media = Path::new(r"C:\Windows\Media");
    let file = sounds().nth(sound).map(|s| s.0).unwrap_or_default();
    if file.is_empty() || !record::play(&media.join(file), again) {
        record::play(&media.join("Alarm01.wav"), again);
    }
}

/// What is said while something rings, the sound, and how long it can snooze.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
struct Ring {
    text: String,
    /// Below it, smaller.
    below: String,
    sound: usize,
    /// Minutes; none: it can't.
    snooze: u8,
}

impl Ring {
    fn says(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            snooze: SNOOZE,
            ..Self::default()
        }
    }
}

impl Alarm {
    /// "420 62 1", then the sound, how long it snoozes ("z10", where not five minutes) and
    /// the name, where it has any of its own.
    fn parse(v: &str) -> Option<Self> {
        let mut it = v.splitn(5, ' ');
        let mut number = || it.next()?.trim().parse::<u32>().ok();
        let (at, days, on) = (number()?, number()?, number()?);
        let sound = number().unwrap_or(0) as usize;
        let mut name = it.next().unwrap_or_default().trim();
        let mut snooze = SNOOZE;
        let (first, rest) = name.split_once(' ').unwrap_or((name, ""));
        if let Some(m) = first.strip_prefix('z').and_then(|m| m.parse::<u8>().ok()) {
            snooze = if SNOOZES.contains(&m) { m } else { SNOOZE };
            name = rest.trim();
        }
        (at < 1440 && days < 128).then(|| Self {
            at: at as u16,
            days: days as u8,
            on: on == 1,
            sound: if sound < sounds().count() { sound } else { 0 },
            name: name.into(),
            snooze,
        })
    }

    fn to_text(&self) -> String {
        let mut s = format!("{} {} {}", self.at, self.days, u8::from(self.on));
        let name = self.name.replace(char::is_control, " ");
        let name = name.trim();
        // A name that looks like it is said too, so that it is not taken for it.
        let looks = name
            .strip_prefix('z')
            .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()));
        let snooze = (self.snooze != SNOOZE || looks).then(|| format!(" z{}", self.snooze));
        if self.sound != 0 || !name.is_empty() || snooze.is_some() {
            s.push_str(&format!(" {}{}", self.sound, snooze.unwrap_or_default()));
            if !name.is_empty() {
                s.push_str(&format!(" {name}"));
            }
        }
        s
    }

    fn ring(&self) -> Ring {
        let time = hhmm(self.at);
        match self.name.trim() {
            "" => Ring {
                sound: self.sound,
                snooze: self.snooze,
                ..Ring::says(time)
            },
            name => Ring {
                text: name.into(),
                below: time,
                sound: self.sound,
                snooze: self.snooze,
            },
        }
    }

    /// Seconds until it rings, from a weekday (0 is Sunday) and a time of day.
    fn until(&self, weekday: u32, now: u32) -> Option<u32> {
        if !self.on {
            return None;
        }
        (0..8)
            .map(|k| (k, (weekday + k) % 7))
            .filter(|(_, d)| self.days == 0 || self.days >> d & 1 == 1)
            .map(|(k, _)| k as i64 * 86_400 + i64::from(self.at) * 60 - i64::from(now))
            .find(|s| *s > 0)
            .map(|s| s as u32)
    }

    fn days_text(&self) -> String {
        match self.days {
            0 => "Once".into(),
            0b111_1111 => "Every day".into(),
            0b011_1110 => "On weekdays".into(),
            0b100_0001 => "On weekends".into(),
            d => {
                // From Monday on: the weekend is at its end.
                let v: Vec<&str> = (1..8)
                    .map(|i| i % 7)
                    .filter(|i| d >> i & 1 == 1)
                    .map(|i| DAYS[i])
                    .collect();
                v.join(", ")
            }
        }
    }
}

fn hhmm(minutes: u16) -> String {
    let t = clock::at(2026, 1, 1, minutes / 60, minutes % 60);
    String::from_utf16_lossy(&t.time_short())
}

fn seconds(now: &LocalTime) -> u32 {
    u32::from(now.hour()) * 3600 + u32::from(now.minute()) * 60 + u32::from(now.second())
}

struct Clock {
    page: Page,
    huge: TextStyle,
    large: TextStyle,
    medium: TextStyle,
    label: TextStyle,
    watch: Run,
    laps: Vec<Duration>,
    lap_scroll: f32,
    /// One at least; which is shown, and what was typed for it.
    timers: Vec<Timer>,
    cur: usize,
    typed: String,
    world: World,
    focus: Focus,
    /// What was due when Clock was started, and what rang while nobody heard.
    start: Option<Ring>,
    missed: Option<String>,
    alarms: Vec<Alarm>,
    open: Option<usize>,
    alarm_scroll: f32,
    /// The name of the alarm that is open, and whether it is typed now.
    name: Field,
    naming: bool,
    /// A sound is played to hear what it is like.
    heard: bool,
    snooze: Option<Instant>,
    /// What rang last, for when it rings again.
    rang: Ring,
    /// Up to when alarms that came have rung, in seconds since 1970.
    looked: u64,
    ringing: Option<Ring>,
    asking: bool,
    hidden: bool,
    file: Option<PathBuf>,
    /// Its file was read, or there was none: it may be written. (Not when it is there and
    /// could not be read: the alarms in it would be lost.)
    keep: bool,
}

impl Clock {
    fn new(r: &Renderer, page: Page, file: Option<PathBuf>) -> crow_win32::Result<Self> {
        let d = |s, w| r.text_style(FONT_DISPLAY, s, w, Align::Center);
        Ok(Self {
            page,
            huge: d(58.0, WEIGHT_SEMIBOLD)?,
            large: r.text_style(FONT_DISPLAY, 30.0, WEIGHT_SEMIBOLD, Align::Leading)?,
            medium: d(22.0, WEIGHT_SEMIBOLD)?,
            label: r.text_style(FONT, 13.5, WEIGHT_NORMAL, Align::Center)?,
            watch: Run::default(),
            laps: Vec::new(),
            lap_scroll: 0.0,
            timers: vec![Timer::new(300)],
            cur: 0,
            typed: String::new(),
            world: World::default(),
            focus: Focus::default(),
            start: None,
            missed: None,
            alarms: Vec::new(),
            open: None,
            alarm_scroll: 0.0,
            name: Field::default(),
            naming: false,
            heard: false,
            snooze: None,
            rang: Ring::default(),
            looked: unix(),
            ringing: None,
            asking: false,
            hidden: false,
            file,
            keep: true,
        })
    }

    fn timer(&mut self) -> &mut Timer {
        self.cur = self.cur.min(self.timers.len() - 1);
        &mut self.timers[self.cur]
    }

    /// A timer goes, unless it is the only one.
    fn drop_timer(&mut self, i: usize) {
        let t = &mut self.timers[i];
        (t.ends, t.left) = (None, None);
        if self.timers.len() > 1 {
            self.timers.remove(i);
            if self.cur > i {
                self.cur -= 1;
            }
            self.cur = self.cur.min(self.timers.len() - 1);
        }
    }

    fn load(&mut self, s: &str) {
        for line in s.lines() {
            match line.split_once('=') {
                Some(("timer", v)) => {
                    let set = v.parse().unwrap_or(300).clamp(1, 359_999);
                    self.timers[0] = Timer::new(set);
                }
                Some((k @ ("run" | "hold"), v)) => {
                    let n: Vec<u64> = v.split(' ').filter_map(|n| n.parse().ok()).collect();
                    let [set, n] = n[..] else { continue };
                    let mut t = Timer::new(set.clamp(1, 359_999) as u32);
                    match (k, n.checked_sub(unix())) {
                        ("hold", _) => t.left = Some(Duration::from_secs(n.clamp(1, 359_999))),
                        (_, Some(s)) => {
                            let left = Duration::from_secs(s.min(359_999));
                            t.ends = Some(Instant::now() + left);
                        }
                        // It is over: `due.rs` knows.
                        _ => continue,
                    }
                    if self.timers.len() < TIMERS {
                        self.timers.push(t);
                    }
                }
                Some(("place", v)) => self.world.load(v),
                Some(("focus", v)) => self.focus.load(v),
                Some(("alarm", v)) => self.alarms.extend(Alarm::parse(v)),
                _ => {}
            }
        }
        if self.timers.len() > 1 {
            self.timers.remove(0); // the one that only says what was set
        }
    }

    fn to_text(&self) -> String {
        let set = self.timers.get(self.cur).map_or(300, |t| t.set.max(1));
        let mut s = format!("timer={set}\n");
        for t in &self.timers {
            let left = t.time().as_secs_f32().ceil() as u64;
            if t.ends.is_some() {
                s.push_str(&format!("run={} {}\n", t.set, unix() + left));
            } else if t.left.is_some() {
                s.push_str(&format!("hold={} {left}\n", t.set));
            }
        }
        s.push_str(&self.focus.to_text());
        s.push_str(&self.world.to_text());
        for a in &self.alarms {
            s.push_str(&format!("alarm={}\n", a.to_text()));
        }
        s
    }

    /// Reads what was kept: a letter that is damaged costs its line, not the others.
    fn read_kept(&mut self) {
        let Some(p) = self.file.clone() else { return };
        match std::fs::read(&p) {
            Ok(b) => self.load(&String::from_utf8_lossy(&b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                eprintln!("{}: {e}", p.display());
                self.keep = false;
            }
        }
    }

    fn save(&self) {
        let Some(p) = &self.file else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if !self.keep {
            eprintln!("{} could not be read: it stays as it is", p.display());
        } else if let Err(e) = crow_win32::saving::whole_with(p, self.to_text().as_bytes()) {
            eprintln!("{}: {e}", p.display());
        }
        // Not only at the end, which is not told of when the power fails.
        due::write(p, &self.to_come());
    }

    /// All that is still to ring.
    fn to_come(&self) -> Vec<(u64, What)> {
        let (now, at) = (Instant::now(), unix());
        let of = |t: Instant| at + t.saturating_duration_since(now).as_secs_f32().ceil() as u64;
        let mut v: Vec<(u64, What)> = self
            .timers
            .iter()
            .filter_map(|t| Some((of(t.ends?), What::Timer(t.set))))
            .collect();
        v.extend(self.snooze.map(|t| (of(t), What::Snooze)));
        let t = clock::now();
        let day = clock::weekday(t.year(), t.month(), t.day());
        let s = seconds(&t);
        v.extend(self.alarms.iter().filter_map(|a| {
            let until = a.until(day, s)?;
            let when = clock::at_minute(at + u64::from(until), a.at.into());
            Some((when, What::Alarm(a.at, a.days)))
        }));
        v
    }

    /// What came while Clock was closed. Whether anything did.
    fn came(&mut self, all: &[(u64, What)]) -> bool {
        for (at, what) in all {
            let ring = match *what {
                What::Alarm(m, days) => {
                    for a in &mut self.alarms {
                        if days == 0 && (a.at, a.days) == (m, 0) {
                            a.on = false;
                        }
                    }
                    self.page = Page::Alarm;
                    let a = self.alarms.iter().find(|a| (a.at, a.days) == (m, days));
                    a.map_or_else(|| Ring::says(hhmm(m)), Alarm::ring)
                }
                What::Timer(_) => {
                    self.page = Page::Timer;
                    Ring::says("Time is up")
                }
                What::Snooze => Ring::says("Time to get up"),
            };
            if unix().saturating_sub(*at) <= LATE {
                self.start = Some(ring);
            } else {
                self.miss(*at);
            }
        }
        if !all.is_empty() {
            self.save();
        }
        !all.is_empty()
    }

    /// Nobody could hear it any more.
    fn miss(&mut self, at: u64) {
        if let Some(t) = clock::from_unix(at) {
            let day = String::from_utf16_lossy(&t.month_day());
            let time = String::from_utf16_lossy(&t.time_short());
            self.missed = Some(format!("It would have rung on {day} at {time}"));
        }
    }

    /// The alarms that came since they were looked at, and when, at a moment which is a
    /// weekday and a time of day; clocks show `shown` (the minute of the day of a moment).
    fn came_since(
        &self,
        now: u64,
        weekday: u32,
        s: u32,
        shown: impl Fn(u64) -> Option<u32>,
    ) -> Vec<(usize, u64)> {
        let last = |a: &Alarm| {
            let on = |d: u32| a.days == 0 || a.days >> (d % 7) & 1 == 1;
            let at = u32::from(a.at) * 60;
            let ago = match at <= s {
                true => on(weekday).then_some(s - at),
                false => on(weekday + 6).then_some(s + 86_400 - at),
            };
            // Counted back in what clocks show, which is an hour off over a night they are
            // put forward or back.
            let t = now.checked_sub(ago?.into())?;
            let t = clock::at_minute_in(t, a.at.into(), &shown);
            // When clocks are put back, the minute they show again rang the first time.
            let again = [1800, 3600, 7200]
                .iter()
                .any(|d| t.checked_sub(*d).and_then(&shown) == Some(a.at.into()));
            Some(t).filter(|t| *t > self.looked && *t <= now && !again)
        };
        let all = self.alarms.iter().enumerate().filter(|(_, a)| a.on);
        all.filter_map(|(i, a)| Some((i, last(a)?))).collect()
    }

    fn came_now(&self) -> Vec<(usize, u64)> {
        let t = clock::now();
        let day = clock::weekday(t.year(), t.month(), t.day());
        self.came_since(unix(), day, seconds(&t), clock::shown_minute)
    }

    /// Rings the alarms that came. They are looked at once: not again when the clock is put
    /// back a little.
    fn due_alarms(&mut self, cx: &Cx<'_>) {
        for (i, at) in self.came_now() {
            let a = &mut self.alarms[i];
            a.on &= a.days != 0;
            let ring = a.ring();
            if unix().saturating_sub(at) <= LATE {
                self.ring(cx, ring);
            } else {
                // The PC slept.
                self.page = Page::Alarm;
                self.miss(at);
            }
            self.save();
        }
        let now = unix();
        if now > self.looked || self.looked - now > 120 {
            self.looked = now;
        }
    }

    /// "Do not disturb" goes with the focus session; it ends by itself, whatever becomes of
    /// Clock.
    fn hush(&self, cx: &Cx<'_>) {
        if cx.win.is_none() {
            return;
        }
        let left = |t: Instant| t.saturating_duration_since(Instant::now()).as_secs();
        let until = self.focus.quiet_until().map_or(0, |t| unix() + left(t) + 1);
        let mut s = crow_config::Settings::load();
        if s.quiet_until != until {
            s.quiet_until = until;
            if let Err(e) = s.save() {
                eprintln!("settings: {e}");
            }
            crow_ui::glass::tell();
        }
    }

    /// Work or rest is over.
    fn focus_turns(&mut self, cx: &Cx<'_>, turn: Option<Turn>) {
        if turn.is_some() && !self.hidden_test(cx) {
            let media = Path::new(r"C:\Windows\Media");
            record::play(&media.join("chimes.wav"), false);
        }
        if turn.is_some() {
            self.page = Page::Focus;
            if let Some(w) = cx.win {
                w.set_visible(true);
            }
        }
        self.hush(cx);
        self.save();
    }

    /// Nothing is heard of a check.
    fn hidden_test(&self, cx: &Cx<'_>) -> bool {
        cx.win.is_none() || std::env::var_os("CROWSHELL_TEST_MONITOR").is_some()
    }

    /// Seconds until the next alarm, and which it is.
    fn next_alarm(&self) -> Option<(u32, usize)> {
        let now = clock::now();
        let day = clock::weekday(now.year(), now.month(), now.day());
        let s = seconds(&now);
        self.alarms
            .iter()
            .enumerate()
            .filter_map(|(i, a)| Some((a.until(day, s)?, i)))
            .min()
    }

    /// Sets the timers for what runs.
    fn arm(&mut self, cx: &Cx<'_>) {
        let running = match self.page {
            Page::Stopwatch => self.watch.since.is_some(),
            Page::Timer => self.timers.iter().any(|t| t.ends.is_some()),
            Page::Focus => self.focus.session.is_some(),
            Page::World => true,
            Page::Alarm => false,
        };
        if running && !self.hidden {
            let ms = match self.page {
                Page::Stopwatch => 31,
                Page::World => clock::now().ms_until_next_minute() + 50,
                _ => 200,
            };
            cx.timer(T_TICK, ms);
        } else {
            cx.stop(T_TICK);
        }
        let now = Instant::now();
        let due = self
            .timers
            .iter()
            .filter_map(|t| t.ends)
            .chain(self.snooze)
            .chain(self.focus.session.map(|s| s.ends))
            .map(|t| t.saturating_duration_since(now))
            .chain(
                self.next_alarm()
                    .map(|(s, _)| Duration::from_secs(s.into())),
            )
            .min();
        match due {
            _ if !self.came_now().is_empty() => cx.timer(T_DUE, 15),
            // Looked at again every ten minutes: the PC may have slept, or its clock moved.
            Some(d) => cx.timer(T_DUE, (d.as_millis().min(600_000) as u32) + 15),
            None => cx.stop(T_DUE),
        }
    }

    /// Rings what is due.
    fn due(&mut self, cx: &Cx<'_>) {
        let now = Instant::now();
        for i in (0..self.timers.len()).rev() {
            let t = self.timers[i];
            if t.ends.is_some_and(|t| t <= now) {
                let text = match self.timers.len() {
                    1 => "Time is up".to_string(),
                    _ => format!("{} are over", digits(t.set)),
                };
                self.drop_timer(i);
                self.ring(cx, Ring::says(text));
                self.save();
            }
        }
        if self.focus.session.is_some_and(|s| s.ends <= now) {
            let turn = self.focus.turn(now);
            self.focus_turns(cx, turn);
        }
        if self.snooze.is_some_and(|t| t <= now) {
            self.snooze = None;
            // What snoozed, again.
            let ring = match self.rang.text.is_empty() {
                true => Ring::says("Time to get up"),
                false => self.rang.clone(),
            };
            self.ring(cx, ring);
        }
        self.due_alarms(cx);
        self.arm(cx);
    }

    fn ring(&mut self, cx: &Cx<'_>, ring: Ring) {
        self.rang = ring.clone();
        self.ringing = Some(ring);
        self.heard = false;
        if let Some(w) = cx.win {
            if !self.hidden_test(cx) {
                play_sound(self.rang.sound, true);
            }
            // Seen again, above the others, but the keyboard stays where it is.
            w.set_visible(true);
            w.raise_topmost();
        }
    }

    fn stop_ringing(&mut self, cx: &Cx<'_>) {
        if self.ringing.take().is_some() {
            record::quiet();
            if let Some(w) = cx.win
                && !w.hwnd().is_minimized()
                && let Some(r) = w.hwnd().rect()
            {
                w.place(r, false);
            }
        }
    }

    /// Opens an alarm, or closes the one that is.
    fn open_alarm(&mut self, i: Option<usize>) {
        self.named();
        self.open = i;
        let name = i.and_then(|i| self.alarms.get(i)).map(|a| a.name.as_str());
        self.name = Field::with(name.unwrap_or_default());
        self.typed.clear();
    }

    /// Its name is not typed any more.
    fn named(&mut self) {
        if std::mem::take(&mut self.naming) {
            self.save();
        }
    }

    /// What was typed is its name.
    fn take_name(&mut self) {
        if let Some(a) = self.open.and_then(|i| self.alarms.get_mut(i)) {
            a.name = self.name.text.clone();
        }
    }

    /// No more of what was played to hear what it is like.
    fn unheard(&mut self) {
        if std::mem::take(&mut self.heard) {
            record::quiet();
        }
    }

    fn sound_menu(&self) -> Vec<Entry> {
        let alarm = self.open.and_then(|i| self.alarms.get(i));
        let now = alarm.map(|a| a.sound);
        let mut v: Vec<Entry> = sounds()
            .enumerate()
            .map(|(id, (_, label))| Entry::Rich {
                id,
                glyph: '\u{E8D6}',
                picture: None,
                label,
                checked: Some(id) == now,
                enabled: true,
            })
            .collect();
        v.insert(10, Entry::Separator);
        v
    }

    /// Something is to ring.
    fn waiting(&self) -> bool {
        self.timers.iter().any(|t| t.ends.is_some())
            || self.snooze.is_some()
            || self.alarms.iter().any(|a| a.on)
    }

    fn go(&mut self) {
        match self.page {
            Page::Stopwatch => self.watch.toggle(),
            Page::Timer => {
                self.timer().toggle();
                self.typed.clear();
                self.save();
            }
            Page::Focus if self.focus.session.is_none() => self.focus.start(Instant::now()),
            _ => {}
        }
    }

    fn reset(&mut self) {
        match self.page {
            Page::Stopwatch => {
                self.watch = Run::default();
                self.laps.clear();
            }
            Page::Timer => {
                self.drop_timer(self.cur);
                self.save();
            }
            _ => {}
        }
    }

    fn lap(&mut self) {
        if self.page == Page::Stopwatch && self.watch.since.is_some() {
            self.laps.push(self.watch.time());
            self.lap_scroll = 0.0;
        }
    }

    fn act(&mut self, c: usize, cx: &Cx<'_>) {
        match c {
            D_GO => self.go(),
            D_LAP => self.lap(),
            D_RESET => self.reset(),
            D_ADD => {
                let t = clock::now();
                let at = ((t.hour() * 60 + t.minute()) / 5 + 1) * 5 % 1440;
                self.alarms.push(Alarm {
                    at,
                    on: true,
                    ..Alarm::default()
                });
                self.open_alarm(Some(self.alarms.len() - 1));
                self.alarm_scroll = f32::MAX;
                self.save();
            }
            D_STOP => {
                self.stop_ringing(cx);
            }
            D_SNOOZE => {
                let minutes = self.ringing.as_ref().map_or(SNOOZE, |r| r.snooze);
                self.stop_ringing(cx);
                if minutes > 0 {
                    let d = Duration::from_secs(u64::from(minutes) * 60);
                    self.snooze = Some(Instant::now() + d);
                }
            }
            D_COPY => {
                if !self.laps.is_empty() {
                    cx.copy(&laps_text(&self.laps));
                }
            }
            D_MORE => {
                let more = Duration::from_secs(60);
                let t = self.timer();
                if let Some(t) = &mut t.ends {
                    *t += more;
                } else if let Some(d) = &mut t.left {
                    *d += more;
                }
                self.save();
            }
            D_NEW if self.timers.len() < TIMERS => {
                let set = self.timer().set;
                self.timers.push(Timer::new(set));
                self.cur = self.timers.len() - 1;
                self.typed.clear();
            }
            _ => {}
        }
    }

    /// The timer's time as it is typed: 130 is a minute and a half.
    fn type_time(&mut self, c: char) {
        if self.timer().ends.is_some() {
            return;
        }
        self.timer().left = None;
        if c == '\u{8}' {
            self.typed.pop();
        } else {
            if self.typed.len() >= 6 {
                self.typed.remove(0);
            }
            self.typed.push(c);
        }
        let n: u32 = self.typed.parse().unwrap_or(0);
        self.timer().set = (n / 10_000 * 3600 + n / 100 % 100 * 60 + n % 100).min(359_999);
    }

    /// The open alarm's time as it is typed: 745 is a quarter to eight, 7 seven o'clock.
    fn type_alarm(&mut self, c: char) -> bool {
        let Some(a) = self.open.and_then(|i| self.alarms.get_mut(i)) else {
            return false;
        };
        match c {
            'a' | 'A' => a.at %= 720,
            'p' | 'P' => a.at = a.at % 720 + 720,
            '\u{8}' => {
                self.typed.pop();
            }
            c if c.is_ascii_digit() => {
                if self.typed.len() >= 4 {
                    self.typed.clear();
                }
                self.typed.push(c);
            }
            _ => return false,
        }
        if let Ok(n) = self.typed.parse::<u16>()
            && (c.is_ascii_digit() || c == '\u{8}')
        {
            let (h, m) = match self.typed.len() {
                1 => (n, 0),
                2 if n < 24 => (n, 0),
                2 => (n / 10, n % 10),
                _ => (n / 100, n % 100),
            };
            a.at = h % 24 * 60 + m.min(59);
        }
        a.on = true;
        self.save();
        true
    }

    /// The wheel over hours, minutes or seconds.
    fn turn(&mut self, part: usize, by: i32) {
        if self.page == Page::Timer {
            if self.timer().ends.is_some() {
                return;
            }
            self.typed.clear();
            let t = self.timer();
            t.left = None;
            let step = [3600, 60, 1][part % 3] * by;
            t.set = (t.set as i32 + step).clamp(0, 359_999) as u32;
        } else if let Some(a) = self.open.and_then(|i| self.alarms.get_mut(i)) {
            let step = [60, 1][part % 2] * by;
            a.at = (i32::from(a.at) + step).rem_euclid(1440) as u16;
            a.on = true;
        }
    }

    // --- Drawing ---

    fn draw_stopwatch(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let t = self.watch.time();
        let s = t.as_secs();
        let main = if s >= 3600 {
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        } else {
            format!("{:02}:{:02}", s / 60, s % 60)
        };
        let y = area.y + 30.0;
        let r = Rect::new(area.x, y, area.w, 80.0);
        ui.text(&main, &self.huge, r, TEXT);
        let r = Rect::new(area.x, y + 76.0, area.w, 34.0);
        let part = format!(".{:02}", t.subsec_millis() / 10);
        ui.text(&part, &self.medium, r, MUTED);
        let y = y + 128.0;
        let running = self.watch.since.is_some();
        let some = t > Duration::ZERO;
        self.buttons(
            ui,
            area,
            y,
            &[
                (
                    if running {
                        "Pause"
                    } else if some {
                        "Go on"
                    } else {
                        "Start"
                    },
                    (DO, D_GO),
                    Kind::Primary,
                ),
                if running {
                    ("Lap", (DO, D_LAP), Kind::Normal)
                } else {
                    let kind = if some { Kind::Normal } else { Kind::Off };
                    ("Start over", (DO, D_RESET), kind)
                },
            ],
        );
        if !self.laps.is_empty() {
            // The laps, to paste elsewhere (Ctrl+C).
            let b = Rect::new(area.right() - 64.0, y + 4.0, 34.0, 34.0);
            ui.icon(b, '\u{E8C8}', (DO, D_COPY), Kind::Flat(false));
        }
        let list = Rect::new(area.x, y + 64.0, area.w, area.bottom() - y - 64.0);
        let laps: Vec<Duration> = self
            .laps
            .iter()
            .scan(Duration::ZERO, |last, l| {
                let d = *l - *last;
                *last = *l;
                Some(d)
            })
            .collect();
        let (best, worst) = (laps.iter().min().copied(), laps.iter().max().copied());
        const H: f32 = 32.0;
        let most = (laps.len() as f32 * H - list.h).max(0.0);
        self.lap_scroll = self.lap_scroll.clamp(0.0, most);
        let scroll = self.lap_scroll;
        ui.clip(list, |ui| {
            for (k, (i, d)) in laps.iter().enumerate().rev().enumerate() {
                let y = list.y + k as f32 * H - scroll;
                let r = Rect::new(list.x + 24.0, y, list.w - 48.0, H);
                let color = match Some(*d) {
                    x if laps.len() > 1 && x == best => GREEN,
                    x if laps.len() > 1 && x == worst => AMBER,
                    _ => TEXT,
                };
                ui.text(&format!("Lap {}", i + 1), &st.body, r, MUTED);
                ui.text(&exact(*d), &st.body_c, r, color);
                ui.text(&exact(self.laps[i]), &st.body_r, r, MUTED);
            }
        });
    }

    fn buttons(&self, ui: &mut Ui<'_, '_>, area: Rect, y: f32, list: &[(&str, Id, Kind)]) {
        let w = 130.0;
        let all = list.len() as f32 * (w + 12.0) - 12.0;
        let mut x = area.x + (area.w - all) / 2.0;
        for (label, id, kind) in list {
            ui.button(Rect::new(x, y, w, 42.0), label, *id, *kind);
            x += w + 12.0;
        }
    }

    fn draw_timer(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let t = *self.timer();
        let left = t.time();
        // A second is over when it is over.
        let s = left.as_secs_f32().ceil() as u32;
        let running = t.ends.is_some();
        let part = (!t.idle()).then(|| left.as_secs_f32() / t.set.max(1) as f32);
        let hint = match (running, t.left) {
            (true, _) => {
                let t = clock::now();
                let end = (seconds(&t) + s) / 60 % 1440;
                format!("Rings at {}", hhmm(end as u16))
            }
            (_, Some(_)) => "Paused".into(),
            _ => "Type a time, or turn the wheel".into(),
        };
        self.dial(ui, area, s, part, running, &hint);
        let cx = area.x + area.w / 2.0;
        // Hours, minutes, seconds: the wheel turns them.
        for i in 0..3 {
            let y = area.y + 126.0;
            let p = Rect::new(cx - 90.0 + i as f32 * 60.0, y, 60.0, 80.0);
            ui.hit(p, (PART, i));
        }
        let st = ui.st;
        let y = area.y + 340.0;
        if t.idle() {
            self.buttons(ui, area, y, &[("Start", (DO, D_GO), Kind::Primary)]);
            let w = 48.0;
            let all = PRESETS.len() as f32 * (w + 6.0) - 6.0;
            let mut x = cx - all / 2.0;
            for (i, m) in PRESETS.into_iter().enumerate() {
                let r = Rect::new(x, y + 58.0, w, 34.0);
                let on = t.set == m * 60;
                let c = ui.plate(r, 17.0, (PRESET, i), Kind::Toggle(on));
                let label = if m == 60 {
                    "1 h".to_string()
                } else {
                    format!("{m} m")
                };
                ui.text(&label, &st.small_c, r, c);
                x += w + 6.0;
            }
        } else {
            let go = if running { "Pause" } else { "Go on" };
            self.buttons(
                ui,
                area,
                y,
                &[
                    (go, (DO, D_GO), Kind::Primary),
                    ("Stop", (DO, D_RESET), Kind::Normal),
                ],
            );
            let r = Rect::new(cx - 50.0, y + 54.0, 100.0, 30.0);
            let c = ui.plate(r, 8.0, (DO, D_MORE), Kind::Flat(false));
            ui.text("+ 1 minute", &st.small_c, r, c);
        }
        // The others, and a new one.
        if self.timers.len() == 1 && t.idle() {
            return;
        }
        let room = self.timers.len() < TIMERS;
        let n = self.timers.len() + usize::from(room);
        for i in 0..n {
            let row = (n - i / 5 * 5).min(5) as f32;
            let x = cx - (row * 92.0 - 6.0) / 2.0 + (i % 5) as f32 * 92.0;
            let r = Rect::new(x, y + 112.0 + (i / 5) as f32 * 42.0, 86.0, 36.0);
            let Some(t) = self.timers.get(i) else {
                let c = ui.plate(r, 18.0, (DO, D_NEW), Kind::Flat(false));
                ui.text("+ Timer", &st.small_c, r, c);
                continue;
            };
            let kind = Kind::Toggle(i == self.cur);
            let c = ui.plate(r, 18.0, (CHIP, i), kind);
            let c = if t.ends.is_some() { c } else { MUTED };
            let text = digits(t.time().as_secs_f32().ceil() as u32);
            ui.text(&text, &st.small_c, r, c);
        }
    }

    /// A ring with time in it; which part of it is left, and whether it runs.
    fn dial(
        &self,
        ui: &mut Ui<'_, '_>,
        area: Rect,
        s: u32,
        part: Option<f32>,
        running: bool,
        hint: &str,
    ) {
        let (cx, cy) = (area.x + area.w / 2.0, area.y + 168.0);
        let radius = 142.0;
        let white = |a| Color::rgba(255, 255, 255, a);
        ui.c.stroke_ellipse(cx, cy, radius, radius, white(0.08), 9.0);
        if let Some(part) = part {
            let part = part.clamp(0.0, 1.0);
            let n = (part * 120.0).ceil().max(1.0) as usize;
            let v: Vec<(f32, f32)> = (0..=n)
                .map(|i| {
                    let a = -PI / 2.0 + TAU * part * i as f32 / n as f32;
                    (cx + radius * a.cos(), cy + radius * a.sin())
                })
                .collect();
            let pen = Pen {
                width: 9.0,
                round: true,
                ..Pen::default()
            };
            let color = if running { ACCENT } else { MUTED };
            ui.c.stroke(&v, color, pen);
        }
        let text = digits(s);
        let r = Rect::new(cx - 140.0, cy - 42.0, 280.0, 80.0);
        let style = if s >= 3600 { &self.medium } else { &self.huge };
        ui.text(&text, style, r, TEXT);
        let st = ui.st;
        let r = Rect::new(cx - 130.0, cy + 36.0, 260.0, 24.0);
        ui.text(hint, &st.small_c, r, MUTED);
    }

    fn draw_focus(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        if let Some(s) = self.focus.session {
            let (left, part) = self.focus.left(Instant::now());
            let what = if s.resting { "Rest" } else { "Work" };
            let hint = format!("{what}, {} of {}", s.round, self.focus.rounds);
            let secs = left.as_secs_f32().ceil() as u32;
            self.dial(ui, area, secs, Some(part), !s.resting, &hint);
        } else {
            self.focus.draw_choices(ui, area);
        }
        self.focus.draw(ui, area, area.y + 340.0);
    }

    fn draw_alarms(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let x = area.x + 16.0;
        let w = area.w - 32.0;
        let list = Rect::new(area.x, area.y, area.w, (area.h - 36.0).max(0.0));
        let tall = |i| if self.open == Some(i) { OPEN_H } else { 72.0 };
        let all: f32 = (0..self.alarms.len()).map(|i| tall(i) + 10.0).sum();
        let most = (4.0 + all + 50.0 - list.h).max(0.0);
        self.alarm_scroll = self.alarm_scroll.clamp(0.0, most);
        let mut y = area.y + 4.0 - self.alarm_scroll;
        let Self {
            alarms,
            open: opened,
            name,
            naming,
            large,
            ..
        } = self;
        let mut draw = |ui: &mut Ui<'_, '_>, i: usize, a: &Alarm| {
            let open = *opened == Some(i);
            let h = if open { OPEN_H } else { 72.0 };
            let r = Rect::new(x, y, w, h);
            ui.c.fill_round_rect(r, 12.0, CARD);
            ui.hit(r, (ALARM, i));
            let color = if a.on { TEXT } else { FAINT };
            let t = Rect::new(r.x + 18.0, r.y + 8.0, 200.0, 38.0);
            ui.text(&hhmm(a.at), large, t, color);
            let t = Rect::new(r.x + 18.0, r.y + 44.0, w - 100.0, 20.0);
            let days = a.days_text();
            let about = match a.name.trim() {
                "" => days,
                name => format!("{name}  \u{00B7}  {days}"),
            };
            ui.text(&about, &st.small, t, MUTED);
            let s = Rect::new(r.right() - 62.0, r.y + 24.0, 44.0, 24.0);
            switch(ui, s, a.on, (SWITCH, i));
            if open {
                for (k, label) in ["h", "min"].into_iter().enumerate() {
                    let gx = r.x + 18.0 + k as f32 * 126.0;
                    let b = Rect::new(gx, r.y + 74.0, 118.0, 32.0);
                    ui.c.fill_round_rect(b, 8.0, Color::rgba(0, 0, 0, 0.22));
                    let v = if k == 0 { a.at / 60 } else { a.at % 60 };
                    ui.hit(b, (PART, k));
                    ui.text(&format!("{v:02} {label}"), &st.small_c, b, TEXT);
                    let m = Rect::new(b.x, b.y, 28.0, b.h);
                    let c = ui.plate(m, 8.0, (PART, 10 + k), Kind::Flat(false));
                    ui.glyph('\u{E738}', &st.glyph_small, m, c);
                    let p = Rect::new(b.right() - 28.0, b.y, 28.0, b.h);
                    let c = ui.plate(p, 8.0, (PART, 20 + k), Kind::Flat(false));
                    ui.glyph('\u{E710}', &st.glyph_small, p, c);
                }
                let t = Rect::new(r.x + 284.0, r.y + 74.0, w - 300.0, 32.0);
                ui.text("or type it: 745", &st.small, t, FAINT);
                let first = clock::first_day_of_week() as usize;
                for k in 0..7 {
                    let d = (k + first) % 7;
                    let b = Rect::new(r.x + 18.0 + k as f32 * 40.0, r.y + 116.0, 36.0, 30.0);
                    let on = a.days >> d & 1 == 1;
                    let c = ui.plate(b, 15.0, (DAY, d), Kind::Toggle(on));
                    ui.text(DAYS[d], &st.small_c, b, c);
                }
                let b = Rect::new(r.right() - 48.0, r.y + 114.0, 34.0, 34.0);
                ui.icon(b, '\u{E74D}', (GONE, i), Kind::Flat(false));
                let y = r.y + 156.0;
                let n = Rect::new(r.x + 18.0, y, w - 244.0, 34.0);
                name.draw(ui, n, NAME, *naming, "Name");
                let b = Rect::new(n.right() + 8.0, y, 136.0, 34.0);
                let sound = sounds().nth(a.sound).map(|s| s.1);
                ui.button(b, &sound.unwrap_or_default(), SOUND, Kind::Normal);
                let b = Rect::new(r.right() - 48.0, y, 34.0, 34.0);
                ui.icon(b, '\u{E768}', HEAR, Kind::Flat(false));
                // How long it snoozes.
                let y = y + 44.0;
                let t = Rect::new(r.x + 18.0, y, 80.0, 34.0);
                ui.text("Snooze", &st.small, t, MUTED);
                let b = Rect::new(r.x + 84.0, y, 150.0, 34.0);
                ui.button(b, &snooze_text(a.snooze), SNOOZE_LENGTH, Kind::Normal);
            }
            y += h + 10.0;
        };
        ui.clip(list, |ui| {
            for (i, a) in alarms.iter().enumerate() {
                draw(ui, i, a);
            }
        });
        if self.alarms.is_empty() {
            let r = Rect::new(area.x, area.y + 90.0, area.w, 30.0);
            ui.text("No alarms yet", &self.label, r, MUTED);
            y = area.y + 140.0;
        }
        let b = Rect::new(area.x + area.w / 2.0 - 70.0, y + 6.0, 140.0, 38.0);
        ui.clip(list, |ui| {
            ui.button(b, "New alarm", (DO, D_ADD), Kind::Normal)
        });
        let r = Rect::new(x, area.bottom() - 30.0, w, 24.0);
        let open = if dock_runs() {
            ""
        } else {
            ". Clock has to stay open"
        };
        let note = match (self.snooze, self.next_alarm()) {
            (Some(_), _) => "Snoozing".to_string(),
            (_, Some((s, _))) => format!(
                "Rings in {}{open}",
                match s {
                    0..60 => "less than a minute".into(),
                    60..3600 => format!("{} min", s / 60),
                    3600..86_400 => format!("{} h {} min", s / 3600, s / 60 % 60),
                    86_400..172_800 => "a day".into(),
                    _ => format!("{} days", s / 86_400),
                }
            ),
            _ => String::new(),
        };
        let note = self.missed.clone().unwrap_or(note);
        ui.text(&note, &st.small_c, r, FAINT);
    }

    fn draw_ringing(&self, ui: &mut Ui<'_, '_>) {
        let Some(ring) = &self.ringing else { return };
        let (w, h) = ui.size();
        ui.c.fill_rect(
            Rect::new(0.0, TITLE_H, w, h - TITLE_H),
            Color::rgba(0, 0, 0, 0.55),
        );
        ui.hit(Rect::new(0.0, TITLE_H, w, h - TITLE_H), app::SCRIM);
        let st = ui.st;
        let r = Rect::new((w - 320.0) / 2.0, h / 2.0 - 110.0, 320.0, 210.0);
        ui.c.fill_round_rect(r, 18.0, Color::rgba(40, 40, 46, 1.0));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 17.5, BORDER, 1.0);
        let g = Rect::new(r.x, r.y + 18.0, r.w, 44.0);
        ui.glyph('\u{EA8F}', &st.glyph_big, g, AMBER);
        let t = Rect::new(r.x, r.y + 70.0, r.w, 36.0);
        ui.text(&ring.text, &self.medium, t, TEXT);
        let t = Rect::new(r.x, r.y + 106.0, r.w, 22.0);
        ui.text(&ring.below, &self.label, t, MUTED);
        let y = r.bottom() - 66.0;
        if ring.snooze == 0 {
            let b = Rect::new(r.x + 95.0, y, 130.0, 42.0);
            return ui.button(b, "Stop", (DO, D_STOP), Kind::Primary);
        }
        let b = Rect::new(r.x + 24.0, y, 130.0, 42.0);
        ui.button(b, "Stop", (DO, D_STOP), Kind::Primary);
        let b = Rect::new(r.x + 166.0, y, 130.0, 42.0);
        let later = format!("In {} minutes", ring.snooze);
        ui.button(b, &later, (DO, D_SNOOZE), Kind::Normal);
    }
}

/// The dock is there, to start Clock again when something rings.
fn dock_runs() -> bool {
    Hwnd::find_by_class("CrowShell.Dock").is_some()
}

/// The laps as a table: each lap's time and the time so far, as Windows' stopwatch lists them.
fn laps_text(laps: &[Duration]) -> String {
    let mut s = String::from("Lap\tTime\tTotal\r\n");
    let mut last = Duration::ZERO;
    for (i, l) in laps.iter().enumerate() {
        let lap = l.saturating_sub(last);
        last = *l;
        s.push_str(&format!("{}\t{}\t{}\r\n", i + 1, exact(lap), exact(*l)));
    }
    s
}

/// With hundredths.
fn exact(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}.{:02}", s / 60, s % 60, d.subsec_millis() / 10)
}

fn switch(ui: &mut Ui<'_, '_>, r: Rect, on: bool, id: Id) {
    let bg = if on {
        ACCENT
    } else {
        Color::rgba(255, 255, 255, if ui.hot(id) { 0.2 } else { 0.14 })
    };
    ui.c.fill_round_rect(r, r.h / 2.0, bg);
    let x = if on { r.right() - 12.0 } else { r.x + 12.0 };
    ui.c.fill_ellipse(
        x,
        r.y + r.h / 2.0,
        8.0,
        8.0,
        Color::rgba(255, 255, 255, 0.95),
    );
    ui.hit(r.inset(-6.0, -6.0), id);
}

impl App for Clock {
    fn tabs(&self) -> bool {
        true
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let mut x = 12.0;
        for (i, (p, label)) in Page::ALL.into_iter().enumerate() {
            let on = self.page == p;
            let tw = ui.width(label, &st.strong) + 24.0;
            let r = Rect::new(x, 8.0, tw, 30.0);
            let c = ui.plate(r, 8.0, (TAB, i), Kind::Flat(on));
            let c = if on { c } else { MUTED };
            ui.text(label, &st.strong_c, r, c);
            x += tw + 4.0;
        }
        let area = Rect::new(0.0, TITLE_H + 8.0, w, h - TITLE_H - 16.0);
        match self.page {
            Page::Stopwatch => self.draw_stopwatch(ui, area),
            Page::Timer => self.draw_timer(ui, area),
            Page::Alarm => self.draw_alarms(ui, area),
            Page::World => self.world.draw(ui, area, &self.large),
            Page::Focus => self.draw_focus(ui, area),
        }
        self.draw_ringing(ui);
        if self.asking {
            let why = if self.focus.session.is_some() {
                "The focus session ends when Clock is closed."
            } else {
                "Alarms and timers do not ring when Clock is closed."
            };
            ui.ask(
                "Close Clock?",
                why,
                &[
                    ("Cancel", (ASK, 2), Kind::Normal),
                    ("Close", (ASK, 1), Kind::Normal),
                    ("Minimize", (ASK, 0), Kind::Primary),
                ],
            );
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        if matches!(ev, Ev::Click(_) | Ev::Wheel { .. } | Ev::Key(_)) {
            // Before any of them is changed.
            self.due_alarms(cx);
        }
        if matches!(ev, Ev::Click(id) if id != HEAR) {
            self.unheard();
        }
        if matches!(ev, Ev::Down { id, .. } if id != Some(NAME)) {
            self.named();
        }
        match ev {
            Ev::Posted(m) if matches!(m.id, WM_TIMECHANGE | WM_POWERBROADCAST) => {
                self.due(cx);
                return true;
            }
            Ev::Start => {
                if self.start.is_some() {
                    cx.timer(T_START, 200);
                }
            }
            Ev::Timer(T_START) => {
                cx.stop(T_START);
                if let Some(ring) = self.start.take() {
                    self.ring(cx, ring);
                }
            }
            Ev::Timer(T_TICK) if self.page != Page::World => return true,
            Ev::Timer(T_TICK) => {}
            Ev::Timer(T_DUE) => {
                self.due(cx);
                return true;
            }
            Ev::Click((TAB, i)) => {
                self.page = Page::ALL[i].0;
                self.named();
                self.typed.clear();
            }
            Ev::Click((DO, c)) => self.act(c, cx),
            Ev::Click((PRESET, i)) => {
                self.typed.clear();
                *self.timer() = Timer::new(PRESETS[i] * 60);
            }
            Ev::Click((CHIP, i)) => {
                // One that was not started goes.
                self.cur = i.min(self.timers.len() - 1);
                let chosen = self.timers[self.cur];
                self.timers.retain(|t| !t.idle() || *t == chosen);
                self.cur = self.timers.iter().position(|t| *t == chosen).unwrap_or(0);
                self.typed.clear();
            }
            Ev::Click(focus::GO) => {
                self.focus.start(Instant::now());
                self.hush(cx);
            }
            Ev::Click(focus::STOP) => {
                self.focus.stop(Instant::now());
                self.hush(cx);
                self.save();
            }
            Ev::Click(focus::SKIP) => {
                self.focus.turn(Instant::now());
                self.hush(cx);
                self.save();
            }
            Ev::Click(focus::QUIET) => {
                self.focus.quiet = !self.focus.quiet;
                self.save();
            }
            Ev::Click(id) if self.page == Page::World => {
                if self.world.click(id) {
                    self.save();
                }
            }
            Ev::Click(id) if self.page == Page::Focus => {
                if self.focus.click(id) {
                    self.save();
                }
            }
            Ev::Click((ALARM, i)) => {
                self.open_alarm((self.open != Some(i)).then_some(i));
            }
            Ev::Click(NAME) => self.naming = true,
            Ev::Click(SOUND) => {
                let (x, y) = cx.at;
                cx.menu(self.sound_menu(), (x, y));
            }
            Ev::Click(SNOOZE_LENGTH) => {
                let now = self.open.and_then(|i| self.alarms.get(i)).map(|a| a.snooze);
                let v = SNOOZES
                    .iter()
                    .enumerate()
                    .map(|(i, m)| Entry::Rich {
                        id: PICK_SNOOZE + i,
                        glyph: ' ',
                        picture: None,
                        label: snooze_text(*m),
                        checked: Some(*m) == now,
                        enabled: true,
                    })
                    .collect();
                cx.menu(v, cx.at);
            }
            Ev::Click(HEAR) => {
                let a = self.open.and_then(|i| self.alarms.get(i));
                if let Some(a) = a.filter(|_| self.ringing.is_none())
                    && !self.hidden_test(cx)
                {
                    play_sound(a.sound, false);
                    self.heard = true;
                }
            }
            Ev::Picked(picked) => {
                if let Some(a) = self.open.and_then(|i| self.alarms.get_mut(i)) {
                    match picked.checked_sub(PICK_SNOOZE) {
                        Some(i) => a.snooze = SNOOZES.get(i).copied().unwrap_or(SNOOZE),
                        None => a.sound = picked,
                    }
                }
                self.save();
            }
            Ev::Click((SWITCH, i)) => {
                if let Some(a) = self.alarms.get_mut(i) {
                    a.on = !a.on;
                }
                self.save();
            }
            Ev::Click((GONE, i)) => {
                if i < self.alarms.len() {
                    self.alarms.remove(i);
                }
                self.naming = false;
                self.open_alarm(None);
                self.save();
            }
            Ev::Click((DAY, d)) => {
                if let Some(a) = self.open.and_then(|i| self.alarms.get_mut(i)) {
                    a.days ^= 1 << d;
                }
                self.save();
            }
            Ev::Click((PART, p)) if p >= 10 => {
                self.turn(p % 10, if p >= 20 { 1 } else { -1 });
                self.save();
            }
            Ev::Click((ASK, b)) => {
                self.asking = false;
                match (b, cx.win) {
                    (0, Some(w)) => {
                        w.hwnd().minimize();
                    }
                    (1, _) => {
                        if !dock_runs() {
                            self.timers.iter_mut().for_each(|t| t.ends = None);
                            self.snooze = None;
                        }
                        self.asking = true; // asked already
                        cx.close();
                    }
                    _ => {}
                }
            }
            Ev::Wheel { notches, .. } => match cx.hover {
                Some(world::TRACK) => self.world.shift_by(notches.signum() as i32),
                Some((PART, p)) => {
                    self.turn(p % 10, notches.signum() as i32);
                    self.save();
                }
                Some(id) if self.page == Page::Focus => {
                    if self.focus.wheel(id, notches.signum() as i32) {
                        self.save();
                    }
                }
                _ => {
                    let by = crow_win32::wheel::by(notches, 60.0, cx.size.1 - 300.0);
                    self.lap_scroll -= by;
                    self.alarm_scroll -= by;
                    self.world.scroll -= by;
                }
            },
            Ev::Down {
                x,
                id: Some(world::BOX),
                clicks,
                ..
            } => {
                if let Some(f) = &mut self.world.find {
                    f.press(x, clicks, cx);
                }
            }
            Ev::Down {
                x,
                id: Some(world::TRACK),
                ..
            } => {
                self.world.sliding = true;
                self.world.slide(x);
            }
            Ev::Down {
                x,
                id: Some(NAME),
                clicks,
                ..
            } => {
                self.naming = true;
                self.name.press(x, clicks, cx);
            }
            Ev::Move { x, .. } if self.naming => return self.name.moved(x, cx),
            Ev::Move { x, .. } if self.world.sliding => self.world.slide(x),
            Ev::Move { x, .. } => {
                let f = self.world.find.as_mut();
                return f.is_some_and(|f| f.moved(x, cx));
            }
            Ev::Up { .. } => {
                self.world.sliding = false;
                self.name.release();
                if let Some(f) = &mut self.world.find {
                    f.release();
                }
                return false;
            }
            Ev::Down {
                button: Button::Left,
                ..
            } => return false,
            Ev::Key(vk) => {
                let letter = vk as u8 as char;
                if self.naming && self.page == Page::Alarm && !self.asking {
                    if vk == VK_RETURN.0 || vk == VK_ESCAPE.0 {
                        self.named();
                        return true;
                    }
                    let wanted = self.name.key(vk, cx);
                    self.take_name();
                    return wanted;
                }
                // Comparing: the arrows go an hour (with Shift a quarter), Esc back to now.
                if self.page == Page::World
                    && self.world.compare.is_some()
                    && self.world.find.is_none()
                    && !self.asking
                {
                    let steps = if cx.mods.shift { 1 } else { 4 };
                    let by = match vk {
                        k if k == VK_LEFT.0 => Some(-steps),
                        k if k == VK_RIGHT.0 => Some(steps),
                        k if k == VK_ESCAPE.0 && self.ringing.is_none() => Some(0),
                        _ => None,
                    };
                    match by {
                        Some(0) => self.world.compare = None,
                        Some(by) => self.world.shift_by(by),
                        None => {}
                    }
                    if by.is_some() {
                        return true;
                    }
                }
                if self.page == Page::World && self.world.find.is_some() && !self.asking {
                    let (wanted, changed) = self.world.key(vk, cx);
                    if changed {
                        self.save();
                    }
                    return wanted;
                }
                match vk {
                    // The laps, as a table to paste.
                    0x43 if cx.mods.ctrl && self.page == Page::Stopwatch => {
                        self.act(D_COPY, cx);
                    }
                    _ if cx.mods.alt || cx.mods.ctrl => return false,
                    k if k == VK_ESCAPE.0 => {
                        if self.asking {
                            self.asking = false;
                        } else {
                            self.stop_ringing(cx);
                        }
                    }
                    0x20 | 0x0D => {
                        if self.ringing.is_some() {
                            self.act(D_STOP, cx);
                        } else {
                            self.go();
                            self.hush(cx);
                        }
                    }
                    k if k == VK_BACK.0 && self.page == Page::Timer => self.type_time('\u{8}'),
                    _ if letter == 'L' => self.lap(),
                    _ if letter == 'R' => self.reset(),
                    _ => return false,
                }
            }
            Ev::Char(c) if self.page == Page::World => return self.world.char(c, cx),
            Ev::Char(c) if c.is_ascii_digit() && self.page == Page::Timer => self.type_time(c),
            Ev::Char(c) if self.naming && self.page == Page::Alarm => {
                let wanted = self.name.char(c, cx.win);
                self.take_name();
                return wanted;
            }
            Ev::Char(c) if self.page == Page::Alarm => return self.type_alarm(c),
            Ev::Hidden => self.hidden = true,
            Ev::Focus(on) => self.hidden &= !on,
            Ev::Close => {
                self.save();
                let lost = self.waiting() && !dock_runs() || self.focus.session.is_some();
                if lost && !self.asking {
                    self.asking = true;
                    return true;
                }
                record::quiet();
                return false;
            }
            Ev::End => {
                if self.focus.session.is_some() {
                    self.focus.stop(Instant::now());
                    self.hush(cx);
                }
                self.save();
                if self.file.is_some() {
                    crow_ui::glass::tell(); // the dock looks at it
                }
                return false;
            }
            _ => return false,
        }
        self.arm(cx);
        true
    }
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let ring = args.first().is_some_and(|a| a == "--ring");
    // There is one Clock: two would ring twice.
    if shot.is_none()
        && std::env::var_os("CROWSHELL_TEST_MONITOR").is_none()
        && let Some(open) = Hwnd::find_by_class(CLASS)
    {
        if !ring {
            open.activate();
        }
        return ExitCode::SUCCESS;
    }
    let page = args
        .first()
        .and_then(|a| Page::by_name(a))
        .unwrap_or(Page::Stopwatch);
    let go = || -> crow_win32::Result<()> {
        let r = Renderer::new()?;
        if let Some(out) = shot {
            let mut c = Clock::new(&r, page, None)?;
            c.watch.before = Duration::from_millis(83_470);
            c.laps = [21_120, 40_900, 65_300].map(Duration::from_millis).to_vec();
            if args.get(1).is_some() {
                let soon = |s| Some(Instant::now() + Duration::from_secs(s));
                for (set, left) in [(300, 201), (1500, 1204), (36_000, 9_000)] {
                    let mut t = Timer::new(set);
                    t.ends = soon(left);
                    c.timers.push(t);
                }
                c.timers[0].left = Some(Duration::from_secs(95));
                c.cur = 1;
                c.focus.start(Instant::now() - Duration::from_secs(380));
            }
            for (name, key) in [
                ("New York", "Eastern Standard Time"),
                ("Tokyo", "Tokyo Standard Time"),
                ("Nowhere", "x"),
            ] {
                c.world.add(name, key);
            }
            for (at, days, on) in [(390, 0b011_1110, true), (570, 0b100_0001, false)] {
                c.alarms.push(Alarm {
                    at,
                    days,
                    on,
                    ..Alarm::default()
                });
            }
            if std::env::var_os("CROWSHELL_SNAPSHOT_DEMO").is_some() {
                (c.alarms[0].name, c.alarms[0].sound) = ("Wake up".into(), 13);
                c.alarms[0].snooze = 10;
                c.ringing = (args.len() > 1).then(|| c.alarms[0].ring());
            }
            c.open_alarm(Some(0));
            return app::snapshot(&out, SIZE, &r, &mut c, |d| {
                if page == Page::World && args.get(1).is_some_and(|a| a == "compare") {
                    d.app.world.compare = Some(210);
                } else if page == Page::World && args.len() > 1 {
                    d.click((23, 0));
                    d.type_text(&args[1]);
                }
            });
        }
        let file = std::env::var_os("LOCALAPPDATA")
            .map(|d| PathBuf::from(d).join("CrowShell").join("clock"));
        let mut c = Clock::new(&r, page, file)?;
        c.read_kept();
        let due = c.file.as_deref().map(due::take).unwrap_or_default();
        if !c.came(&due) && ring {
            return Ok(());
        }
        let o = app::Options {
            class: CLASS,
            title: "Clock".into(),
            size: SIZE,
            min: (500.0, 520.0),
            caption: TITLE_H,
            backend: Backend::Software,
        };
        // The dock's: seen, but the keyboard stays where it is.
        if ring {
            app::run_quietly(o, r, c)
        } else {
            app::run(o, r, c)
        }
    };
    match go() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> Clock {
        Clock::new(&Renderer::new().unwrap(), Page::Timer, None).unwrap()
    }

    #[test]
    fn when_alarms_ring() {
        let a = |at, days| Alarm {
            at,
            days,
            on: true,
            ..Alarm::default()
        };
        let noon = 12 * 3600;
        assert_eq!(a(12 * 60 + 1, 0).until(0, noon), Some(60));
        assert_eq!(a(12 * 60, 0).until(0, noon), Some(86_400)); // tomorrow
        assert_eq!(a(13 * 60, 1 << 3).until(1, noon), Some(2 * 86_400 + 3600));
        // Once a week, and its time today is over.
        assert_eq!(a(11 * 60, 1 << 2).until(2, noon), Some(7 * 86_400 - 3600));
        let off = Alarm {
            on: false,
            ..a(5, 0)
        };
        assert_eq!(off.until(0, 0), None);
        assert_eq!(a(0, 0b011_1110).days_text(), "On weekdays");
        assert_eq!(a(0, 0b000_1010).days_text(), "Mo, We");
        assert_eq!(a(0, 0b000_0011).days_text(), "Mo, Su");
    }

    /// The alarms are not lost to a file another program holds when Clock starts (they would
    /// not ring), nor to a damaged letter in it.
    #[test]
    fn alarms_kept_are_not_lost() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("crow-clock-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("clock");
        let with = || Clock::new(&Renderer::new().unwrap(), Page::Alarm, Some(f.clone())).unwrap();
        let mut c = with();
        c.alarms = vec![Alarm {
            at: 420,
            days: 127,
            on: true,
            ..Alarm::default()
        }];
        c.save();
        let mut b = std::fs::read(&f).unwrap();
        b.extend(b"\xC3=\n");
        std::fs::write(&f, &b).unwrap();
        let mut back = with();
        back.read_kept();
        assert_eq!(back.alarms.len(), 1);
        assert_eq!((back.alarms[0].at, back.alarms[0].days), (420, 127));
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&f)
            .unwrap();
        let mut other = with();
        other.read_kept();
        drop(held);
        other.save();
        assert_eq!(std::fs::read(&f).unwrap(), b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn alarms_come_once() {
        let mut c = new();
        let a = |at, days| Alarm {
            at,
            days,
            on: true,
            ..Alarm::default()
        };
        // Clocks that are not known to show anything.
        let none = |_| None;
        // Every day at 7:00, on Mondays at 23:59, once at 6:50.
        c.alarms = vec![a(420, 127), a(1439, 1 << 1), a(410, 0)];
        let seven = 7 * 3600;
        c.looked = 10_000;
        // The second it is for, and a little later, on a Tuesday.
        assert_eq!(c.came_since(10_010, 2, seven, none), [(0, 10_010)]);
        assert_eq!(c.came_since(10_011, 2, seven + 1, none), [(0, 10_010)]);
        assert!(c.came_since(10_011, 2, seven - 1, none).is_empty());
        // It rang; the clock is put back a second.
        c.looked = 10_011;
        assert!(c.came_since(10_011, 2, seven, none).is_empty());
        assert!(c.came_since(10_010, 2, seven - 1, none).is_empty());
        assert!(c.came_since(10_012, 2, seven, none).len() == 1);
        // The PC slept from before midnight on.
        c.looked = 10_000;
        let now = 10_000 + 8 * 3600;
        let slept = [(0, now - 1800), (1, now - 1800 - 25_260), (2, now - 2400)];
        assert_eq!(c.came_since(now, 2, seven + 1800, none), slept);
        c.alarms[0].on = false;
        assert!(c.came_since(now, 4, seven + 1800, none).len() == 1);
    }

    /// The nights the clocks are put forward or back.
    #[test]
    fn alarms_when_the_clocks_change() {
        let mut c = new();
        let a = |at| Alarm {
            at,
            days: 127,
            on: true,
            ..Alarm::default()
        };
        // At 1:00 UTC on a Sunday (its moment 90_000), from 2:00 to 3:00 or from 3:00 to 2:00.
        let change = 86_400 + 3600;
        let utc = |h: u64, m: u64| 86_400 + h * 3600 + m * 60;
        let zone = |forward: bool| {
            move |t: u64| {
                let ahead = if (t >= change) == forward { 7200 } else { 3600 };
                Some(((t + ahead) / 60 % 1440) as u32)
            }
        };
        let shows = |t: u64, ahead: u64| ((t + ahead) % 86_400) as u32;
        let spring = zone(true);
        // At 2:30, which is not shown that night, and at 7:00.
        c.alarms = vec![a(150), a(420)];
        // 3:05: not yet.
        c.looked = utc(0, 55);
        let now = utc(1, 5);
        assert!(c.came_since(now, 0, shows(now, 7200), spring).is_empty());
        // 3:35: half an hour after the jump.
        c.looked = now;
        let now = utc(1, 35);
        assert_eq!(
            c.came_since(now, 0, shows(now, 7200), spring),
            [(0, utc(1, 30))]
        );
        // 7:00 is 7:00.
        c.looked = utc(4, 59);
        let now = utc(5, 0);
        assert_eq!(c.came_since(now, 0, shows(now, 7200), spring), [(1, now)]);
        // In the autumn 2:30 comes twice and rings once.
        let autumn = zone(false);
        c.looked = utc(0, 29);
        let now = utc(0, 30);
        assert_eq!(c.came_since(now, 0, shows(now, 7200), autumn), [(0, now)]);
        c.looked = utc(1, 29);
        let now = utc(1, 30);
        assert!(c.came_since(now, 0, shows(now, 3600), autumn).is_empty());
        // And 7:00 is 7:00.
        c.looked = utc(5, 59);
        let now = utc(6, 0);
        assert_eq!(c.came_since(now, 0, shows(now, 3600), autumn), [(1, now)]);
    }

    #[test]
    fn typing_an_alarm() {
        let mut c = new();
        c.alarms = vec![Alarm {
            at: 0,
            days: 0,
            on: false,
            ..Alarm::default()
        }];
        assert!(!c.type_alarm('7')); // none is open
        c.open = Some(0);
        let mut at = |keys: &str| {
            c.typed.clear();
            for k in keys.chars() {
                c.type_alarm(k);
            }
            hhmm24(c.alarms[0].at)
        };
        assert_eq!(at("7"), "7:00");
        assert_eq!(at("745"), "7:45");
        assert_eq!(at("745p"), "19:45");
        assert_eq!(at("1230a"), "0:30");
        assert_eq!(at("0630"), "6:30");
        assert_eq!(at("23"), "23:00");
        assert_eq!(at("27"), "2:07");
        assert_eq!(at("745\u{8}"), "7:04");
        assert_eq!(at("9999"), "3:59");
        assert!(c.alarms[0].on);
    }

    fn hhmm24(at: u16) -> String {
        format!("{}:{:02}", at / 60, at % 60)
    }

    #[test]
    fn typing_a_time() {
        let mut c = new();
        for d in "13005".chars() {
            c.type_time(d);
        }
        assert_eq!(c.timer().set, 3600 + 30 * 60 + 5);
        c.type_time('\u{8}');
        assert_eq!(c.timer().set, 13 * 60);
        c.turn(1, 1);
        assert_eq!(c.timer().set, 14 * 60);
        c.go();
        assert!(c.timer().ends.is_some());
        c.go();
        assert!(c.timer().left.is_some_and(|d| d > Duration::from_secs(839)));
        c.reset();
        assert_eq!(c.timer().time(), Duration::from_secs(840));
    }

    #[test]
    fn several_timers() {
        let mut c = new();
        c.timer().toggle();
        let mut t = Timer::new(60);
        t.left = Some(Duration::from_secs(20));
        c.timers.push(t);
        let mut d = new();
        d.load(&c.to_text());
        assert_eq!(d.timers.len(), 2);
        assert!(d.timers[0].ends.is_some() && d.timers[0].time() > Duration::from_secs(298));
        assert_eq!(d.timers[1], t);
        assert_eq!(d.to_come().len(), 1);
        // The shown one goes: the other is shown.
        d.cur = 1;
        d.drop_timer(1);
        assert_eq!((d.timers.len(), d.cur), (1, 0));
        d.drop_timer(0);
        assert!(d.timers.len() == 1 && d.timers[0].idle());
        // One that ended while Clock was closed does not come back.
        let mut e = new();
        e.load("timer=30\nrun=60 1000\n");
        assert_eq!(e.timers, [Timer::new(30)]);
    }

    #[test]
    fn what_came_while_closed() {
        let mut c = new();
        let a = |at, days| Alarm {
            at,
            days,
            on: true,
            ..Alarm::default()
        };
        c.alarms = vec![a(420, 0), a(421, 1)];
        assert!(!c.came(&[]));
        assert!(c.came(&[(unix() - 5, What::Alarm(420, 0))]));
        assert!(c.start.is_some() && c.missed.is_none());
        assert_eq!((c.alarms[0].on, c.alarms[1].on), (false, true));
        c.start = None;
        assert!(c.came(&[(unix() - 5 * 3600, What::Timer(60))]));
        assert!(c.start.is_none() && c.missed.is_some());
    }

    #[test]
    fn comes_back() {
        let mut c = new();
        c.timer().set = 42;
        c.alarms.push(Alarm {
            at: 431,
            days: 3,
            on: false,
            sound: 12,
            name: "Tea, not coffee".into(),
            snooze: 10,
        });
        c.alarms.push(Alarm {
            at: 600,
            on: true,
            name: "z5 is a name".into(),
            ..Alarm::default()
        });
        c.alarms.push(Alarm {
            at: 601,
            snooze: 0,
            ..Alarm::default()
        });
        c.alarms.push(Alarm {
            at: 5,
            on: true,
            ..Alarm::default()
        });
        // As ever, when there is nothing more to say.
        assert!(c.to_text().ends_with("alarm=5 0 1\n"));
        assert!(
            c.to_text()
                .contains("alarm=431 3 0 12 z10 Tea, not coffee\n")
        );
        assert!(c.to_text().contains("alarm=601 0 0 0 z0\n"));
        let mut d = new();
        d.load(&c.to_text());
        assert_eq!((d.timer().set, d.alarms), (42, c.alarms));
        d = new();
        d.load("alarm=9999 1 1\nalarm=x\nalarm=1 2\n");
        assert!(d.alarms.is_empty());
        let odd = Alarm::parse("60 0 1 99 x  ").unwrap();
        assert_eq!((odd.sound, odd.name.as_str(), odd.snooze), (0, "x", SNOOZE));
        let r = odd.ring();
        assert_eq!((r.text.as_str(), r.below), ("x", hhmm(60)));
        // It snoozes as long as it was told; what is not one of the lengths is five minutes.
        assert_eq!(Alarm::parse("60 0 1 3 z20").unwrap().ring().snooze, 20);
        assert_eq!(Alarm::parse("60 0 1 3 z7 Up").unwrap().snooze, SNOOZE);
        assert_eq!(Alarm::parse("60 0 1 3 z7 Up").unwrap().name, "Up");
        assert_eq!(Ring::says("Time is up").snooze, SNOOZE);
    }

    #[test]
    fn laps_to_paste() {
        let laps = [21_120, 40_900, 65_300].map(Duration::from_millis);
        assert_eq!(
            laps_text(&laps),
            "Lap\tTime\tTotal\r\n1\t00:21.12\t00:21.12\r\n2\t00:19.78\t00:40.90\r\n\
             3\t00:24.40\t01:05.30\r\n"
        );
    }
}
