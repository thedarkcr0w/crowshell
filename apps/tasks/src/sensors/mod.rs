//! Sensors: everything this PC says about itself, as a table grouped by device with the value
//! now, the lowest, highest and average since the page opened, and a minute of history.
//!
//! Two worker threads read, so the window never waits for hardware: `fast` at every tick
//! (counters, GPU, shared sensors of other programs), `slow` for what takes long or rarely
//! changes (drive health, WMI, what is plugged in). They live only while a page shows sensors;
//! ticks come from the window's own sampling timer, so nothing is read while it is minimized.
//!
//! A sensor that cannot be read says so and why ([`Value::Missing`]): never a zero.

mod fast;
mod hooks;
pub mod latency;
mod latency_page;
mod page;
mod slow;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_win32::Win;

use crate::sampler::HISTORY;

pub use page::Styles;

/// Posted to the window when a worker has new readings.
pub const READY: u32 = crow_win32::msg::WM_APP + 61;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Celsius,
    Percent,
    Mhz,
    Watt,
    Volt,
    Rpm,
    Bytes,
    /// Decimal terabytes, as drives are sold.
    Terabytes,
    BytesPerSec,
    BitsPerSec,
    PerSec,
    Ms,
    Hours,
    Count,
    /// A unit another program gave that is none of these.
    Plain,
}

impl Unit {
    pub fn symbol(self) -> &'static str {
        match self {
            Unit::Celsius => "°C",
            Unit::Percent => "%",
            Unit::Mhz => "MHz",
            Unit::Watt => "W",
            Unit::Volt => "V",
            Unit::Rpm => "RPM",
            Unit::Bytes => "B",
            Unit::Terabytes => "TB",
            Unit::BytesPerSec => "B/s",
            Unit::BitsPerSec => "bit/s",
            Unit::PerSec => "/s",
            Unit::Ms => "ms",
            Unit::Hours => "h",
            Unit::Count | Unit::Plain => "",
        }
    }

    /// The unit another program names.
    fn named(s: &str) -> Unit {
        match s.trim() {
            "°C" | "C" => Unit::Celsius,
            "%" => Unit::Percent,
            "MHz" => Unit::Mhz,
            "W" => Unit::Watt,
            "V" => Unit::Volt,
            "RPM" => Unit::Rpm,
            "ms" => Unit::Ms,
            _ => Unit::Plain,
        }
    }

    pub fn format(self, v: f64) -> String {
        let dp = |v: f64| if v.fract().abs() < 0.05 { 0 } else { 1 };
        let big = |v: f64, names: [&str; 4]| {
            let mut v = v;
            for (i, n) in names.iter().enumerate() {
                if v.abs() < 1000.0 || i == 3 {
                    let dp = if i == 0 || v >= 100.0 {
                        0
                    } else if v >= 10.0 {
                        1
                    } else {
                        2
                    };
                    return format!("{v:.dp$} {n}");
                }
                v /= if names[0] == "bit/s" { 1000.0 } else { 1024.0 };
            }
            String::new()
        };
        let whole = |v: f64| crate::chrome::fmt_int(v.max(0.0).round() as u64);
        match self {
            Unit::Celsius => format!("{v:.0$} °C", dp(v)),
            Unit::Percent => format!("{v:.0$}%", dp(v)),
            Unit::Mhz => format!("{} MHz", whole(v)),
            Unit::Watt => format!("{v:.1} W"),
            Unit::Volt => format!("{v:.3} V"),
            Unit::Rpm => format!("{} RPM", whole(v)),
            Unit::Bytes => big(v / 1_048_576.0, ["MB", "GB", "TB", "PB"]),
            Unit::Terabytes => format!("{v:.2} TB"),
            Unit::BytesPerSec => big(v / 1024.0, ["KB/s", "MB/s", "GB/s", "TB/s"]),
            Unit::BitsPerSec => big(v, ["bit/s", "Kbit/s", "Mbit/s", "Gbit/s"]),
            Unit::PerSec => format!("{} /s", whole(v)),
            Unit::Ms if v < 10.0 => format!("{v:.3} ms"),
            Unit::Ms => format!("{v:.1} ms"),
            Unit::Hours => format!("{} h", whole(v)),
            Unit::Count => whole(v),
            Unit::Plain if v.fract() == 0.0 => format!("{v:.0}"),
            Unit::Plain => format!("{v:.3}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Num(f64, Unit),
    /// Nothing to measure in this interval (the latency of a drive nobody read from).
    Idle(Unit),
    Text(String),
    /// Why there is no value, in words.
    Missing(String),
}

/// One sensor as a worker read it.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub name: String,
    pub value: Value,
    /// Warm from, and hot from (temperatures).
    pub heat: Option<(f32, f32)>,
}

pub fn num(name: impl Into<String>, v: f64, unit: Unit) -> Reading {
    Reading {
        name: name.into(),
        value: Value::Num(v, unit),
        heat: None,
    }
}

/// A number when there is one.
pub fn maybe(name: &str, v: Option<f64>, unit: Unit) -> Option<Reading> {
    v.map(|v| num(name, v, unit))
}

pub fn text(name: impl Into<String>, v: impl Into<String>) -> Reading {
    Reading {
        name: name.into(),
        value: Value::Text(v.into()),
        heat: None,
    }
}

pub fn missing(name: impl Into<String>, why: impl Into<String>) -> Reading {
    Reading {
        name: name.into(),
        value: Value::Missing(why.into()),
        heat: None,
    }
}

pub fn temp(name: impl Into<String>, c: f64, warm: f32, hot: f32) -> Reading {
    Reading {
        name: name.into(),
        value: Value::Num(c, Unit::Celsius),
        heat: Some((warm, hot)),
    }
}

/// Readings of one device. `rank` orders the groups.
#[derive(Clone, Debug)]
pub struct Group {
    pub key: String,
    /// Empty: the other worker names this group.
    pub title: String,
    pub glyph: char,
    pub rank: u32,
    pub readings: Vec<Reading>,
}

impl Group {
    fn new(key: impl Into<String>, title: impl Into<String>, glyph: char, rank: u32) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            glyph,
            rank,
            readings: Vec::new(),
        }
    }

    fn push(&mut self, r: Reading) {
        self.readings.push(r);
    }
}

