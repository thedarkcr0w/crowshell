//! CrowShell Clock: stopwatch, timer and alarms.
//!
//! Space starts and pauses, L takes a lap, R starts over; digits set the timer, Enter starts
//! it. Alarms and the timer ring while Clock is open, also minimized; closing it says so.
//!
//! ```text
//! crowshell-clock [stopwatch|timer|alarm]
//! crowshell-clock --snapshot out.png [page]
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

use std::f32::consts::{PI, TAU};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use crow_render::{
    Align, Backend, Color, Pen, Rect, Renderer, TextStyle, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_theme::window::{BORDER, CARD};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, GREEN, MUTED, TEXT};
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui};
use crow_win32::clock::{self, LocalTime};
use crow_win32::msg::*;
use crow_win32::{console, dpi, record};

const CLASS: &str = "CrowShell.Clock";
const SIZE: (f32, f32) = (420.0, 600.0);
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

const D_GO: usize = 1;
const D_LAP: usize = 2;
const D_RESET: usize = 3;
const D_ADD: usize = 4;
const D_STOP: usize = 5;
const D_SNOOZE: usize = 6;
const D_MORE: usize = 7;

/// Drawing what runs, while it is seen.
const T_TICK: usize = 1;
/// The next thing that rings.
const T_DUE: usize = 2;

const SNOOZE: Duration = Duration::from_secs(5 * 60);
const PRESETS: [u32; 7] = [1, 3, 5, 10, 15, 30, 60];
const DAYS: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Stopwatch,
    Timer,
    Alarm,
}