/// Which devices to read, as bits.
pub mod scope {
    pub const CPU: u32 = 1;
    pub const GPU: u32 = 2;
    pub const MEMORY: u32 = 4;
    pub const DISK: u32 = 8;
    pub const NET: u32 = 16;
    pub const SYSTEM: u32 = 32;
    pub const OTHERS: u32 = 64;
    pub const ALL: u32 = 127;
}

/// Which worker a reading comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source {
    Fast,
    Slow,
}

struct Batch {
    source: Source,
    groups: Vec<Group>,
    cost_ms: f32,
}

/// The two reading threads; they end when this is dropped.
struct Worker {
    ticks: [Sender<()>; 2],
    rx: Receiver<Batch>,
    scope: u32,
}

/// Answers ticks with batches until the window lets go of either end.
fn serve(
    source: Source,
    ticks: Receiver<()>,
    out: Sender<Batch>,
    notify: Option<Win>,
    mut read: impl FnMut() -> Vec<Group>,
) {
    let mut last = std::time::Instant::now();
    while ticks.recv().is_ok() {
        // Rates over no time at all are noise: F5 held down does not read faster.
        if let Some(wait) = fast::SETTLE.checked_sub(last.elapsed()) {
            std::thread::sleep(wait);
        }
        last = std::time::Instant::now();
        while ticks.try_recv().is_ok() {} // one answer for the ticks missed meanwhile
        let start = std::time::Instant::now();
        let groups = read();
        let batch = Batch {
            source,
            groups,
            cost_ms: start.elapsed().as_secs_f32() * 1000.0,
        };
        if out.send(batch).is_err() {
            return;
        }
        if let Some(w) = notify {
            w.post(READY, 0, 0);
        }
    }
}

impl Worker {
    fn start(notify: Option<Win>, scope: u32) -> Self {
        let (out, rx) = channel();
        let (fast_tx, fast_rx) = channel();
        let (slow_tx, slow_rx) = channel();
        let out2 = out.clone();
        let _ = std::thread::Builder::new()
            .name("sensors".into())
            .spawn(move || {
                let mut f = fast::Fast::open(scope);
                serve(Source::Fast, fast_rx, out2, notify, || f.read());
            });
        let _ = std::thread::Builder::new()
            .name("sensors-slow".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta().ok();
                let mut s = slow::Slow::open(scope);
                serve(Source::Slow, slow_rx, out, notify, || s.read());
            });
        Self {
            ticks: [fast_tx, slow_tx],
            rx,
            scope,
        }
    }

    fn tick(&self) {
        for t in &self.ticks {
            let _ = t.send(());
        }
    }
}