impl Page {
    const ALL: [(Self, &'static str); 3] = [
        (Self::Stopwatch, "Stopwatch"),
        (Self::Timer, "Timer"),
        (Self::Alarm, "Alarm"),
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Alarm {
    /// Minutes after midnight.
    at: u16,
    /// A bit for each day, from Sunday on; none for once.
    days: u8,
    on: bool,
}

impl Alarm {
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
            0b100_0001 => "At weekends".into(),
            d => {
                // From Monday on.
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
    /// How long the timer is set to, in seconds, and what was typed for it.
    set: u32,
    typed: String,
    /// When the timer rings, or (paused) how long it still has.
    ends: Option<Instant>,
    left: Option<Duration>,
    alarms: Vec<Alarm>,
    open: Option<usize>,
    snooze: Option<Instant>,
    /// When alarms were last looked at.
    looked: Instant,
    ringing: Option<String>,
    asking: bool,
    hidden: bool,
    file: Option<PathBuf>,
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
            set: 300,
            typed: String::new(),
            ends: None,
            left: None,
            alarms: Vec::new(),
            open: None,
            snooze: None,
            looked: Instant::now(),
            ringing: None,
            asking: false,
            hidden: false,
            file,
        })
    }

    fn load(&mut self, s: &str) {
        for line in s.lines() {
            match line.split_once('=') {
                Some(("timer", v)) => self.set = v.parse().unwrap_or(300).clamp(1, 359_999),
                Some(("alarm", v)) => {
                    let n: Vec<u32> = v.split(' ').filter_map(|n| n.parse().ok()).collect();
                    if let [at, days, on] = n[..]
                        && at < 1440
                        && days < 128
                    {
                        self.alarms.push(Alarm {
                            at: at as u16,
                            days: days as u8,
                            on: on == 1,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn to_text(&self) -> String {
        let mut s = format!("timer={}\n", self.set);
        for a in &self.alarms {
            s.push_str(&format!("alarm={} {} {}\n", a.at, a.days, u8::from(a.on)));
        }
        s
    }

    fn save(&self) {
        let Some(p) = &self.file else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = std::fs::write(p, self.to_text()) {
            eprintln!("{}: {e}", p.display());
        }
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
            Page::Timer => self.ends.is_some(),
            Page::Alarm => false,
        };
        if running && !self.hidden {
            let ms = if self.page == Page::Stopwatch {
                31
            } else {
                200
            };
            cx.timer(T_TICK, ms);
        } else {
            cx.stop(T_TICK);
        }
        let now = Instant::now();
        let due = [self.ends, self.snooze]
            .into_iter()
            .flatten()
            .map(|t| t.saturating_duration_since(now))
            .chain(
                self.next_alarm()
                    .map(|(s, _)| Duration::from_secs(s.into())),
            )
            .min();
        match due {
            // Looked at again every ten minutes: the PC may have slept, or its clock moved.
            Some(d) => cx.timer(T_DUE, (d.as_millis() as u32 + 15).min(600_000)),
            None => cx.stop(T_DUE),
        }
        self.looked = now;
    }

    /// Rings what is due.
    fn due(&mut self, cx: &Cx<'_>) {
        let now = Instant::now();
        if self.ends.is_some_and(|t| t <= now) {
            self.ends = None;
            self.ring(cx, "Time is up".into());
        }
        if self.snooze.is_some_and(|t| t <= now) {
            self.snooze = None;
            self.ring(cx, "Time to get up".into());
        }
        // Alarms whose minute came since they were last looked at.
        let since = now.duration_since(self.looked).as_secs() as u32 + 2;
        let t = clock::now();
        let day = clock::weekday(t.year(), t.month(), t.day());
        let s = seconds(&t);
        for i in 0..self.alarms.len() {
            let a = self.alarms[i];
            let at = u32::from(a.at) * 60;
            let today = a.days == 0 || a.days >> day & 1 == 1;
            if a.on && today && s >= at && s - at < since.min(600) {
                if a.days == 0 {
                    self.alarms[i].on = false;
                }
                let text = hhmm(a.at);
                self.ring(cx, text);
                self.save();
            }
        }
        self.arm(cx);
    }

    fn ring(&mut self, cx: &Cx<'_>, text: String) {
        self.ringing = Some(text);
        if let Some(w) = cx.win {
            let media = Path::new(r"C:\Windows\Media");
            record::play(&media.join("Alarm01.wav"), true);
            // Seen again, but the keyboard stays where it is.
            w.set_visible(true);
        }
    }

    fn stop_ringing(&mut self) {
        if self.ringing.take().is_some() {
            record::quiet();
        }
    }

    /// Something rings if Clock stays open.
    fn waiting(&self) -> bool {
        self.ends.is_some() || self.snooze.is_some() || self.alarms.iter().any(|a| a.on)
    }

    fn timer_left(&self) -> Duration {
        match (self.ends, self.left) {
            (Some(t), _) => t.saturating_duration_since(Instant::now()),
            (_, Some(d)) => d,
            _ => Duration::from_secs(self.set.into()),
        }
    }

    fn go(&mut self) {
        match self.page {
            Page::Stopwatch => self.watch.toggle(),
            Page::Timer => {
                if let Some(t) = self.ends.take() {
                    self.left = Some(t.saturating_duration_since(Instant::now()));
                } else {
                    let d = self.left.take();
                    let d = d.unwrap_or(Duration::from_secs(self.set.into()));
                    if !d.is_zero() {
                        self.ends = Some(Instant::now() + d);
                    }
                    self.typed.clear();
                    self.save();
                }
            }
            Page::Alarm => {}
        }
    }

    fn reset(&mut self) {
        match self.page {
            Page::Stopwatch => {
                self.watch = Run::default();
                self.laps.clear();
            }
            Page::Timer => (self.ends, self.left) = (None, None),
            Page::Alarm => {}
        }
    }

    fn lap(&mut self) {
        if self.page == Page::Stopwatch && self.watch.since.is_some() {
            self.laps.push(self.watch.time());
            self.lap_scroll = 0.0;
        }
    }

    fn act(&mut self, c: usize) {
        match c {
            D_GO => self.go(),
            D_LAP => self.lap(),
            D_RESET => self.reset(),
            D_ADD => {
                let t = clock::now();
                let at = ((t.hour() * 60 + t.minute()) / 5 + 1) * 5 % 1440;
                self.alarms.push(Alarm {
                    at,
                    days: 0,
                    on: true,
                });
                self.open = Some(self.alarms.len() - 1);
                self.save();
            }
            D_STOP => {
                self.stop_ringing();
                self.left = None;
            }
            D_SNOOZE => {
                self.stop_ringing();
                self.snooze = Some(Instant::now() + SNOOZE);
            }
            D_MORE => {
                let more = Duration::from_secs(60);
                if let Some(t) = &mut self.ends {
                    *t += more;
                } else if let Some(d) = &mut self.left {
                    *d += more;
                }
            }
            _ => {}
        }
    }

    /// The timer's time as it is typed: 130 is a minute and a half.
    fn type_time(&mut self, c: char) {
        if self.ends.is_some() {
            return;
        }
        self.left = None;
        if c == '\u{8}' {
            self.typed.pop();
        } else {
            if self.typed.len() >= 6 {
                self.typed.remove(0);
            }
            self.typed.push(c);
        }
        let n: u32 = self.typed.parse().unwrap_or(0);
        self.set = (n / 10_000 * 3600 + n / 100 % 100 * 60 + n % 100).min(359_999);
    }

    /// The wheel over hours, minutes or seconds.
    fn turn(&mut self, part: usize, by: i32) {
        if self.page == Page::Timer && self.ends.is_none() {
            self.left = None;
            self.typed.clear();
            let step = [3600, 60, 1][part % 3] * by;
            self.set = (self.set as i32 + step).clamp(0, 359_999) as u32;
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
        let left = self.timer_left();
        // A second is over when it is over.
        let s = left.as_secs_f32().ceil() as u32;
        let (cx, cy) = (area.x + area.w / 2.0, area.y + 168.0);
        let radius = 142.0;
        let white = |a| Color::rgba(255, 255, 255, a);
        ui.c.stroke_ellipse(cx, cy, radius, radius, white(0.08), 9.0);
        let running = self.ends.is_some();
        if running || self.left.is_some() {
            let part = (left.as_secs_f32() / (self.set.max(1) as f32)).clamp(0.0, 1.0);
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
        let text = if s >= 3600 {
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        } else {
            format!("{:02}:{:02}", s / 60, s % 60)
        };
        let r = Rect::new(cx - 140.0, cy - 42.0, 280.0, 80.0);
        let style = if s >= 3600 { &self.medium } else { &self.huge };
        ui.text(&text, style, r, TEXT);
        // Hours, minutes, seconds: the wheel turns them.
        for i in 0..3 {
            let p = Rect::new(cx - 90.0 + i as f32 * 60.0, cy - 42.0, 60.0, 80.0);
            ui.hit(p, (PART, i));
        }
        let hint = match (running, self.left) {
            (true, _) => {
                let t = clock::now();
                let end = (seconds(&t) + s) / 60 % 1440;
                format!("Rings at {}", hhmm(end as u16))
            }
            (_, Some(_)) => "Paused".into(),
            _ => "Type a time, or turn the wheel".into(),
        };
        let st = ui.st;
        let r = Rect::new(cx - 130.0, cy + 36.0, 260.0, 24.0);
        ui.text(&hint, &st.small_c, r, MUTED);
        let y = area.y + 340.0;
        if running || self.left.is_some() {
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
        } else {
            self.buttons(ui, area, y, &[("Start", (DO, D_GO), Kind::Primary)]);
            let w = 48.0;
            let all = PRESETS.len() as f32 * (w + 6.0) - 6.0;
            let mut x = cx - all / 2.0;
            for (i, m) in PRESETS.into_iter().enumerate() {
                let r = Rect::new(x, y + 58.0, w, 34.0);
                let on = self.set == m * 60;
                let c = ui.plate(r, 17.0, (PRESET, i), Kind::Toggle(on));
                let label = if m == 60 {
                    "1 h".to_string()
                } else {
                    format!("{m} m")
                };
                ui.text(&label, &st.small_c, r, c);
                x += w + 6.0;
            }
        }
    }

    fn draw_alarms(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let mut y = area.y + 4.0;
        let x = area.x + 16.0;
        let w = area.w - 32.0;
        for (i, a) in self.alarms.iter().enumerate() {
            let open = self.open == Some(i);
            let h = if open { 158.0 } else { 72.0 };
            let r = Rect::new(x, y, w, h);
            ui.c.fill_round_rect(r, 12.0, CARD);
            ui.hit(r, (ALARM, i));
            let color = if a.on { TEXT } else { FAINT };
            let t = Rect::new(r.x + 18.0, r.y + 8.0, 200.0, 38.0);
            ui.text(&hhmm(a.at), &self.large, t, color);
            let t = Rect::new(r.x + 18.0, r.y + 44.0, w - 100.0, 20.0);
            ui.text(&a.days_text(), &st.small, t, MUTED);
            let s = Rect::new(r.right() - 62.0, r.y + 24.0, 44.0, 24.0);
            switch(ui, s, a.on, (SWITCH, i));
            if open {
                for (k, label) in ["hour", "minute"].into_iter().enumerate() {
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
                for k in 0..7 {
                    let d = (k + 1) % 7; // from Monday on
                    let b = Rect::new(r.x + 18.0 + k as f32 * 40.0, r.y + 116.0, 36.0, 30.0);
                    let on = a.days >> d & 1 == 1;
                    let c = ui.plate(b, 15.0, (DAY, d), Kind::Toggle(on));
                    ui.text(DAYS[d], &st.small_c, b, c);
                }
                let b = Rect::new(r.right() - 48.0, r.y + 114.0, 34.0, 34.0);
                ui.icon(b, '\u{E74D}', (GONE, i), Kind::Flat(false));
            }
            y += h + 10.0;
        }
        if self.alarms.is_empty() {
            let r = Rect::new(area.x, area.y + 90.0, area.w, 30.0);
            ui.text("No alarms yet", &self.label, r, MUTED);
            y = area.y + 140.0;
        }
        let b = Rect::new(area.x + area.w / 2.0 - 70.0, y + 6.0, 140.0, 38.0);
        ui.button(b, "New alarm", (DO, D_ADD), Kind::Normal);
        let r = Rect::new(x, area.bottom() - 30.0, w, 24.0);
        let note = match (self.snooze, self.next_alarm()) {
            (Some(_), _) => "Snoozing".to_string(),
            (_, Some((s, _))) => format!(
                "Rings in {}. Clock has to stay open.",
                match s {
                    0..60 => "less than a minute".into(),
                    60..3600 => format!("{} min", s / 60),
                    3600..86_400 => format!("{} h {} min", s / 3600, s / 60 % 60),
                    _ => format!("{} days", s / 86_400),
                }
            ),
            _ => String::new(),
        };
        ui.text(&note, &st.small_c, r, FAINT);
    }

    fn draw_ringing(&self, ui: &mut Ui<'_, '_>) {
        let Some(text) = &self.ringing else { return };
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
        ui.text(text, &self.medium, t, TEXT);
        let y = r.bottom() - 66.0;
        let b = Rect::new(r.x + 24.0, y, 130.0, 42.0);
        ui.button(b, "Stop", (DO, D_STOP), Kind::Primary);
        let b = Rect::new(r.x + 166.0, y, 130.0, 42.0);
        ui.button(b, "In 5 minutes", (DO, D_SNOOZE), Kind::Normal);
    }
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
        }
        self.draw_ringing(ui);
        if self.asking {
            ui.ask(
                "Close Clock?",
                "Alarms and the timer do not ring when Clock is closed.",
                &[
                    ("Cancel", (ASK, 2), Kind::Normal),
                    ("Close", (ASK, 1), Kind::Normal),
                    ("Minimize", (ASK, 0), Kind::Primary),
                ],
            );
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Start => {}
            Ev::Timer(T_TICK) => return true,
            Ev::Timer(T_DUE) => {
                self.due(cx);
                return true;
            }
            Ev::Click((TAB, i)) => self.page = Page::ALL[i].0,
            Ev::Click((DO, c)) => self.act(c),
            Ev::Click((PRESET, i)) => {
                self.set = PRESETS[i] * 60;
                self.typed.clear();
                self.left = None;
            }
            Ev::Click((ALARM, i)) => self.open = (self.open != Some(i)).then_some(i),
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
                self.open = None;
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
                    (0, Some(w)) => w.hwnd().minimize(),
                    (1, _) => {
                        (self.ends, self.snooze) = (None, None);
                        self.asking = true; // asked already
                        cx.close();
                    }
                    _ => {}
                }
            }
            Ev::Wheel { notches, .. } => match cx.hover {
                Some((PART, p)) => {
                    self.turn(p % 10, notches.signum() as i32);
                    self.save();
                }
                _ => self.lap_scroll -= notches * 60.0,
            },
            Ev::Down {
                button: Button::Left,
                ..
            } => return false,
            Ev::Key(vk) => {
                let letter = vk as u8 as char;
                match vk {
                    _ if cx.mods.alt || cx.mods.ctrl => return false,
                    k if k == VK_ESCAPE.0 => {
                        if self.asking {
                            self.asking = false;
                        } else {
                            self.stop_ringing();
                        }
                    }
                    0x20 | 0x0D => {
                        if self.ringing.is_some() {
                            self.act(D_STOP);
                        } else {
                            self.go();
                        }
                    }
                    k if k == VK_BACK.0 && self.page == Page::Timer => self.type_time('\u{8}'),
                    _ if letter == 'L' => self.lap(),
                    _ if letter == 'R' => self.reset(),
                    _ => return false,
                }
            }
            Ev::Char(c) if c.is_ascii_digit() && self.page == Page::Timer => self.type_time(c),
            Ev::Hidden => self.hidden = true,
            Ev::Focus(on) => self.hidden &= !on,
            Ev::Close => {
                self.save();
                if self.waiting() && !self.asking {
                    self.asking = true;
                    return true;
                }
                record::quiet();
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
                c.set = 300;
                c.ends = Some(Instant::now() + Duration::from_secs(201));
            }
            for (at, days, on) in [(390, 0b011_1110, true), (570, 0b100_0001, false)] {
                c.alarms.push(Alarm { at, days, on });
            }
            c.open = Some(0);
            return app::snapshot(&out, SIZE, &r, &mut c, |_| ());
        }
        let file = std::env::var_os("LOCALAPPDATA")
            .map(|d| PathBuf::from(d).join("CrowShell").join("clock"));
        let mut c = Clock::new(&r, page, file)?;
        if let Some(p) = &c.file
            && let Ok(s) = std::fs::read_to_string(p)
        {
            c.load(&s);
        }
        let o = app::Options {
            class: CLASS,
            title: "Clock".into(),
            size: SIZE,
            min: (380.0, 520.0),
            caption: TITLE_H,
            backend: Backend::Software,
        };
        app::run(o, r, c)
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
        let a = |at, days| Alarm { at, days, on: true };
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

    #[test]
    fn typing_a_time() {
        let mut c = new();
        for d in "13005".chars() {
            c.type_time(d);
        }
        assert_eq!(c.set, 3600 + 30 * 60 + 5);
        c.type_time('\u{8}');
        assert_eq!(c.set, 13 * 60);
        c.turn(1, 1);
        assert_eq!(c.set, 14 * 60);
        c.go();
        assert!(c.ends.is_some());
        c.go();
        assert!(c.left.is_some_and(|d| d > Duration::from_secs(839)));
        c.reset();
        assert_eq!(c.timer_left(), Duration::from_secs(840));
    }

    #[test]
    fn comes_back() {
        let mut c = new();
        c.set = 42;
        c.alarms.push(Alarm {
            at: 431,
            days: 3,
            on: false,
        });
        let mut d = new();
        d.load(&c.to_text());
        assert_eq!((d.set, d.alarms), (42, c.alarms));
        d = new();
        d.load("alarm=9999 1 1\nalarm=x\n");
        assert!(d.alarms.is_empty());
    }
}