/// One line of the table.
pub struct Row {
    pub name: String,
    pub value: Value,
    pub heat: Option<(f32, f32)>,
    source: Source,
    pub min: f64,
    pub max: f64,
    sum: f64,
    n: u32,
    pub history: VecDeque<f32>,
}

impl Row {
    fn new(r: Reading, source: Source) -> Self {
        let mut row = Self {
            name: r.name,
            value: Value::Text(String::new()),
            heat: r.heat,
            source,
            min: 0.0,
            max: 0.0,
            sum: 0.0,
            n: 0,
            history: VecDeque::new(),
        };
        row.set(r.value);
        row
    }

    fn set(&mut self, v: Value) {
        if let Value::Num(x, _) = v
            && x.is_finite()
        {
            (self.min, self.max) = if self.n == 0 {
                (x, x)
            } else {
                (self.min.min(x), self.max.max(x))
            };
            self.sum += x;
            self.n += 1;
            if self.history.len() == HISTORY {
                self.history.pop_front();
            }
            self.history.push_back(x as f32);
        }
        self.value = v;
    }

    pub fn average(&self) -> Option<f64> {
        (self.n > 0).then(|| self.sum / self.n as f64)
    }

    pub fn unit(&self) -> Option<Unit> {
        match self.value {
            Value::Num(_, u) | Value::Idle(u) => Some(u),
            _ => None,
        }
    }

    /// A lifetime count that has not moved: its lowest, highest and average say nothing.
    pub fn settled(&self) -> bool {
        self.min == self.max
            && matches!(
                self.unit(),
                Some(Unit::Hours | Unit::Terabytes | Unit::Count)
            )
    }

    pub fn number(&self) -> Option<f64> {
        match self.value {
            Value::Num(v, _) => Some(v),
            _ => None,
        }
    }

    /// The value as shown.
    pub fn now(&self) -> String {
        match &self.value {
            Value::Num(v, u) => u.format(*v),
            Value::Idle(_) => "idle".into(),
            Value::Text(t) | Value::Missing(t) => t.clone(),
        }
    }

    fn reset(&mut self) {
        (self.n, self.sum) = (0, 0.0);
        self.history.clear();
        if let Value::Num(..) = self.value {
            let v = self.value.clone();
            self.set(v);
        }
    }
}

/// One device's lines.
pub struct Section {
    pub key: String,
    pub title: String,
    pub glyph: char,
    rank: u32,
    pub rows: Vec<Row>,
}

/// A CSV file being written, one line per tick.
struct Log {
    file: std::io::BufWriter<std::fs::File>,
    path: PathBuf,
    columns: Vec<(String, String)>,
    lines: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    Sensors,
    Latency,
}

/// The page's command bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Reset,
    Copy,
    Save,
    Log,
    Run,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Tab(Tab),
    /// A group's header, by its line.
    Group(usize),
    Row(usize),
}

pub struct State {
    worker: Option<Worker>,
    pub sections: Vec<Section>,
    pub collapsed: HashSet<String>,
    pub tab: Tab,
    pub styles: Styles,
    pub latency: latency::State,
    /// The sensor graphed under the table: its group's key and its name.
    selected: Option<(String, String)>,
    log: Option<Log>,
    /// When the lowest and highest values start, as local time.
    since: String,
    fast_ms: f32,
    slow_ms: f32,
}

fn clock() -> String {
    let t = crow_win32::clock::now();
    format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second())
}

/// A file name part that sorts by time: "2026-12-10 02-31-05".
fn stamp() -> String {
    let t = crow_win32::clock::now();
    format!(
        "{}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// Where CSV files go: Documents\CrowShell.
fn folder() -> std::io::Result<PathBuf> {
    let docs = crow_win32::files::known_folder(crow_win32::files::Known::Documents)
        .ok_or_else(|| std::io::Error::other("no Documents folder"))?;
    let dir = PathBuf::from(docs).join("CrowShell");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A field of a CSV line.
fn csv(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// A number for a CSV line: as many digits as mean something, no trailing zeros.
fn csv_num(v: f64) -> String {
    let t = format!("{v:.4}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl State {
    pub fn new(r: &crow_render::Renderer) -> crow_render::Result<Self> {
        Ok(Self {
            worker: None,
            sections: Vec::new(),
            collapsed: ["cpu-load", "usb", "audio"].map(String::from).into(),
            tab: Tab::default(),
            styles: Styles::new(r)?,
            latency: latency::State::default(),
            selected: None,
            log: None,
            since: clock(),
            fast_ms: 0.0,
            slow_ms: 0.0,
        })
    }

    /// Starts reading what `scope` names (0 stops), telling `notify` when something came.
    /// Already reading that: nothing changes.
    pub fn want(&mut self, scope: u32, notify: Option<Win>) {
        match &self.worker {
            _ if scope == 0 => self.worker = None,
            Some(w) if w.scope == scope => {}
            _ => {
                if self.sections.is_empty() {
                    self.since = clock();
                }
                self.worker = Some(Worker::start(notify, scope));
            }
        }
    }

    /// Asks the workers for a reading.
    pub fn tick(&mut self) {
        if let Some(w) = &self.worker {
            w.tick();
        }
    }

    /// Takes what the workers have read; whether it is worth drawing: at every reading of the
    /// fast worker, and when the slow one has something new (or nothing else comes: `paused`).
    pub fn take(&mut self, paused: bool) -> bool {
        let Some(w) = &self.worker else {
            return false;
        };
        let all = w.scope == scope::ALL;
        let got: Vec<Batch> = w.rx.try_iter().collect();
        let count = |s: &[Section]| s.iter().map(|s| s.rows.len()).sum::<usize>();
        let rows = count(&self.sections);
        let mut draw = paused && !got.is_empty();
        for b in got {
            match b.source {
                Source::Fast => self.fast_ms = b.cost_ms,
                Source::Slow => self.slow_ms = b.cost_ms,
            }
            let fast = b.source == Source::Fast;
            draw |= fast;
            self.absorb(b.source, b.groups, all);
            if fast && all {
                self.write_log();
            }
        }
        draw || count(&self.sections) != rows
    }

    /// Reads once and waits for both workers (snapshots have no window to post to).
    pub fn read_now(&mut self) {
        let Some(w) = &self.worker else {
            return;
        };
        let all = w.scope == scope::ALL;
        w.tick();
        let mut got = Vec::new();
        for _ in 0..2 {
            match w.rx.recv_timeout(std::time::Duration::from_secs(8)) {
                Ok(b) => got.push(b),
                Err(_) => break,
            }
        }
        for b in got {
            match b.source {
                Source::Fast => self.fast_ms = b.cost_ms,
                Source::Slow => self.slow_ms = b.cost_ms,
            }
            self.absorb(b.source, b.groups, all);
        }
    }

    /// Merges one worker's readings. With `all`, a device that worker no longer reports goes.
    fn absorb(&mut self, source: Source, groups: Vec<Group>, all: bool) {
        if all {
            let keys: HashSet<&str> = groups.iter().map(|g| g.key.as_str()).collect();
            for s in &mut self.sections {
                if !keys.contains(s.key.as_str()) {
                    s.rows.retain(|r| r.source != source);
                }
            }
        }
        for g in groups {
            let i = match self.sections.iter().position(|s| s.key == g.key) {
                Some(i) => i,
                None => {
                    self.sections.push(Section {
                        key: g.key.clone(),
                        title: String::new(),
                        glyph: g.glyph,
                        rank: g.rank,
                        rows: Vec::new(),
                    });
                    self.sections.len() - 1
                }
            };
            let s = &mut self.sections[i];
            if !g.title.is_empty() {
                s.title = g.title;
            }
            let (mut old, other): (Vec<Row>, Vec<Row>) =
                s.rows.drain(..).partition(|r| r.source == source);
            let mut by_name: HashMap<String, Row> =
                old.drain(..).map(|r| (r.name.clone(), r)).collect();
            let mine: Vec<Row> = g
                .readings
                .into_iter()
                .map(|r| match by_name.remove(&r.name) {
                    Some(mut row) => {
                        row.heat = r.heat;
                        row.set(r.value);
                        row
                    }
                    None => Row::new(r, source),
                })
                .collect();
            // What moves comes before what is.
            s.rows = match source {
                Source::Fast => mine.into_iter().chain(other).collect(),
                Source::Slow => other.into_iter().chain(mine).collect(),
            };
        }
        // Another program shares the sensors CrowShell cannot read: no need to say so.
        let shared = |s: &Section| s.key.starts_with("other:");
        let cpu_temp = |r: &Row| {
            let n = r.name.to_lowercase();
            r.unit() == Some(Unit::Celsius) && ["cpu", "core", "tctl"].iter().any(|w| n.contains(w))
        };
        if self
            .sections
            .iter()
            .any(|s| shared(s) && s.rows.iter().any(cpu_temp))
        {
            self.sections.retain(|s| s.key != "other");
            if let Some(s) = self.sections.iter_mut().find(|s| s.key == "cpu") {
                s.rows.retain(|r| !matches!(r.value, Value::Missing(_)));
            }
        }
        self.sections.retain(|s| !s.rows.is_empty());
        self.sections
            .sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.key.cmp(&b.key)));
    }

    /// A sensor by its group's key and its name.
    pub fn row(&self, key: &str, name: &str) -> Option<&Row> {
        self.sections
            .iter()
            .find(|s| s.key == key)?
            .rows
            .iter()
            .find(|r| r.name == name)
    }

    pub fn section(&self, key: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.key == key)
    }

    pub fn reset(&mut self) {
        self.since = clock();
        for s in &mut self.sections {
            for r in &mut s.rows {
                r.reset();
            }
        }
    }

    /// The table as text, one sensor per line, fields parted by `sep`.
    fn table(&self, sep: char) -> String {
        let field = |s: &str| {
            if sep == ',' {
                csv(s)
            } else {
                s.replace(sep, " ")
            }
        };
        let mut out = [
            "Device", "Sensor", "Now", "Minimum", "Maximum", "Average", "Unit",
        ]
        .join(&sep.to_string());
        out.push('\n');
        for s in &self.sections {
            for r in &s.rows {
                let (now, rest) = match (&r.value, r.unit()) {
                    (Value::Num(v, u), _) => (
                        csv_num(*v),
                        [
                            csv_num(r.min),
                            csv_num(r.max),
                            r.average().map(csv_num).unwrap_or_default(),
                            u.symbol().to_string(),
                        ],
                    ),
                    _ => (r.now(), Default::default()),
                };
                let line: Vec<String> = [&s.title, &r.name, &now]
                    .into_iter()
                    .chain(&rest)
                    .map(|f| field(f))
                    .collect();
                out.push_str(&line.join(&sep.to_string()));
                out.push('\n');
            }
        }
        out
    }

    pub fn copy_text(&self) -> String {
        self.table('\t')
    }

    /// Saves the table as CSV; the file it went to.
    pub fn save(&self) -> std::io::Result<PathBuf> {
        let p = folder()?.join(format!("Sensors {}.csv", stamp()));
        // A byte order mark, so spreadsheets read the text as UTF-8.
        std::fs::write(&p, format!("\u{FEFF}{}", self.table(',')))?;
        Ok(p)
    }

    pub fn logging(&self) -> bool {
        self.log.is_some()
    }

    /// Starts or ends writing every reading to a CSV file. What to tell the user.
    pub fn toggle_log(&mut self) -> std::io::Result<String> {
        if let Some(mut l) = self.log.take() {
            l.file.flush()?;
            return Ok(format!("Wrote {} lines to {}", l.lines, l.path.display()));
        }
        let path = folder()?.join(format!("Sensor log {}.csv", stamp()));
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path)?);
        let mut columns = Vec::new();
        let mut head = String::from("\u{FEFF}Time");
        for s in &self.sections {
            for r in &s.rows {
                if let Some(u) = r.unit() {
                    let unit = match u.symbol() {
                        "" => String::new(),
                        x => format!(" [{x}]"),
                    };
                    head.push(',');
                    head.push_str(&csv(&format!("{}: {}{unit}", s.title, r.name)));
                    columns.push((s.key.clone(), r.name.clone()));
                }
            }
        }
        writeln!(file, "{head}")?;
        let note = format!("Logging {} sensors to {}", columns.len(), path.display());
        self.log = Some(Log {
            file,
            path,
            columns,
            lines: 0,
        });
        Ok(note)
    }

    fn write_log(&mut self) {
        let Some(mut l) = self.log.take() else {
            return;
        };
        let mut line = stamp();
        for (k, n) in &l.columns {
            line.push(',');
            if let Some(v) = self.row(k, n).and_then(Row::number) {
                line.push_str(&csv_num(v));
            }
        }
        // A disk that fills up ends the log; the sensors go on.
        if writeln!(l.file, "{line}").is_ok() && l.file.flush().is_ok() {
            l.lines += 1;
            self.log = Some(l);
        }
    }

    /// "214 sensors · read in 8 ms · minimum and maximum since 02:31:05".
    pub fn summary(&self) -> String {
        let n: usize = self.sections.iter().map(|s| s.rows.len()).sum();
        let mut t = format!(
            "{n} sensors · read in {:.0} ms on a worker · minimum, maximum and average since {}",
            self.fast_ms, self.since
        );
        if let Some(l) = &self.log {
            t.push_str(&format!(" · logging, {} lines", l.lines));
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State::new(&crow_render::Renderer::new().unwrap()).unwrap()
    }

    fn group(key: &str, rank: u32, readings: Vec<Reading>) -> Group {
        Group {
            readings,
            ..Group::new(key, key.to_uppercase(), 'x', rank)
        }
    }

    #[test]
    fn keeps_the_lowest_highest_and_average() {
        let mut s = state();
        for v in [40.0, 60.0, 50.0] {
            s.absorb(
                Source::Fast,
                vec![group("gpu", 2, vec![temp("Temperature", v, 70.0, 85.0)])],
                true,
            );
        }
        let r = s.row("gpu", "Temperature").unwrap();
        assert_eq!((r.min, r.max, r.average()), (40.0, 60.0, Some(50.0)));
        assert_eq!((r.history.len(), r.now().as_str()), (3, "50 °C"));
        s.reset();
        let r = s.row("gpu", "Temperature").unwrap();
        assert_eq!((r.min, r.max), (50.0, 50.0));
    }

    #[test]
    fn two_workers_fill_one_device_and_an_unplugged_one_goes() {
        let mut s = state();
        let fast = |v| group("drive:1", 5, vec![num("Read speed", v, Unit::BytesPerSec)]);
        let mut slow = group("drive:1", 5, vec![text("Model", "X")]);
        slow.title = String::new();
        s.absorb(Source::Fast, vec![fast(1.0)], true);
        s.absorb(Source::Slow, vec![slow.clone()], true);
        s.absorb(Source::Fast, vec![fast(2.0)], true);
        let sec = s.section("drive:1").unwrap();
        assert_eq!(sec.title, "DRIVE:1");
        let names: Vec<&str> = sec.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Read speed", "Model"]);
        s.absorb(Source::Fast, vec![], true);
        s.absorb(Source::Slow, vec![], true);
        assert!(s.sections.is_empty());
    }

    #[test]
    fn a_missing_sensor_is_never_a_zero() {
        let mut s = state();
        s.absorb(
            Source::Fast,
            vec![group(
                "cpu",
                0,
                vec![missing("Temperature", "needs a driver")],
            )],
            true,
        );
        let r = s.row("cpu", "Temperature").unwrap();
        assert_eq!((r.number(), r.average()), (None, None));
        assert_eq!(r.now(), "needs a driver");
        assert!(s.table(',').contains("CPU,Temperature,needs a driver,,,,"));
    }

    #[test]
    fn units_read_well() {
        assert_eq!(Unit::Celsius.format(41.0), "41 °C");
        assert_eq!(Unit::Celsius.format(41.3), "41.3 °C");
        assert_eq!(Unit::Bytes.format(1.5 * 1_073_741_824.0), "1.50 GB");
        assert_eq!(Unit::BytesPerSec.format(0.0), "0 KB/s");
        assert_eq!(Unit::BytesPerSec.format(12.3 * 1_048_576.0), "12.3 MB/s");
        assert_eq!(Unit::BitsPerSec.format(1e9), "1.00 Gbit/s");
        assert_eq!(Unit::Ms.format(0.14361), "0.144 ms");
        assert_eq!(Unit::PerSec.format(33769.8), "33,770 /s");
        assert_eq!(Unit::named("°C"), Unit::Celsius);
        assert_eq!(csv_num(12.5000), "12.5");
        assert_eq!(csv("a,\"b\""), "\"a,\"\"b\"\"\"");
    }
}
