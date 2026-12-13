//! CrowShell Calculator: standard, scientific, programmer's, dates, units, graphs and Windows
//! 7's statistics.
//!
//! What is typed is a whole sum, shown as it is typed and worked out along the way; Enter
//! keeps it in the history. The keys on the screen type the same things.
//!
//! Keys: Enter or = the answer (once more: the last step again), Esc clear, Del only the number
//! that was typed last, Ctrl+C copies the answer, Ctrl+1 to 7 what kind of
//! calculator (and Windows' Alt+1 to 5: standard, scientific, graphs, programmer's, dates;
//! Windows 7's Ctrl+E dates and Ctrl+U units), Ctrl+H the history, Ctrl+M/R/P/Q/L memory (store, recall, add, subtract,
//! clear; as in Windows 10 each MS keeps a number of its own, and M˅ lists them), F9 the sign,
//! Alt+Up keeps the window on top and Alt+Down no more (the pin in the title bar).
//! A right click on a line of the history or of memory copies it or takes it away. Programmer's: & | ^ ~ < > are and, or, xor, not and the shifts.
//!
//! ```text
//! crowshell-calc [standard|scientific|programmer|dates|units|graphs|statistics]
//! crowshell-calc --snapshot out.png [kind] [what to type]
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod dates;
mod eval;
mod graph;
mod number;
mod stats;
mod units;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crow_render::{
    Align, Backend, Color, Rect, Renderer, TextStyle, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui};
use crow_ui::menu::Entry;
use crow_win32::cursor::Cursor;
use crow_win32::msg::*;
use crow_win32::{console, dpi};

use dates::Date;
use eval::{Angle, Wrong};
use graph::Graph;
use number::{Num, grouped};
use units::KINDS;

const CLASS: &str = "CrowShell.Calc";
const SIZE: (f32, f32) = (400.0, 640.0);
const TITLE_H: f32 = 42.0;
/// The history stands beside the keys from this width on.
const WIDE: f32 = 640.0;
const HISTORY_W: f32 = 260.0;
const M: f32 = 12.0;

const MODE: Id = (1, 0);
const KEY: u16 = 2;
const INPUT: Id = (3, 0);
const HISTORY: Id = (4, 0);
const PAST: u16 = 5;
const FORGET: Id = (6, 0);
const BASE: u16 = 7;
const BIT: u16 = 8;
const KIND: Id = (9, 0);
const UNIT: Id = (10, 0);
const ROW: u16 = 11;
const USE: u16 = 12;
const SEG: u16 = 13;
const TODAY: u16 = 14;
const SIGN: Id = (15, 0);
const COPY: u16 = 16;
const MEM: u16 = 17;
/// The side pane's two lists, and what is done to one number in memory.
const PANE: u16 = 18;
const MEM_ROW: u16 = 19;
const MEM_DO: u16 = 20;
const ON_TOP: Id = (21, 0);
/// Statistics: a number of the list, taking it away, and one of what is said of them.
const STAT_ROW: u16 = 22;
const STAT_GONE: u16 = 23;
const STAT: u16 = 24;
const STAT_ADD: Id = (25, 0);
/// So many numbers are kept for statistics.
const STATS: usize = 1000;

/// So many numbers are kept in memory.
const MEMORY: usize = 100;

const T_NOTE: usize = 1;

const PICK_MODE: usize = 1;
const PICK_KIND: usize = 20;
const PICK_UNIT: usize = 60;
/// A number of the history's or memory's menu: copied, its sum copied, taken away.
const PICK_ITEM: usize = 10_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Standard,
    Scientific,
    Programmer,
    Dates,
    Units,
    Graphs,
    Statistics,
}

impl Mode {
    const ALL: [(Self, &'static str, char); 7] = [
        (Self::Standard, "Standard", '\u{E8EF}'),
        (Self::Scientific, "Scientific", '\u{E9D9}'),
        (Self::Programmer, "Programmer", '\u{E943}'),
        (Self::Dates, "Dates", '\u{E787}'),
        (Self::Units, "Units", '\u{ECC6}'),
        (Self::Graphs, "Graphs", '\u{E9D2}'),
        (Self::Statistics, "Statistics", '\u{E8FD}'),
    ];

    fn name(self) -> &'static str {
        Self::ALL[self as usize].1
    }

    fn by_name(s: &str) -> Option<Self> {
        let find = |m: &&(Self, &str, char)| m.1.eq_ignore_ascii_case(s);
        Some(Self::ALL.iter().find(find)?.0)
    }

    /// Sums are typed in it.
    fn sums(self) -> bool {
        matches!(self, Self::Standard | Self::Scientific | Self::Programmer)
    }
}

/// The kind of calculator Windows' keys choose: Alt+1 to 5 as in Windows 10 and 11, Ctrl+E
/// and Ctrl+U as in Windows 7. (Pure; unit tested.)
fn windows_mode(vk: u16, m: app::Mods) -> Option<Mode> {
    let alt = m.alt && !m.ctrl && !m.shift;
    let ctrl = m.ctrl && !m.alt && !m.shift;
    Some(match vk {
        0x31 | 0x61 if alt => Mode::Standard,
        0x32 | 0x62 if alt => Mode::Scientific,
        0x33 | 0x63 if alt => Mode::Graphs,
        0x34 | 0x64 if alt => Mode::Programmer,
        0x35 | 0x65 if alt => Mode::Dates,
        0x45 if ctrl => Mode::Dates,
        0x55 if ctrl => Mode::Units,
        _ => return None,
    })
}

/// What a key on the screen does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Type(&'static str),
    Clear,
    Back,
    Equals,
    Sign,
    Inverse,
    Angle,
    Word,
    /// 1 divided by what is there.
    Over,
    /// Statistics: the number typed goes into the list; the list is emptied.
    Add,
    ClearAll,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Look {
    Digit,
    Op,
    Quiet,
    Main,
    Off,
}

type Key = (&'static str, Act, Look);

/// What the side pane lists: Windows 10's History and Memory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    History,
    Memory,
}

struct Fonts {
    /// For the big number, from large to small.
    big: Vec<TextStyle>,
    key: TextStyle,
    op: TextStyle,
    mono: TextStyle,
    mono_c: TextStyle,
    title: TextStyle,
    number: TextStyle,
    number_c: TextStyle,
}

impl Fonts {
    fn new(r: &Renderer) -> crow_render::Result<Self> {
        let big = [40.0, 33.0, 27.0, 22.0, 18.0]
            .into_iter()
            .map(|s| r.text_style(FONT_DISPLAY, s, WEIGHT_SEMIBOLD, Align::Leading))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            big,
            key: r.text_style(FONT, 16.0, WEIGHT_NORMAL, Align::Center)?,
            op: r.text_style(FONT, 14.0, WEIGHT_NORMAL, Align::Center)?,
            mono: r.text_style("Cascadia Mono", 13.0, WEIGHT_NORMAL, Align::Leading)?,
            mono_c: r.text_style("Cascadia Mono", 12.5, WEIGHT_NORMAL, Align::Center)?,
            title: r.text_style(FONT, 14.0, WEIGHT_SEMIBOLD, Align::Leading)?,
            number: r.text_style(FONT, 15.0, WEIGHT_SEMIBOLD, Align::Leading)?,
            number_c: r.text_style(FONT, 15.0, WEIGHT_SEMIBOLD, Align::Center)?,
        })
    }
}

struct Calc {
    /// Its file was read, or there was none: it may be written. (Not when it is there and
    /// could not be read: the history, memory and numbers in it would be lost.)
    keep: bool,
    fonts: Fonts,
    mode: Mode,
    field: Field,
    /// What the keys were last drawn as.
    keys: Vec<Key>,
    /// The style the input was drawn in.
    input: usize,
    focused: bool,
    angle: Angle,
    inverse: bool,
    ans: Num,
    /// The answer that stands in the field, and what it is exactly: going on with it goes on
    /// with that.
    carry: Option<(String, Num)>,
    /// The next digit starts a new sum.
    fresh: bool,
    /// The last step of the sum that is worked out, to be done again.
    again: Option<String>,
    /// The sum the answer is of.
    above: String,
    /// The answer so far, or what is wrong.
    below: Result<String, &'static str>,
    /// What is kept in memory, the newest first (MS adds one, as in Windows 10).
    memory: Vec<Num>,
    history: Vec<(String, String)>,
    /// The side pane is open, over the keys where the window is narrow.
    show_history: bool,
    pane: Pane,
    /// Above the other windows, as Windows 10's "Keep on top".
    on_top: bool,
    /// The line of the history or of memory whose menu is open.
    menu_for: Option<(Pane, usize)>,
    history_scroll: f32,
    base: u32,
    word: u32,
    value: i64,
    kind: usize,
    unit: usize,
    amount: Field,
    graph: Graph,
    rows_scroll: f32,
    /// Statistics: the numbers, and the one being typed.
    stats: Vec<Num>,
    stat: Field,
    stat_scroll: f32,
    /// Two dates, and years, months, days: each a number.
    seg: [i32; 9],
    seg_on: usize,
    seg_typed: String,
    earlier: bool,
    note: Option<String>,
}

fn today() -> Date {
    let t = crow_win32::clock::now();
    Date::clamped(
        i32::from(t.year()),
        u32::from(t.month()),
        u32::from(t.day()),
    )
}

/// How it is written here: with real minus signs.
/// The last step of a sum: "+3" of "5+3", which another = does again.
fn last_step(sum: &str) -> Option<&str> {
    let (mut depth, mut step, mut before) = (0i32, None, None);
    for (i, c) in sum.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            // Not a sign, nor the one of an exponent.
            '+' | '−' | '×' | '÷' | '^'
                if depth == 0
                    && before.is_some_and(|b: char| {
                        !"+−×÷^(".contains(b) && !matches!(b, 'e' | 'E')
                    }) =>
            {
                step = Some(i);
            }
            _ => {}
        }
        if !c.is_whitespace() {
            before = Some(c);
        }
    }
    let step = &sum[step?..];
    let some = step.chars().nth(1).is_some();
    (depth == 0 && some).then_some(step)
}

/// A sum without the number at its end.
fn without_number(sum: &str) -> &str {
    sum.trim_end()
        .trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
}

fn pretty(s: &str) -> String {
    s.replace('-', "−")
}

impl Calc {
    fn new(r: &Renderer) -> crow_win32::Result<Self> {
        let d = today();
        let (y, m, day) = (d.y, d.m as i32, d.d as i32);
        Ok(Self {
            keep: true,
            fonts: Fonts::new(r)?,
            mode: Mode::Standard,
            field: Field::default(),
            keys: Vec::new(),
            input: 0,
            focused: true,
            angle: Angle::Degrees,
            inverse: false,
            ans: Num::ZERO,
            carry: None,
            fresh: false,
            again: None,
            above: String::new(),
            below: Ok(String::new()),
            memory: Vec::new(),
            history: Vec::new(),
            show_history: false,
            pane: Pane::History,
            on_top: false,
            menu_for: None,
            history_scroll: 0.0,
            base: 10,
            word: 64,
            value: 0,
            kind: 0,
            unit: 0,
            amount: Field::with("1"),
            graph: Graph::default(),
            rows_scroll: 0.0,
            stats: Vec::new(),
            stat: Field::default(),
            stat_scroll: 0.0,
            seg: [y, m, day, y, 12, 31, 0, 1, 0],
            seg_on: 5,
            seg_typed: String::new(),
            earlier: false,
            note: None,
        })
    }

    // --- What is kept ---

    fn file() -> Option<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA")?;
        Some(PathBuf::from(local).join("CrowShell").join("calculator"))
    }

    fn load(&mut self, s: &str) {
        for line in s.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match k {
                "mode" => self.mode = Mode::by_name(v).unwrap_or(self.mode),
                "angle" if v == "radians" => self.angle = Angle::Radians,
                "word" => {
                    if let Some(w) = [8, 16, 32, 64].into_iter().find(|w| w.to_string() == v) {
                        self.word = w;
                    }
                }
                "kind" => {
                    self.kind = v.parse().ok().filter(|k| *k < KINDS.len()).unwrap_or(0);
                }
                "function" => self.graph.load(v),
                "past" => {
                    if let Some((a, b)) = v.split_once('\t') {
                        self.history.push((a.into(), b.into()));
                    }
                }
                "memory" if self.memory.len() < MEMORY => self.memory.extend(Num::from_kept(v)),
                "number" if self.stats.len() < STATS => self.stats.extend(Num::from_kept(v)),
                _ => {}
            }
        }
    }

    fn to_text(&self) -> String {
        let angle = match self.angle {
            Angle::Degrees => "degrees",
            Angle::Radians => "radians",
        };
        let mut s = format!(
            "mode={}\nangle={angle}\nword={}\nkind={}\n",
            self.mode.name(),
            self.word,
            self.kind
        );
        for f in self.graph.kept() {
            s.push_str(&format!("function={f}\n"));
        }
        for (a, b) in &self.history {
            s.push_str(&format!("past={a}\t{b}\n"));
        }
        for m in &self.memory {
            s.push_str(&format!("memory={}\n", m.kept()));
        }
        for v in &self.stats {
            s.push_str(&format!("number={}\n", v.kept()));
        }
        s
    }

    /// Reads what was kept: a letter that is damaged costs its line, not the others.
    fn read_kept(&mut self, p: &Path) {
        match std::fs::read(p) {
            Ok(b) => self.load(&String::from_utf8_lossy(&b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                eprintln!("{}: {e}", p.display());
                self.keep = false;
            }
        }
    }

    fn save(&self) {
        if let Some(p) = Self::file() {
            self.save_to(&p);
        }
    }

    /// By way of a file beside it: a write cut short leaves the one that was there.
    fn save_to(&self, p: &Path) {
        if !self.keep {
            return;
        }
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = crow_win32::saving::whole_with(p, self.to_text().as_bytes()) {
            eprintln!("{}: {e}", p.display());
        }
    }

    // --- Sums ---

    /// What is in the field, worked out.
    fn result(&self) -> Result<(Num, bool), Wrong> {
        let s = &self.field.text;
        if let Some((t, v)) = &self.carry
            && let Some(rest) = s.strip_prefix(t.as_str())
            && !rest.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        {
            return eval::eval(&format!("ans {rest}"), self.angle, *v)
                .map(|(v, _)| (v, !rest.trim().is_empty()));
        }
        eval::eval(s, self.angle, self.ans)
    }

    /// After what is typed changed.
    fn update(&mut self) {
        if self.mode == Mode::Programmer {
            match eval::bits(&self.field.text, self.base, self.word, self.value) {
                Ok((v, _)) => {
                    self.value = v;
                    self.below = Ok(String::new());
                }
                Err(_) if self.field.text.is_empty() => self.value = 0,
                Err(Wrong::Unfinished) => {}
                Err(w) => self.below = Err(w.text()),
            }
            return;
        }
        self.below = Ok(match self.result() {
            Ok((v, true)) => format!("= {}", pretty(&grouped(&v.show(16)))),
            _ => String::new(),
        });
    }

    fn equals(&mut self) {
        if self.field.text.trim().is_empty() {
            return;
        }
        if !self.fresh {
            self.again = None;
        } else if self.mode != Mode::Programmer
            && let Some(step) = &self.again
        {
            let text = format!("{}{step}", self.field.text);
            self.field.set(&text);
        }
        let sum = self.field.text.clone();
        let answer = if self.mode == Mode::Programmer {
            eval::bits(&sum, self.base, self.word, self.value).map(|(v, s)| {
                self.value = v;
                (pretty(&eval::in_base(v, self.base, self.word)), s)
            })
        } else {
            self.result().map(|(v, s)| {
                self.ans = v;
                let t = pretty(&v.show(16));
                self.carry = Some((t.clone(), v));
                (t, s)
            })
        };
        match answer {
            Ok((t, sum_there)) => {
                if sum_there {
                    self.again = last_step(&sum).map(String::from);
                    self.above = format!("{sum} =");
                    self.history.push((sum, t.clone()));
                    if self.history.len() > 200 {
                        self.history.remove(0);
                    }
                    self.history_scroll = 0.0;
                }
                self.field.set(&t);
                self.field.to_end();
                self.fresh = true;
                self.below = Ok(String::new());
            }
            Err(w) => {
                self.below = Err(match w {
                    Wrong::Unfinished => "Something is missing",
                    w => w.text(),
                });
            }
        }
    }

    fn clear(&mut self) {
        self.field.clear();
        self.carry = None;
        self.again = None;
        self.fresh = false;
        self.above.clear();
        self.value = 0;
        self.update();
    }

    /// Types something, on from an answer if it goes on from it.
    fn insert(&mut self, s: &str) {
        let goes_on = s.starts_with([
            '+', '−', '×', '÷', '^', '%', '!', '²', '³', 'm', '&', '|', '<', '>',
        ]) || self.mode == Mode::Programmer
            && ["and", "or", "xor", "<<", ">>"].contains(&s.trim());
        if self.fresh {
            if goes_on {
                self.field.to_end();
            } else {
                self.field.clear();
                self.above.clear();
            }
        }
        self.fresh = false;
        self.field.insert(s);
        self.update();
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::Type(s) => self.insert(s),
            Act::Clear => self.clear(),
            Act::Back => {
                if self.fresh {
                    return self.clear();
                }
                self.field.char('\u{8}', None);
                self.update();
            }
            Act::Equals => self.equals(),
            Act::Sign => {
                let s = &self.field.text;
                let inner = s.strip_prefix("−(").and_then(|t| t.strip_suffix(')'));
                let plain = s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
                let t = if let Some(t) = inner {
                    t.to_string()
                } else if let Some(t) = s
                    .strip_prefix('−')
                    .filter(|t| t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'))
                {
                    t.to_string()
                } else if plain {
                    format!("−{s}")
                } else {
                    format!("−({s})")
                };
                self.carry = None;
                self.field.set(&t);
                self.field.to_end();
                self.update();
            }
            Act::Over => {
                let s = &self.field.text;
                let t = if s.is_empty() {
                    "1÷".into()
                } else {
                    format!("1÷({s})")
                };
                // Of an answer: of what it is exactly.
                if let (true, Some((_, v))) = (self.fresh, self.carry.take()) {
                    self.ans = v;
                    self.field.set("1÷ans");
                } else {
                    self.field.set(&t);
                }
                self.field.to_end();
                self.fresh = false;
                self.update();
            }
            Act::Inverse => self.inverse = !self.inverse,
            // Statistics' own.
            Act::Add | Act::ClearAll => {}
            Act::Angle => {
                self.angle = match self.angle {
                    Angle::Degrees => Angle::Radians,
                    Angle::Radians => Angle::Degrees,
                };
                self.update();
            }
            Act::Word => {
                self.word = match self.word {
                    64 => 32,
                    32 => 16,
                    16 => 8,
                    _ => 64,
                };
                let v = eval::wrap(i128::from(self.value), self.word);
                self.show_value(v);
            }
        }
    }

    /// Puts a value in the programmer's field.
    fn show_value(&mut self, v: i64) {
        self.value = v;
        self.field
            .set(&pretty(&eval::in_base(v, self.base, self.word)));
        self.field.to_end();
        self.fresh = true;
        self.update();
    }

    fn set_mode(&mut self, m: Mode) {
        if (m == Mode::Programmer) != (self.mode == Mode::Programmer) {
            self.clear();
        }
        self.mode = m;
        self.update();
    }

    fn set_base(&mut self, base: u32) {
        self.base = base;
        let v = self.value;
        self.show_value(v);
    }

    /// The answer, as it stands now.
    fn answer(&self) -> String {
        match self.mode {
            Mode::Programmer => eval::in_base(self.value, self.base, self.word),
            Mode::Dates => self.dates_answer().0,
            Mode::Statistics => stats::summary(&self.stats).map_or_else(String::new, |s| {
                let line = |(name, v): (&str, Option<Num>)| {
                    let v = v.map_or_else(|| "-".into(), |v| v.show(16));
                    format!("{}\t{}\r\n", name.replace("  ", " "), pretty(&v))
                };
                s.lines().into_iter().map(line).collect()
            }),
            _ => self
                .result()
                .map(|(v, _)| v.show(16))
                .unwrap_or_else(|_| self.field.text.clone()),
        }
    }

    /// Store, recall, add, subtract, clear: as Windows 10 does it, MS keeps a new number, M+
    /// and M− change the newest, MR recalls it and MC forgets them all.
    fn memory(&mut self, what: char) {
        if !matches!(self.mode, Mode::Standard | Mode::Scientific) {
            return;
        }
        let now = self.result().map(|r| r.0);
        match (what, now) {
            ('S', Ok(v)) => {
                self.memory.insert(0, v);
                self.memory.truncate(MEMORY);
            }
            ('+' | '-', Ok(v)) => {
                if !self.change_memory(0, what, v) {
                    return;
                }
            }
            ('R', _) => match self.memory.first() {
                Some(&m) => self.recall(m),
                None => return,
            },
            ('C', _) => self.memory.clear(),
            _ => return,
        }
        if "S+-".contains(what) && !self.field.text.is_empty() {
            // The next number is a new one.
            self.fresh = true;
        }
    }

    /// Adds what is worked out to a number in memory, or takes it away; a new one when there
    /// is none. What is in memory stays when the sum is too large for any number.
    fn change_memory(&mut self, i: usize, what: char, v: Num) -> bool {
        let m = self.memory.get(i).copied().unwrap_or(Num::ZERO);
        let sum = if what == '+' { m.add(v) } else { m.sub(v) };
        if !sum.f64().is_finite() {
            self.below = Err("Too large");
            return false;
        }
        match self.memory.get_mut(i) {
            Some(m) => *m = sum,
            None => self.memory.insert(0, sum),
        }
        true
    }

    /// Types a number of memory's.
    fn recall(&mut self, m: Num) {
        let s = pretty(&m.show(16));
        if self.fresh {
            self.clear();
        }
        self.insert(&s);
    }

    /// One number of the memory list: recalled (0), forgotten (1), added to (2) or taken from
    /// (3).
    fn memory_item(&mut self, i: usize, what: usize) {
        let Some(&m) = self.memory.get(i) else { return };
        match what {
            0 => self.recall(m),
            1 => {
                self.memory.remove(i);
            }
            _ => {
                if let Ok((v, _)) = self.result() {
                    self.change_memory(i, if what == 2 { '+' } else { '-' }, v);
                    self.fresh = !self.field.text.is_empty();
                }
            }
        }
    }

    /// What was picked in the menu of a line of the history or of memory; what to say of it.
    fn item_picked(&mut self, what: usize, cx: &Cx<'_>) -> Option<&'static str> {
        let (pane, i) = self.menu_for.take()?;
        match (pane, what) {
            (Pane::History, 2) if i < self.history.len() => {
                self.history.remove(i);
                None
            }
            (Pane::Memory, 2) if i < self.memory.len() => {
                self.memory.remove(i);
                None
            }
            (Pane::History, _) => {
                let (sum, answer) = self.history.get(i)?;
                let text = match what {
                    1 => format!("{sum} = {answer}"),
                    _ => answer.clone(),
                };
                cx.copy(&text).then_some("Copied")
            }
            (Pane::Memory, _) => {
                let m = self.memory.get(i)?;
                cx.copy(&pretty(&m.show(16))).then_some("Copied")
            }
        }
    }

    /// Keeps the window above the others, or no more.
    fn keep_on_top(&mut self, cx: &Cx<'_>, on: bool) {
        self.on_top = on;
        if let Some(w) = cx.win {
            w.keep_on_top(on);
        }
    }

    fn say(&mut self, cx: &Cx<'_>, s: &str) {
        self.note = Some(s.into());
        cx.timer(T_NOTE, 1800);
    }

    // --- Statistics ---

    /// What became of adding: said below the numbers when it went wrong.
    fn told(&mut self, r: Result<(), &'static str>) {
        self.below = r.map(|()| String::new());
    }

    /// What is typed goes into the list, when it is a number (or a sum: its answer).
    fn add_number(&mut self) -> Result<(), &'static str> {
        let text = self.stat.text.trim().to_string();
        if text.is_empty() {
            return Ok(());
        }
        let (good, bad) = stats::numbers(&text);
        if good.len() + bad.len() > 1 {
            return self.add_numbers(&good, &bad);
        }
        match eval::eval(&text, self.angle, self.ans) {
            Ok((v, _)) => {
                self.push_number(v)?;
                self.stat.clear();
                Ok(())
            }
            Err(Wrong::Unfinished) => Err("Something is missing"),
            Err(w) => Err(w.text()),
        }
    }

    /// Many at once, as pasted from a table; what is no number stays in the field.
    fn add_numbers(&mut self, good: &[String], bad: &[String]) -> Result<(), &'static str> {
        let mut left: Vec<&str> = bad.iter().map(String::as_str).collect();
        for g in good {
            match eval::eval(g, self.angle, self.ans) {
                Ok((v, _)) => self.push_number(v)?,
                Err(_) => left.push(g),
            }
        }
        self.stat.set(&left.join(" "));
        self.stat.to_end();
        if left.is_empty() {
            Ok(())
        } else {
            Err("Not all of it was a number")
        }
    }

    fn push_number(&mut self, v: Num) -> Result<(), &'static str> {
        if self.stats.len() >= STATS {
            return Err("The list is full");
        }
        self.stats.push(v);
        self.stat_scroll = f32::MAX; // the newest is seen
        Ok(())
    }

    /// A key on the screen, of Statistics.
    fn stat_act(&mut self, a: Act) -> Result<(), &'static str> {
        match a {
            Act::Type(s) => self.stat.insert(s),
            Act::Clear => self.stat.clear(),
            Act::Back => {
                self.stat.char('\u{8}', None);
            }
            Act::Add => return self.add_number(),
            Act::ClearAll => {
                self.stats.clear();
                self.stat_scroll = 0.0;
            }
            _ => {}
        }
        Ok(())
    }

    fn draw_stats(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let pad_h = if area.h >= 560.0 { 172.0 } else { 0.0 };
        const ROW_H: f32 = 30.0;
        let results_h = 5.0 * ROW_H + 6.0;
        let entry_h = 48.0;
        let list = Rect::new(
            area.x,
            area.y,
            area.w,
            (area.h - entry_h - results_h - pad_h - 24.0).max(ROW_H),
        );
        // The numbers.
        ui.c.fill_round_rect(list, 10.0, Color::rgba(0, 0, 0, 0.16));
        const H: f32 = 28.0;
        let inner = list.inset(4.0, 4.0);
        let most = (self.stats.len() as f32 * H - inner.h).max(0.0);
        self.stat_scroll = self.stat_scroll.clamp(0.0, most);
        if self.stats.is_empty() {
            let r = Rect::new(list.x, list.y + list.h / 2.0 - 30.0, list.w, 24.0);
            ui.text("Type a number, then Enter or Add", &st.body_c, r, FAINT);
            let r = Rect::new(list.x, r.bottom(), list.w, 24.0);
            ui.text("Many at once can be pasted", &st.small_c, r, FAINT);
        }
        let scroll = self.stat_scroll;
        let stats = &self.stats;
        let number = &self.fonts.number;
        ui.clip(inner, |ui| {
            for (i, v) in stats.iter().enumerate() {
                let r = Rect::new(inner.x, inner.y + i as f32 * H - scroll, inner.w, H - 2.0);
                if r.bottom() < inner.y || r.y > inner.bottom() {
                    continue;
                }
                ui.plate(r, 6.0, (STAT_ROW, i), Kind::Flat(false));
                let n = Rect::new(r.x + 10.0, r.y, 60.0, r.h);
                ui.text(&format!("{}", i + 1), &st.small, n, FAINT);
                let hot = ui.hot((STAT_ROW, i)) || ui.hot((STAT_GONE, i));
                let right = r.right() - if hot { 38.0 } else { 10.0 };
                let s = pretty(&grouped(&v.show(16)));
                let w = ui.r.measure(&app::utf16(&s), number);
                let x = (right - w).max(r.x + 50.0);
                ui.text(&s, number, Rect::new(x, r.y, right - x + 2.0, r.h), TEXT);
                if hot {
                    let b = Rect::new(r.right() - 32.0, r.y + 2.0, 28.0, r.h - 4.0);
                    let c = ui.plate(b, 6.0, (STAT_GONE, i), Kind::Flat(false));
                    ui.glyph('\u{E711}', &st.glyph_small, b, c);
                }
            }
        });
        // What is typed, and Add.
        let mut y = list.bottom() + 8.0;
        let line = Rect::new(area.x + 8.0, y, area.w - 100.0, entry_h);
        ui.hit(line, INPUT);
        let style = &self.fonts.big[2];
        if self.stat.text.is_empty() {
            let w = ui.r.measure(&app::utf16("0"), style);
            let at = Rect::new(line.right() - w - 2.0, line.y, w + 2.0, line.h);
            ui.text("0", style, at, FAINT);
        }
        self.stat.paint(ui, line, style, self.focused, true);
        let b = Rect::new(area.right() - 84.0, y + 7.0, 84.0, 34.0);
        let kind = if self.stat.text.trim().is_empty() {
            Kind::Off
        } else {
            Kind::Primary
        };
        ui.button(b, "Add", STAT_ADD, kind);
        y += entry_h + 8.0;
        // What can be said of them; a click copies one.
        let summary = stats::summary(&self.stats);
        let lines = summary.as_ref().map(|s| s.lines());
        let names = lines.unwrap_or_else(|| stats::Summary::NAMES.map(|n| (n, None)));
        let cw = (area.w - 6.0) / 2.0;
        for (i, (name, v)) in names.into_iter().enumerate() {
            let (col, row) = ((i % 2) as f32, (i / 2) as f32);
            let r = Rect::new(area.x + col * (cw + 6.0), y + row * ROW_H, cw, ROW_H - 3.0);
            if v.is_some() {
                ui.plate(r, 6.0, (STAT, i), Kind::Flat(false));
            }
            let t = Rect::new(r.x + 10.0, r.y, r.w - 20.0, r.h);
            let s = v.map_or_else(String::new, |v| pretty(&grouped(&v.show(10))));
            ui.text(&s, &st.body_r, t, TEXT);
            // The name gives way to a long number.
            let room = (t.w - ui.width(&s, &st.body_r) - 8.0).max(0.0);
            ui.clip(Rect::new(t.x, t.y, room, t.h), |ui| {
                ui.text(name, &st.small, t, MUTED);
            });
        }
        y += results_h;
        if let Some(n) = &self.note {
            let r = Rect::new(area.x, y - 2.0, area.w, 18.0);
            ui.text(n, &st.small_c, r, MUTED);
        } else if let Err(e) = &self.below {
            let r = Rect::new(area.x, y - 2.0, area.w, 18.0);
            ui.text(e, &st.small_c, r, AMBER);
        }
        if pad_h > 0.0 {
            let pad = Rect::new(area.x, area.bottom() - pad_h, area.w, pad_h);
            self.draw_keys(ui, pad);
        }
    }

    // --- The keys ---

    fn layout_keys(&self) -> (usize, Vec<Key>) {
        use Act::{Angle as Ang, Back, Clear, Equals, Inverse, Over, Sign, Type, Word};
        use Look::{Digit, Main, Off, Op, Quiet};
        let d = |s: &'static str| (s, Type(s), Digit);
        let o = |s: &'static str| (s, Type(s), Op);
        let q = |label: &'static str, s: &'static str| (label, Type(s), Quiet);
        let clear = ("C", Clear, Quiet);
        let back = ("\u{E750}", Back, Quiet);
        let eq = ("=", Equals, Main);
        let sign = ("±", Sign, Digit);
        match self.mode {
            Mode::Standard => (
                4,
                vec![
                    clear,
                    q("(", "("),
                    q(")", ")"),
                    back,
                    q("%", "%"),
                    q("√", "√"),
                    q("x²", "²"),
                    o("÷"),
                    d("7"),
                    d("8"),
                    d("9"),
                    o("×"),
                    d("4"),
                    d("5"),
                    d("6"),
                    o("−"),
                    d("1"),
                    d("2"),
                    d("3"),
                    o("+"),
                    sign,
                    d("0"),
                    d("."),
                    eq,
                ],
            ),
            Mode::Scientific => {
                let angle = match self.angle {
                    Angle::Degrees => "deg",
                    Angle::Radians => "rad",
                };
                let inv = |a: Key, b: Key| if self.inverse { b } else { a };
                (
                    5,
                    vec![
                        (angle, Ang, Quiet),
                        ("inv", Inverse, if self.inverse { Main } else { Quiet }),
                        q("π", "π"),
                        q("e", "e"),
                        q("n!", "!"),
                        inv(q("sin", "sin("), q("sin⁻¹", "asin(")),
                        inv(q("cos", "cos("), q("cos⁻¹", "acos(")),
                        inv(q("tan", "tan("), q("tan⁻¹", "atan(")),
                        inv(q("ln", "ln("), q("eˣ", "e^")),
                        inv(q("log", "log("), q("10ˣ", "10^")),
                        inv(q("x²", "²"), q("x³", "³")),
                        inv(q("√", "√"), q("∛", "∛")),
                        q("xʸ", "^"),
                        q("|x|", "abs("),
                        q("mod", " mod "),
                        clear,
                        q("(", "("),
                        q(")", ")"),
                        q("%", "%"),
                        back,
                        d("7"),
                        d("8"),
                        d("9"),
                        o("÷"),
                        ("1/x", Over, Quiet),
                        d("4"),
                        d("5"),
                        d("6"),
                        o("×"),
                        q("exp", "e"),
                        d("1"),
                        d("2"),
                        d("3"),
                        o("−"),
                        q("ans", "ans"),
                        sign,
                        d("0"),
                        d("."),
                        o("+"),
                        eq,
                    ],
                )
            }
            Mode::Programmer => {
                let b = self.base;
                let d = |s: &'static str| {
                    let on = s.chars().next().is_some_and(|c| c.is_digit(b));
                    (s, Type(s), if on { Digit } else { Off })
                };
                let word = match self.word {
                    64 => "64 bit",
                    32 => "32 bit",
                    16 => "16 bit",
                    _ => "8 bit",
                };
                (
                    5,
                    vec![
                        q("and", " and "),
                        q("or", " or "),
                        q("xor", " xor "),
                        q("not", "not "),
                        (word, Word, Quiet),
                        d("A"),
                        q("<<", " << "),
                        q(">>", " >> "),
                        clear,
                        back,
                        d("B"),
                        q("(", "("),
                        q(")", ")"),
                        q("mod", " mod "),
                        o("÷"),
                        d("C"),
                        d("7"),
                        d("8"),
                        d("9"),
                        o("×"),
                        d("D"),
                        d("4"),
                        d("5"),
                        d("6"),
                        o("−"),
                        d("E"),
                        d("1"),
                        d("2"),
                        d("3"),
                        o("+"),
                        d("F"),
                        sign,
                        d("0"),
                        q("ans", "ans"),
                        eq,
                    ],
                )
            }
            Mode::Units => (
                3,
                vec![
                    d("7"),
                    d("8"),
                    d("9"),
                    d("4"),
                    d("5"),
                    d("6"),
                    d("1"),
                    d("2"),
                    d("3"),
                    ("C", Clear, Quiet),
                    d("0"),
                    d("."),
                ],
            ),
            Mode::Statistics => (
                4,
                vec![
                    d("7"),
                    d("8"),
                    d("9"),
                    back,
                    d("4"),
                    d("5"),
                    d("6"),
                    ("C", Clear, Quiet),
                    d("1"),
                    d("2"),
                    d("3"),
                    ("−", Type("−"), Digit),
                    d("0"),
                    d("."),
                    ("Clear all", Act::ClearAll, Quiet),
                    ("Add", Act::Add, Main),
                ],
            ),
            Mode::Dates | Mode::Graphs => (1, Vec::new()),
        }
    }

    fn draw_keys(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let (cols, keys) = self.layout_keys();
        let rows = keys.len().div_ceil(cols);
        let gap = 4.0;
        let kw = (area.w - gap * (cols as f32 - 1.0)) / cols as f32;
        let kh = (area.h - gap * (rows as f32 - 1.0)) / rows as f32;
        for (i, (label, _, look)) in keys.iter().enumerate() {
            let (col, row) = ((i % cols) as f32, (i / cols) as f32);
            let r = Rect::new(area.x + col * (kw + gap), area.y + row * (kh + gap), kw, kh);
            let id = (KEY, i);
            let (hot, held) = (ui.hot(id), ui.held(id));
            let white = |a| Color::rgba(255, 255, 255, a);
            let lift = match (held, hot) {
                (true, _) => -0.02,
                (_, true) => 0.05,
                _ => 0.0,
            };
            let bg = match look {
                Look::Digit => white(0.10 + lift),
                Look::Op => ACCENT.with_alpha(0.22 + 2.0 * lift),
                Look::Quiet => white(0.045 + lift),
                Look::Main => ACCENT.with_alpha(0.85 + 2.0 * lift),
                Look::Off => white(0.02),
            };
            let radius = 8.0;
            ui.c.fill_round_rect(r, radius, bg);
            if *look != Look::Off {
                ui.hit(r, id);
            }
            let color = if *look == Look::Off { FAINT } else { TEXT };
            if label.starts_with('\u{E750}') {
                let st = ui.st;
                ui.text(label, &st.glyph, r, color);
            } else {
                let big = matches!(look, Look::Digit | Look::Op | Look::Main)
                    && label.chars().count() == 1;
                let st = if big { &self.fonts.key } else { &self.fonts.op };
                ui.text(label, st, r, color);
            }
        }
        self.keys = keys;
    }

    // --- Drawing ---

    fn draw_sums(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let inner = area.inset(8.0, 0.0);
        let mut y = area.y;
        let top = Rect::new(inner.x, y, inner.w, 24.0);
        ui.text(&pretty(&self.above), &st.body_r, top, MUTED);
        y += 24.0;
        // What is typed, as large as it fits.
        let line = Rect::new(inner.x, y, inner.w, 54.0);
        let units = app::utf16(&self.field.text);
        let n = self.fonts.big.len();
        self.input = (0..n)
            .find(|&i| ui.r.measure(&units, &self.fonts.big[i]) < line.w - 4.0)
            .unwrap_or(n - 1);
        ui.hit(line, INPUT);
        let style = &self.fonts.big[self.input];
        if self.field.text.is_empty() {
            let w = ui.r.measure(&app::utf16("0"), style);
            let at = Rect::new(line.right() - w - 2.0, line.y, w + 2.0, line.h);
            ui.text("0", style, at, FAINT);
        }
        self.field.paint(ui, line, style, self.focused, true);
        y += 54.0;
        let (below, color) = match (&self.note, &self.below) {
            (Some(n), _) => (n.clone(), MUTED),
            (_, Ok(s)) => (s.clone(), MUTED),
            (_, Err(e)) => ((*e).to_string(), AMBER),
        };
        let r = Rect::new(inner.x, y, inner.w, 22.0);
        ui.text(&below, &st.body_r, r, color);
        y += 28.0;

        if self.mode == Mode::Programmer {
            y = self.draw_bases(ui, Rect::new(area.x, y, area.w, 0.0));
        } else {
            let mut x = area.x;
            for (i, label) in ["MC", "MR", "M+", "M−", "MS", "M"].into_iter().enumerate() {
                let r = Rect::new(x, y, 42.0, 24.0);
                let on = (2..5).contains(&i) || !self.memory.is_empty();
                let open =
                    i == 5 && self.show_history && self.pane == Pane::Memory && ui.size().0 < WIDE;
                let kind = if on { Kind::Flat(open) } else { Kind::Off };
                let c = ui.plate(r, 6.0, (MEM, i), kind);
                let c = if on { MUTED } else { c };
                if i == 5 {
                    // The list of what is in memory, as Windows 10's M˅.
                    let t = Rect::new(r.x, r.y, r.w - 12.0, r.h);
                    ui.text(label, &st.small_c, t, c);
                    let g = Rect::new(r.right() - 18.0, r.y + 1.0, 12.0, r.h);
                    ui.glyph('\u{E70D}', &st.glyph_small, g, c);
                } else {
                    ui.text(label, &st.small_c, r, c);
                }
                x += 44.0;
            }
            if let Some(m) = self.memory.first() {
                let r = Rect::new(x, y, inner.right() - x, 24.0);
                let m = format!("M  {}", pretty(&grouped(&m.show(10))));
                ui.text(&m, &st.small_r, r, MUTED);
            }
            y += 30.0;
        }
        self.draw_keys(ui, Rect::new(area.x, y, area.w, area.bottom() - y));
    }

    fn draw_bases(&self, ui: &mut Ui<'_, '_>, area: Rect) -> f32 {
        let st = ui.st;
        let mut y = area.y;
        for (i, (base, name, every)) in
            [(16, "HEX", 4), (10, "DEC", 3), (8, "OCT", 3), (2, "BIN", 4)]
                .into_iter()
                .enumerate()
        {
            let r = Rect::new(area.x, y, area.w, 24.0);
            let on = self.base == base;
            ui.plate(r, 6.0, (BASE, i), Kind::Flat(on));
            let color = if on { ACCENT } else { MUTED };
            let n = Rect::new(r.x + 10.0, r.y, 40.0, r.h);
            ui.text(name, &st.small, n, color);
            let s = pretty(&spaced(&eval::in_base(self.value, base, self.word), every));
            let v = Rect::new(r.x + 54.0, r.y, r.w - 60.0, r.h);
            // All 64 digits do not fit; the bits below show them.
            let s = if base == 2 && s.len() > 40 {
                format!("…{}", &s[s.len() - 39..])
            } else {
                s
            };
            ui.text(&s, &self.fonts.mono, v, if on { TEXT } else { MUTED });
            y += 26.0;
        }
        y += 4.0;
        let bits = eval::unsigned(self.value, self.word);
        let rows = (self.word / 16).max(1);
        let cols = self.word.min(16);
        let (label, gap) = (24.0, 8.0);
        let cell = (area.w - label - 3.0 * gap - 6.0) / 16.0;
        for row in 0..rows {
            let top = (rows - row) * cols - 1;
            let l = Rect::new(area.x, y, label - 4.0, 18.0);
            ui.text(&top.to_string(), &st.small_r, l, FAINT);
            for k in 0..cols {
                let bit = top - k;
                let x = area.x + label + k as f32 * cell + (k / 4) as f32 * gap;
                let r = Rect::new(x, y, cell, 18.0);
                let id = (BIT, bit as usize);
                let on = bits >> bit & 1 == 1;
                if ui.hot(id) {
                    ui.c.fill_round_rect(r, 4.0, CARD_HOVER);
                }
                ui.hit(r, id);
                let c = if on { ACCENT } else { FAINT };
                let s = if on { "1" } else { "0" };
                ui.text(s, &self.fonts.mono_c, r, c);
            }
            y += 19.0;
        }
        y + 6.0
    }

    /// The list the side pane shows: memory only where there is one.
    fn pane_shown(&self) -> Pane {
        match self.mode {
            Mode::Standard | Mode::Scientific => self.pane,
            _ => Pane::History,
        }
    }

    fn draw_history(&mut self, ui: &mut Ui<'_, '_>, area: Rect, over: bool) {
        let st = ui.st;
        if over {
            ui.c.fill_round_rect(area, 10.0, Color::rgba(38, 38, 44, 0.99));
            ui.c.stroke_round_rect(area.inset(0.5, 0.5), 9.5, BORDER, 1.0);
            ui.hit(area, (PAST, usize::MAX));
        } else {
            ui.c.fill_round_rect(area, 10.0, Color::rgba(0, 0, 0, 0.16));
        }
        let shown = self.pane_shown();
        let memory_too = matches!(self.mode, Mode::Standard | Mode::Scientific);
        let mut x = area.x + 14.0;
        for (i, (pane, name)) in [(Pane::History, "History"), (Pane::Memory, "Memory")]
            .into_iter()
            .enumerate()
            .take(if memory_too { 2 } else { 1 })
        {
            let tw = ui.width(name, &st.strong);
            let t = Rect::new(x, area.y + 8.0, tw + 2.0, 28.0);
            let on = shown == pane;
            if memory_too {
                ui.hit(t.inset(-6.0, 0.0), (PANE, i));
                if on {
                    let line = Rect::new(t.x, t.bottom() - 2.0, tw, 2.5);
                    ui.c.fill_round_rect(line, 1.25, ACCENT);
                }
            }
            let color = if on || ui.hot((PANE, i)) { TEXT } else { MUTED };
            ui.text(name, &st.strong, t, color);
            x += tw + 22.0;
        }
        let empty = match shown {
            Pane::History => self.history.is_empty(),
            Pane::Memory => self.memory.is_empty(),
        };
        if empty {
            let r = Rect::new(area.x, area.y + 60.0, area.w, 30.0);
            let text = match shown {
                Pane::History => "Nothing yet",
                Pane::Memory => "Nothing in memory",
            };
            ui.text(text, &st.body_c, r, FAINT);
            return;
        }
        let r = Rect::new(area.right() - 40.0, area.y + 8.0, 30.0, 28.0);
        let c = ui.plate(r, 7.0, FORGET, Kind::Flat(false));
        ui.glyph('\u{E74D}', &st.glyph_small, r, c);
        let list = Rect::new(area.x, area.y + 42.0, area.w, area.h - 48.0);
        if shown == Pane::Memory {
            return self.draw_memory(ui, list);
        }
        const H: f32 = 54.0;
        let most = (self.history.len() as f32 * H - list.h).max(0.0);
        self.history_scroll = self.history_scroll.clamp(0.0, most);
        let mut y = list.y - self.history_scroll;
        ui.clip(list, |ui| {
            for (i, (sum, answer)) in self.history.iter().enumerate().rev() {
                let r = Rect::new(list.x + 6.0, y, list.w - 12.0, H - 2.0);
                y += H;
                if r.bottom() < list.y || r.y > list.bottom() {
                    continue;
                }
                ui.plate(r, 7.0, (PAST, i), Kind::Flat(false));
                let a = Rect::new(r.x + 10.0, r.y + 6.0, r.w - 20.0, 18.0);
                ui.text(sum, &st.small_r, a, MUTED);
                let b = Rect::new(r.x + 10.0, r.y + 24.0, r.w - 20.0, 24.0);
                let w = ui.r.measure(&app::utf16(answer), &self.fonts.number);
                let b = Rect::new((b.right() - w - 1.0).max(b.x), b.y, b.w, b.h);
                ui.text(answer, &self.fonts.number, b, TEXT);
            }
        });
    }

    /// What is in memory, the newest on top: a click recalls one, and the mouse over it
    /// shows MC, M+ and M− for that one alone.
    fn draw_memory(&mut self, ui: &mut Ui<'_, '_>, list: Rect) {
        let st = ui.st;
        const H: f32 = 58.0;
        let most = (self.memory.len() as f32 * H - list.h).max(0.0);
        self.history_scroll = self.history_scroll.clamp(0.0, most);
        let mut y = list.y - self.history_scroll;
        ui.clip(list, |ui| {
            for (i, m) in self.memory.iter().enumerate() {
                let r = Rect::new(list.x + 6.0, y, list.w - 12.0, H - 2.0);
                y += H;
                if r.bottom() < list.y || r.y > list.bottom() {
                    continue;
                }
                ui.plate(r, 7.0, (MEM_ROW, i), Kind::Flat(false));
                let s = pretty(&grouped(&m.show(16)));
                let w = ui.r.measure(&app::utf16(&s), &self.fonts.number);
                let b = Rect::new(r.x + 10.0, r.y + 4.0, r.w - 20.0, 26.0);
                let b = Rect::new((b.right() - w - 1.0).max(b.x), b.y, b.w, b.h);
                ui.text(&s, &self.fonts.number, b, TEXT);
                let buttons = [(1, "MC"), (2, "M+"), (3, "M−")];
                let hot = ui.hot((MEM_ROW, i))
                    || buttons.iter().any(|(k, _)| ui.hot((MEM_DO, i * 4 + k)));
                if hot {
                    for (n, (k, label)) in buttons.into_iter().enumerate() {
                        let x = r.right() - 10.0 - (3 - n) as f32 * 40.0 + 4.0;
                        let br = Rect::new(x, r.y + 31.0, 36.0, 20.0);
                        let c = ui.plate(br, 5.0, (MEM_DO, i * 4 + k), Kind::Flat(false));
                        ui.text(label, &st.small_c, br, c);
                    }
                }
            }
        });
    }

    fn draw_units(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let kind = &KINDS[self.kind];
        let r = Rect::new(area.x, area.y, area.w, 36.0);
        self.picker(ui, r, kind.glyph, kind.name, KIND);
        let line = Rect::new(area.x + 8.0, area.y + 42.0, area.w - 16.0, 54.0);
        ui.hit(line, INPUT);
        let style = &self.fonts.big[0];
        if self.amount.text.is_empty() {
            let w = ui.r.measure(&app::utf16("0"), style);
            let at = Rect::new(line.right() - w - 2.0, line.y, w + 2.0, line.h);
            ui.text("0", style, at, FAINT);
        }
        self.amount.paint(ui, line, style, self.focused, true);
        let from = &kind.units[self.unit.min(kind.units.len() - 1)];
        let r = Rect::new(area.x, area.y + 100.0, area.w, 34.0);
        let label = format!("{} ({})", from.name, from.short);
        self.picker(ui, r, ' ', &label, UNIT);

        let pad_h = if area.h > 500.0 { 168.0 } else { 0.0 };
        let list = Rect::new(
            area.x,
            area.y + 144.0,
            area.w,
            area.h - 144.0 - pad_h - if pad_h > 0.0 { 10.0 } else { 0.0 },
        );
        let v = eval::eval(&self.amount.text, self.angle, Num::ZERO)
            .map(|(v, _)| v.f64())
            .ok();
        const H: f32 = 34.0;
        let most = ((kind.units.len() - 1) as f32 * H - list.h).max(0.0);
        self.rows_scroll = self.rows_scroll.clamp(0.0, most);
        let mut y = list.y - self.rows_scroll;
        ui.clip(list, |ui| {
            for (i, u) in kind.units.iter().enumerate() {
                if i == self.unit {
                    continue;
                }
                let r = Rect::new(list.x, y, list.w, H - 2.0);
                y += H;
                ui.plate(r, 7.0, (ROW, i), Kind::Flat(false));
                let name = Rect::new(r.x + 12.0, r.y, r.w * 0.46, r.h);
                ui.text(u.name, &st.body, name, MUTED);
                let hot = ui.hot((ROW, i)) || ui.hot((USE, i));
                let right = r.right() - if hot { 40.0 } else { 12.0 };
                let s = match v {
                    Some(v) => {
                        let s = units::show(units::convert(v, from, u));
                        format!("{} {}", pretty(&grouped(&s)), u.short)
                    }
                    None => String::new(),
                };
                let w = ui.r.measure(&app::utf16(&s), &self.fonts.number);
                let x = (right - w).max(r.x + 100.0);
                let at = Rect::new(x, r.y, right - x + 2.0, r.h);
                ui.text(&s, &self.fonts.number, at, TEXT);
                if hot {
                    let b = Rect::new(r.right() - 34.0, r.y + 3.0, 28.0, r.h - 6.0);
                    let c = ui.plate(b, 6.0, (USE, i), Kind::Flat(false));
                    ui.glyph('\u{E8CB}', &st.glyph_small, b, c);
                }
            }
        });
        if let Some(n) = &self.note {
            let r = Rect::new(area.x, list.bottom() - 26.0, area.w, 24.0);
            ui.text(n, &st.small_c, r, TEXT);
        }
        if pad_h > 0.0 {
            let pad = Rect::new(area.x, area.bottom() - pad_h, area.w, pad_h);
            self.draw_keys(ui, pad);
        }
    }

    /// Something that opens a menu to choose from.
    fn picker(&self, ui: &mut Ui<'_, '_>, r: Rect, glyph: char, label: &str, id: Id) {
        let st = ui.st;
        ui.plate(r, 8.0, id, Kind::Normal);
        let mut x = r.x + 12.0;
        if glyph != ' ' {
            ui.glyph(glyph, &st.glyph, Rect::new(x, r.y, 20.0, r.h), MUTED);
            x += 30.0;
        }
        let t = Rect::new(x, r.y, r.right() - x - 30.0, r.h);
        ui.text(label, &st.body, t, TEXT);
        let c = Rect::new(r.right() - 30.0, r.y, 20.0, r.h);
        ui.glyph('\u{E70D}', &st.glyph_small, c, MUTED);
    }

    // --- Dates ---

    fn date(&self, i: usize) -> Date {
        let s = &self.seg[3 * i..];
        Date::clamped(s[0], s[1].max(1) as u32, s[2].max(1) as u32)
    }

    fn set_date(&mut self, i: usize, d: Date) {
        self.seg[3 * i..3 * i + 3].copy_from_slice(&[d.y, d.m as i32, d.d as i32]);
    }

    /// How long it is from one date to the other, in words; and in days.
    fn dates_answer(&self) -> (String, String) {
        let (y, m, d, all) = dates::between(self.date(0), self.date(1));
        let part = |n: i64, one: &str, many: &str| {
            (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }))
        };
        let parts: Vec<String> = [
            part(y.into(), "year", "years"),
            part(m.into(), "month", "months"),
            part(d / 7, "week", "weeks"),
            part(d % 7, "day", "days"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let days = format!(
            "{} {}",
            grouped(&all.to_string()),
            if all == 1 { "day" } else { "days" }
        );
        if parts.is_empty() {
            ("The same day".into(), days)
        } else {
            (parts.join(", "), days)
        }
    }

    fn later(&self) -> Date {
        let k = if self.earlier { -1 } else { 1 };
        self.date(0)
            .plus(k * self.seg[6], k * self.seg[7], i64::from(k * self.seg[8]))
    }

    fn turn_seg(&mut self, i: usize, by: i32) {
        self.seg_typed.clear();
        if i < 6 {
            let d = self.date(i / 3);
            let d = match i % 3 {
                0 => d.plus(by, 0, 0),
                1 => d.plus(0, by, 0),
                _ => d.plus(0, 0, by.into()),
            };
            self.set_date(i / 3, d);
        } else {
            self.seg[i] = (self.seg[i] + by).clamp(0, 99_999);
        }
    }

    fn type_seg(&mut self, c: char) {
        let i = self.seg_on;
        let most = match i % 3 {
            _ if i >= 6 => 5,
            0 => 4,
            _ => 2,
        };
        if self.seg_typed.len() >= most {
            self.seg_typed.clear();
        }
        self.seg_typed.push(c);
        let v: i32 = self.seg_typed.parse().unwrap_or(0);
        if i >= 6 {
            self.seg[i] = v.min(99_999);
        } else if v > 0 {
            let mut d = [0, 1, 2].map(|k| self.seg[i / 3 * 3 + k]);
            d[i % 3] = v;
            // 31 stays 31 until the month is typed too; `date` takes care of what is not.
            let top = match i % 3 {
                0 => 9999,
                1 => 12,
                _ => 31,
            };
            d[i % 3] = d[i % 3].min(top);
            self.seg[i / 3 * 3..i / 3 * 3 + 3].copy_from_slice(&d);
        }
        if self.seg_typed.len() >= most && i < 6 && !i.is_multiple_of(3) {
            self.next_seg(false);
        }
    }

    /// Day, month, year: the order they are in.
    fn next_seg(&mut self, back: bool) {
        const ORDER: [usize; 9] = [2, 1, 0, 5, 4, 3, 6, 7, 8];
        let at = ORDER.iter().position(|s| *s == self.seg_on).unwrap_or(0);
        self.go_to_seg(ORDER[(at + if back { 8 } else { 1 }) % 9]);
    }

    fn go_to_seg(&mut self, i: usize) {
        self.seg_on = i;
        self.seg_typed.clear();
        // The 31st of February becomes the last once one is done with that date.
        for k in (0..2).filter(|k| *k != i / 3) {
            let d = self.date(k);
            self.set_date(k, d);
        }
    }

    fn draw_seg(&self, ui: &mut Ui<'_, '_>, r: Rect, i: usize, text: &str) {
        let on = self.focused && self.seg_on == i;
        ui.c.fill_round_rect(r, 7.0, Color::rgba(0, 0, 0, 0.25));
        let edge = match (on, ui.hot((SEG, i))) {
            (true, _) => ACCENT,
            (_, true) => Color::rgba(255, 255, 255, 0.2),
            _ => Color::rgba(255, 255, 255, 0.1),
        };
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 6.5, edge, 1.0);
        ui.hit(r, (SEG, i));
        ui.text(text, &self.fonts.number_c, r, TEXT);
    }

    fn draw_date(&self, ui: &mut Ui<'_, '_>, area: Rect, i: usize, label: &str) {
        let st = ui.st;
        let t = Rect::new(area.x, area.y, 160.0, 24.0);
        ui.text(label, &st.small, t, MUTED);
        let s = &self.seg[3 * i..];
        let y = area.y + 26.0;
        let w = area.w - 16.0;
        let (a, b, c) = (w * 0.2, w * 0.5, w * 0.3);
        self.draw_seg(
            ui,
            Rect::new(area.x, y, a, 38.0),
            3 * i + 2,
            &s[2].to_string(),
        );
        let month = dates::MONTHS[(s[1] - 1).clamp(0, 11) as usize];
        self.draw_seg(
            ui,
            Rect::new(area.x + a + 8.0, y, b, 38.0),
            3 * i + 1,
            month,
        );
        self.draw_seg(
            ui,
            Rect::new(area.x + a + b + 16.0, y, c, 38.0),
            3 * i,
            &s[0].to_string(),
        );
        let d = self.date(i);
        let info = format!("{}, week {}", d.weekday(), d.week());
        let r = Rect::new(area.x, y + 42.0, w - 60.0, 22.0);
        ui.text(&info, &st.small, r, MUTED);
        let r = Rect::new(area.right() - 60.0, area.y - 1.0, 60.0, 24.0);
        let col = ui.plate(r, 6.0, (TODAY, i), Kind::Flat(false));
        ui.text("Today", &st.small_c, r, col);
    }

    /// A line of an answer; a click copies it.
    fn draw_answer(&self, ui: &mut Ui<'_, '_>, r: Rect, i: usize, big: &str, small: &str) {
        let st = ui.st;
        ui.c.fill_round_rect(r, 10.0, CARD);
        ui.plate(r, 10.0, (COPY, i), Kind::Flat(false));
        let t = Rect::new(r.x + 14.0, r.y + 8.0, r.w - 28.0, 28.0);
        ui.text(big, &self.fonts.number, t, TEXT);
        let t = Rect::new(r.x + 14.0, r.y + 34.0, r.w - 28.0, 20.0);
        ui.text(small, &st.small, t, MUTED);
    }

    fn draw_dates(&self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let x = area.x + 4.0;
        let w = area.w - 8.0;
        let mut y = area.y;
        self.draw_date(ui, Rect::new(x, y, w, 0.0), 0, "From");
        y += 100.0;
        self.draw_date(ui, Rect::new(x, y, w, 0.0), 1, "To");
        y += 100.0;
        let (words, days) = self.dates_answer();
        self.draw_answer(ui, Rect::new(x, y, w, 62.0), 0, &words, &days);
        y += 84.0;
        ui.c.line((x, y), (x + w, y), BORDER.with_alpha(0.08), 1.0);
        y += 12.0;
        let t = Rect::new(x, y, 200.0, 24.0);
        ui.text("From the first date", &st.small, t, MUTED);
        let r = Rect::new(x + w - 84.0, y - 1.0, 84.0, 26.0);
        let label = if self.earlier { "Earlier" } else { "Later" };
        ui.button(r, label, SIGN, Kind::Normal);
        y += 34.0;
        let cell = (w - 16.0) / 3.0;
        for (k, name) in ["years", "months", "days"].into_iter().enumerate() {
            let r = Rect::new(x + k as f32 * (cell + 8.0), y, cell, 38.0);
            let n = self.seg[6 + k];
            let name = if n == 1 {
                &name[..name.len() - 1]
            } else {
                name
            };
            let s = format!("{n} {name}");
            self.draw_seg(ui, r, 6 + k, &s);
        }
        y += 50.0;
        let d = self.later();
        let small = format!("Week {}", d.week());
        self.draw_answer(ui, Rect::new(x, y, w, 62.0), 1, &d.long(), &small);
        if let Some(n) = &self.note {
            let r = Rect::new(x, y + 66.0, w, 24.0);
            ui.text(n, &st.small_c, r, MUTED);
        }
    }

    // --- Input ---

    fn current(&mut self) -> Option<&mut Field> {
        match self.mode {
            Mode::Dates => None,
            Mode::Units => Some(&mut self.amount),
            Mode::Statistics => Some(&mut self.stat),
            Mode::Graphs => self.graph.field(),
            _ => Some(&mut self.field),
        }
    }

    fn char(&mut self, c: char, cx: &mut Cx<'_>) {
        if self.mode == Mode::Dates {
            if c.is_ascii_digit() {
                self.type_seg(c);
            }
            return;
        }
        if c.is_control() {
            if matches!(c, '\u{8}' | '\u{7F}') && self.fresh && self.mode.sums() {
                return self.clear();
            }
            let pasted = c == '\u{16}';
            if pasted && self.fresh {
                self.field.clear();
            }
            let statistics = self.mode == Mode::Statistics;
            let Some(f) = self.current() else { return };
            if f.char(c, cx.win) {
                if pasted && !statistics {
                    let t = f.text.replace(['\u{202F}', '\u{A0}', ' '], "");
                    f.set(&pretty(&t));
                    f.to_end();
                }
                self.fresh = false;
                if self.mode.sums() {
                    self.update();
                }
                // Many numbers pasted at once go into the list at once.
                if pasted && statistics {
                    let (good, bad) = stats::numbers(&self.stat.text);
                    if good.len() + bad.len() > 1 {
                        let r = self.add_numbers(&good, &bad);
                        self.told(r);
                    }
                }
            }
            return;
        }
        let programmer = self.mode == Mode::Programmer;
        let s: &str = match c {
            '=' if self.mode == Mode::Statistics => {
                let r = self.add_number();
                return self.told(r);
            }
            '=' if self.mode != Mode::Graphs => return self.equals(),
            '*' => "×",
            '/' => "÷",
            '-' => "−",
            ',' => ".",
            '&' if programmer => " and ",
            '|' if programmer => " or ",
            '^' if programmer => " xor ",
            '~' if programmer => "not ",
            '<' if programmer => " << ",
            '>' if programmer => " >> ",
            '%' if programmer => " mod ",
            c if programmer && c.is_ascii_alphanumeric() => {
                let u = c.to_ascii_uppercase();
                if u.to_digit(self.base).is_none() {
                    return;
                }
                let mut b = [0; 4];
                let s = u.encode_utf8(&mut b).to_string();
                return self.insert(&s);
            }
            _ => "",
        };
        let mut b = [0; 4];
        let s = if s.is_empty() {
            c.encode_utf8(&mut b)
        } else {
            s
        };
        if self.mode == Mode::Graphs {
            self.graph.insert(s);
        } else if self.mode == Mode::Units {
            if c.is_ascii_digit() || "+-*/.,()^%".contains(c) {
                self.amount.insert(s);
            }
        } else if self.mode == Mode::Statistics {
            if c.is_ascii_digit() || "+-*/.,()^%eE ;".contains(c) {
                self.stat.insert(s);
                self.below = Ok(String::new());
            }
        } else {
            let s = s.to_string();
            self.insert(&s);
        }
    }

    fn key(&mut self, vk: u16, cx: &mut Cx<'_>) -> bool {
        let (ctrl, shift) = (cx.mods.ctrl, cx.mods.shift);
        if let Some(mode) = windows_mode(vk, cx.mods) {
            self.set_mode(mode);
            return true;
        }
        match vk {
            0x31..=0x37 if ctrl => self.set_mode(Mode::ALL[(vk - 0x31) as usize].0),
            0x48 if ctrl => {
                self.pane = Pane::History;
                self.show_history = !self.show_history;
            }
            k if (k == VK_UP.0 || k == VK_DOWN.0) && cx.mods.alt && !ctrl => {
                self.keep_on_top(cx, k == VK_UP.0);
            }
            0x43 if ctrl => {
                // Ctrl+C: part of the sum if that is selected, else the answer.
                let part = self.current().is_some_and(|f| f.has_selection());
                if !part && self.mode != Mode::Graphs && cx.copy(&self.answer()) {
                    self.say(cx, "Copied");
                    return true;
                }
                return false; // the character that follows does it
            }
            k if self.mode == Mode::Graphs => return self.graph.key(k, cx),
            0x4D if ctrl => self.memory('S'),
            0x52 if ctrl => self.memory('R'),
            0x50 if ctrl => self.memory('+'),
            0x51 if ctrl => self.memory('-'),
            0x4C if ctrl => self.memory('C'),
            0x78 => self.act(Act::Sign), // F9
            k if k == VK_ESCAPE.0 => {
                if self.show_history && cx.size.0 < WIDE {
                    self.show_history = false;
                } else if self.mode == Mode::Units {
                    self.amount.clear();
                } else if self.mode == Mode::Statistics {
                    self.stat.clear();
                } else if self.mode.sums() {
                    self.clear();
                }
            }
            k if k == VK_RETURN.0 => {
                if self.mode.sums() {
                    self.equals();
                } else if self.mode == Mode::Statistics {
                    let r = self.add_number();
                    self.told(r);
                }
            }
            k if self.mode == Mode::Dates => match k {
                k if k == VK_UP.0 => self.turn_seg(self.seg_on, 1),
                k if k == VK_DOWN.0 => self.turn_seg(self.seg_on, -1),
                k if k == VK_TAB.0 => self.next_seg(shift),
                k if k == VK_LEFT.0 => self.next_seg(true),
                k if k == VK_RIGHT.0 => self.next_seg(false),
                k if k == VK_BACK.0 => {
                    self.seg_typed.clear();
                    if self.seg_on >= 6 {
                        self.seg[self.seg_on] = 0;
                    }
                }
                _ => return false,
            },
            // The last sum again, to change it.
            k if k == VK_UP.0 && self.mode.sums() => {
                if let Some((sum, _)) = self.history.last().cloned() {
                    self.above.clear();
                    self.fresh = false;
                    self.field.set(&sum);
                    self.field.to_end();
                    self.update();
                }
            }
            k => {
                let Some(f) = self.current() else {
                    return false;
                };
                let (before, selected) = (f.text.len(), f.has_selection());
                if !f.key(k, cx) {
                    return false;
                }
                let changed = f.text.len() != before;
                // There was nothing to delete: what was typed last goes (CE).
                if k == VK_DELETE.0 && !changed && !selected && self.mode.sums() {
                    if self.fresh {
                        self.clear();
                        return true;
                    }
                    if self.mode != Mode::Programmer {
                        let left = without_number(&self.field.text).to_string();
                        self.field.set(&left);
                        self.field.to_end();
                        self.update();
                        return true;
                    }
                }
                self.fresh = false;
                if changed && self.mode.sums() {
                    self.update();
                }
            }
        }
        true
    }

    fn click(&mut self, id: Id, cx: &mut Cx<'_>) {
        match id {
            (KEY, i) => {
                let Some(&(_, act, _)) = self.keys.get(i) else {
                    return;
                };
                match (self.mode, act) {
                    (Mode::Units, Act::Type(s)) => self.amount.insert(s),
                    (Mode::Units, Act::Clear) => self.amount.clear(),
                    (Mode::Statistics, a) => {
                        let r = self.stat_act(a);
                        self.told(r);
                    }
                    _ => self.act(act),
                }
            }
            STAT_ADD => {
                let r = self.add_number();
                self.told(r);
            }
            (STAT_GONE, i) if i < self.stats.len() => {
                self.stats.remove(i);
            }
            (STAT_ROW, i) => {
                if let Some(v) = self.stats.get(i)
                    && cx.copy(&v.show(16))
                {
                    self.say(cx, "Copied");
                }
            }
            (STAT, i) => {
                let v = stats::summary(&self.stats).and_then(|s| s.lines().get(i)?.1);
                if let Some(v) = v
                    && cx.copy(&v.show(16))
                {
                    self.say(cx, "Copied");
                }
            }
            ON_TOP => self.keep_on_top(cx, !self.on_top),
            HISTORY => {
                self.pane = Pane::History;
                self.show_history = !self.show_history;
            }
            FORGET => match self.pane_shown() {
                Pane::History => self.history.clear(),
                Pane::Memory => self.memory.clear(),
            },
            (PANE, i) => {
                self.pane = if i == 0 { Pane::History } else { Pane::Memory };
                self.history_scroll = 0.0;
            }
            (MEM, 5) => {
                // Opens the memory list, or closes it.
                if self.pane == Pane::Memory {
                    self.show_history = !self.show_history;
                } else {
                    self.show_history = true;
                }
                self.pane = Pane::Memory;
                self.history_scroll = 0.0;
            }
            (MEM_ROW, i) => {
                self.memory_item(i, 0);
                if cx.size.0 < WIDE {
                    self.show_history = false;
                }
            }
            (MEM_DO, n) => self.memory_item(n / 4, n % 4),
            (PAST, usize::MAX) => {}
            (PAST, i) => {
                if let Some((sum, answer)) = self.history.get(i).cloned() {
                    if !self.mode.sums() || self.mode == Mode::Programmer {
                        self.set_mode(Mode::Standard);
                    }
                    self.field.set(&answer);
                    self.field.to_end();
                    self.carry = eval::eval(&sum, self.angle, self.ans)
                        .ok()
                        .filter(|(v, _)| pretty(&v.show(16)) == answer)
                        .map(|(v, _)| (answer, v));
                    self.above = format!("{sum} =");
                    self.fresh = true;
                    self.update();
                    if cx.size.0 < WIDE {
                        self.show_history = false;
                    }
                }
            }
            (MEM, i) => self.memory(['C', 'R', '+', '-', 'S'][i]),
            (BASE, i) => self.set_base([16, 10, 8, 2][i]),
            (BIT, b) => {
                let v = eval::unsigned(self.value, self.word) ^ (1 << b);
                let v = eval::wrap(i128::from(v), self.word);
                self.show_value(v);
            }
            (ROW, i) => {
                let k = &KINDS[self.kind];
                if let Ok((v, _)) = eval::eval(&self.amount.text, self.angle, Num::ZERO) {
                    let s = units::show(units::convert(v.f64(), &k.units[self.unit], &k.units[i]));
                    if cx.copy(&s) {
                        self.say(cx, "Copied");
                    }
                }
            }
            (USE, i) => {
                let k = &KINDS[self.kind];
                if let Ok((v, _)) = eval::eval(&self.amount.text, self.angle, Num::ZERO) {
                    let s = units::show(units::convert(v.f64(), &k.units[self.unit], &k.units[i]));
                    self.amount.set(&pretty(&s));
                }
                self.unit = i;
            }
            (TODAY, i) => {
                self.set_date(i, today());
                self.seg_typed.clear();
            }
            SIGN => self.earlier = !self.earlier,
            (COPY, i) => {
                let s = if i == 0 {
                    self.dates_answer().0
                } else {
                    self.later().long()
                };
                if cx.copy(&s) {
                    self.say(cx, "Copied");
                }
            }
            _ => {}
        }
    }
}

/// Digits in groups, from the right.
fn spaced(s: &str, every: usize) -> String {
    let (sign, s) = match s.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", s),
    };
    let mut out = String::from(sign);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(every) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

impl App for Calc {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let name = self.mode.name();
        let tw = ui.r.measure(&app::utf16(name), &self.fonts.title);
        let r = Rect::new(8.0, 5.0, tw + 64.0, TITLE_H - 10.0);
        ui.plate(r, 8.0, MODE, Kind::Flat(false));
        let g = Rect::new(r.x + 8.0, r.y, 20.0, r.h);
        ui.glyph('\u{E700}', &st.glyph, g, TEXT);
        let t = Rect::new(r.x + 38.0, r.y, tw + 4.0, r.h);
        ui.text(name, &self.fonts.title, t, TEXT);

        let wide = w >= WIDE && self.mode.sums();
        let mut x = w - crow_ui::caption::WIDTH - 40.0;
        if self.mode.sums() && !wide {
            let b = Rect::new(x, 5.0, 34.0, TITLE_H - 10.0);
            let on = self.show_history && self.pane_shown() == Pane::History;
            ui.icon(b, '\u{E81C}', HISTORY, Kind::Flat(on));
            x -= 38.0;
        }
        // Keep on top (Alt+Up, and Alt+Down no more, as Windows' keys are).
        let b = Rect::new(x, 5.0, 34.0, TITLE_H - 10.0);
        ui.icon(b, '\u{E718}', ON_TOP, Kind::Flat(self.on_top));
        let side = if wide { HISTORY_W + M } else { 0.0 };
        let area = Rect::new(M, TITLE_H + 4.0, w - 2.0 * M - side, h - TITLE_H - 4.0 - M);
        match self.mode {
            Mode::Dates => self.draw_dates(ui, area),
            Mode::Units => self.draw_units(ui, area),
            Mode::Graphs => self.graph.draw(ui, area),
            Mode::Statistics => self.draw_stats(ui, area),
            _ => self.draw_sums(ui, area),
        }
        if wide {
            let r = Rect::new(w - M - HISTORY_W, TITLE_H + 4.0, HISTORY_W, area.h);
            self.draw_history(ui, r, false);
        } else if self.show_history && self.mode.sums() {
            let r = Rect::new(M, TITLE_H + 136.0, w - 2.0 * M, h - TITLE_H - 136.0 - M);
            self.draw_history(ui, r, true);
        }
    }

    fn cursor(&self, _x: f32, _y: f32, over: Option<Id>) -> Cursor {
        if self.mode == Mode::Graphs {
            return self.graph.cursor(over);
        }
        match over {
            Some(INPUT) => Cursor::Text,
            _ => Cursor::Arrow,
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        if self.mode == Mode::Graphs && self.graph.on(&ev, cx) {
            return true;
        }
        match ev {
            Ev::Start => {
                if cx.win.is_some() {
                    cx.title("Calculator");
                }
            }
            Ev::Down {
                x,
                y,
                id,
                button: Button::Left,
                clicks,
            } => match id {
                Some(INPUT) => {
                    self.fresh = false;
                    let Calc {
                        mode,
                        field,
                        amount,
                        stat,
                        fonts,
                        input,
                        ..
                    } = self;
                    let (f, i) = match mode {
                        Mode::Units => (amount, 0),
                        Mode::Statistics => (stat, 2),
                        _ => (field, *input),
                    };
                    f.press_in(x, clicks, cx, &fonts.big[i]);
                }
                Some(MODE) => {
                    let v = Mode::ALL
                        .iter()
                        .enumerate()
                        .map(|(i, (_, name, glyph))| Entry::Item {
                            id: PICK_MODE + i,
                            glyph: *glyph,
                            label: format!("{name}\tCtrl+{}", i + 1),
                            danger: false,
                        })
                        .collect();
                    cx.menu(v, (8.0, TITLE_H - 2.0));
                }
                Some(KIND) => {
                    let v = KINDS
                        .iter()
                        .enumerate()
                        .map(|(i, k)| Entry::Item {
                            id: PICK_KIND + i,
                            glyph: k.glyph,
                            label: k.name.into(),
                            danger: false,
                        })
                        .collect();
                    cx.menu(v, (x, y));
                }
                Some(UNIT) => {
                    let v = KINDS[self.kind]
                        .units
                        .iter()
                        .enumerate()
                        .map(|(i, u)| Entry::Rich {
                            id: PICK_UNIT + i,
                            glyph: ' ',
                            picture: None,
                            label: format!("{}\t{}", u.name, u.short),
                            checked: i == self.unit,
                            enabled: true,
                        })
                        .collect();
                    cx.menu(v, (x, y));
                }
                Some((SEG, i)) => self.go_to_seg(i),
                _ => return false,
            },
            // A line of the history, or of memory: copy it, or take it away (Windows 10's menu).
            Ev::Down {
                x,
                y,
                id: Some((list @ (PAST | MEM_ROW), i)),
                button: Button::Right,
                ..
            } if i != usize::MAX => {
                let pane = if list == PAST {
                    Pane::History
                } else {
                    Pane::Memory
                };
                self.menu_for = Some((pane, i));
                let item = |k: usize, glyph: char, label: &str| Entry::Item {
                    id: PICK_ITEM + k,
                    glyph,
                    label: label.into(),
                    danger: false,
                };
                let mut v = vec![item(0, '\u{E8C8}', "Copy")];
                if pane == Pane::History {
                    v.push(item(1, '\u{E8C8}', "Copy with the sum"));
                }
                v.push(item(2, '\u{E74D}', "Delete"));
                cx.menu(v, (x, y));
            }
            Ev::Down { .. } => return false,
            Ev::Move { x, .. } if self.mode != Mode::Graphs => {
                let Calc {
                    mode,
                    field,
                    amount,
                    stat,
                    ..
                } = self;
                let f = match mode {
                    Mode::Units => amount,
                    Mode::Statistics => stat,
                    _ => field,
                };
                return f.moved(x, cx);
            }
            Ev::Up { .. } | Ev::Leave => {
                self.field.release();
                self.amount.release();
                self.stat.release();
                return false;
            }
            Ev::Click(id) => self.click(id, cx),
            Ev::Wheel { x, notches, .. } => {
                if let Some((SEG, i)) = cx_over(self, cx) {
                    self.turn_seg(i, notches.signum() as i32);
                } else if self.mode == Mode::Units {
                    self.rows_scroll -= crow_win32::wheel::by(notches, 60.0, cx.size.1 - 200.0);
                } else if self.mode == Mode::Statistics {
                    self.stat_scroll -= crow_win32::wheel::by(notches, 84.0, cx.size.1 - 400.0);
                } else if x > cx.size.0 - HISTORY_W || self.show_history {
                    self.history_scroll -= crow_win32::wheel::by(notches, 60.0, cx.size.1 - 200.0);
                }
            }
            Ev::Picked(i) => match i {
                _ if i >= PICK_ITEM => {
                    if let Some(said) = self.item_picked(i - PICK_ITEM, cx) {
                        self.say(cx, said);
                    }
                }
                _ if i >= PICK_UNIT => self.unit = i - PICK_UNIT,
                _ if i >= PICK_KIND => {
                    self.kind = i - PICK_KIND;
                    self.unit = 0;
                    self.rows_scroll = 0.0;
                }
                _ => self.set_mode(Mode::ALL[(i - PICK_MODE).min(Mode::ALL.len() - 1)].0),
            },
            Ev::Key(vk) => return self.key(vk, cx),
            Ev::Char(c) => self.char(c, cx),
            Ev::Focus(on) => self.focused = on,
            Ev::Timer(T_NOTE) => {
                cx.stop(T_NOTE);
                self.note = None;
            }
            Ev::Close => {
                self.save();
                return false;
            }
            _ => return false,
        }
        true
    }
}

/// The date box the mouse is over.
fn cx_over(c: &Calc, cx: &Cx<'_>) -> Option<Id> {
    (c.mode == Mode::Dates).then_some(cx.hover).flatten()
}

fn options() -> app::Options {
    app::Options {
        class: CLASS,
        title: "Calculator".into(),
        size: SIZE,
        min: (340.0, 560.0),
        caption: TITLE_H,
        backend: Backend::Software,
    }
}

fn snapshot(out: &str, c: &mut Calc, r: &Renderer, args: &[String]) -> crow_win32::Result<()> {
    let wide = std::env::var_os("CROWSHELL_SNAPSHOT_WIDE").is_some();
    let size = if wide { (760.0, SIZE.1) } else { SIZE };
    let at = std::env::var("CROWSHELL_SNAPSHOT_AT").ok();
    app::snapshot(out, size, r, c, |d| {
        for a in args {
            if let Some(m) = Mode::by_name(a) {
                d.app.set_mode(m);
                let _ = d.draw();
            } else if a == "+" && matches!(d.app.mode, Mode::Graphs | Mode::Statistics) {
                d.tell(Ev::Key(VK_RETURN.0));
            } else if a == "hex" {
                d.app.set_base(16);
            } else if let Some(k) = ["MC", "MR", "M+", "M-", "MS"].iter().position(|m| m == a) {
                d.app.memory(['C', 'R', '+', '-', 'S'][k]);
            } else if a == "ontop" {
                d.app.on_top = true;
            } else if a == "memory" {
                d.app.pane = Pane::Memory;
                d.app.show_history = true;
            } else {
                d.type_text(a);
            }
        }
        // The mouse in the graph.
        if let Some((x, y)) = at.as_deref().and_then(|a| a.split_once(',')) {
            let _ = d.draw();
            d.hover = Some(graph::PLOT);
            let at = |s: &str| s.parse().unwrap_or(0.0);
            d.tell(Ev::Move { x: at(x), y: at(y) });
        }
    })
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let go = || {
        let r = Renderer::new()?;
        let mut c = Calc::new(&r)?;
        if let Some(out) = shot {
            return snapshot(&out, &mut c, &r, &args);
        }
        if let Some(p) = Calc::file() {
            c.read_kept(&p);
        }
        if let Some(m) = args.first().and_then(|a| Mode::by_name(a)) {
            c.mode = m;
        }
        app::run(options(), r, c)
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

    #[test]
    fn windows_keys_choose_the_kind() {
        let (alt, ctrl) = (
            app::Mods {
                alt: true,
                ..Default::default()
            },
            app::Mods {
                ctrl: true,
                ..Default::default()
            },
        );
        let kinds = [0x31, 0x32, 0x33, 0x34, 0x35].map(|vk| windows_mode(vk, alt));
        let want = [
            Mode::Standard,
            Mode::Scientific,
            Mode::Graphs,
            Mode::Programmer,
            Mode::Dates,
        ];
        assert_eq!(kinds, want.map(Some));
        assert_eq!(windows_mode(0x62, alt), Some(Mode::Scientific));
        assert_eq!(windows_mode(0x45, ctrl), Some(Mode::Dates));
        assert_eq!(windows_mode(0x55, ctrl), Some(Mode::Units));
        // Ctrl and a number stay what they were; Alt+6 and plain keys are nothing of this.
        assert_eq!(windows_mode(0x31, ctrl), None);
        assert_eq!(windows_mode(0x36, alt), None);
        assert_eq!(windows_mode(0x45, app::Mods::default()), None);
    }

    fn calc() -> Calc {
        let _com = crow_win32::com::init_sta();
        Calc::new(&Renderer::new().unwrap()).unwrap()
    }

    /// The history is not lost to a file another program holds when Calculator starts, nor
    /// to a damaged letter in it.
    #[test]
    fn what_was_kept_is_not_lost() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("crow-calc-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("calculator");
        let mut c = calc();
        type_in(&mut c, "2*21=");
        c.save_to(&f);
        let mut b = std::fs::read(&f).unwrap();
        b.extend(b"past=\xC3\t1\n");
        std::fs::write(&f, &b).unwrap();
        let mut back = calc();
        back.read_kept(&f);
        assert!(
            back.history.iter().any(|(_, r)| r == "42"),
            "{:?}",
            back.history
        );
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&f)
            .unwrap();
        let mut other = calc();
        other.read_kept(&f);
        drop(held);
        type_in(&mut other, "1+1=");
        other.save_to(&f);
        assert_eq!(std::fs::read(&f).unwrap(), b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn type_in(c: &mut Calc, s: &str) {
        let mut k = |ch| match ch {
            '=' => c.equals(),
            '*' => c.insert("×"),
            '/' => c.insert("÷"),
            '-' => c.insert("−"),
            ch => c.insert(&ch.to_string()),
        };
        s.chars().for_each(&mut k);
    }

    #[test]
    fn goes_on_from_an_answer() {
        let mut c = calc();
        type_in(&mut c, "1/3=");
        assert_eq!(c.field.text, "0.3333333333333333");
        type_in(&mut c, "*3=");
        assert_eq!(c.field.text, "1"); // not 0.9999999999999999
        type_in(&mut c, "7+1=");
        assert_eq!(c.field.text, "8"); // a digit starts a new sum
        type_in(&mut c, "-10=");
        assert_eq!(c.field.text, "−2");
        type_in(&mut c, "²=");
        assert_eq!(c.field.text, "4"); // of the answer, sign included
        assert_eq!(c.history.len(), 5);
        assert_eq!(c.history[4], ("−2²".into(), "4".into()));
    }

    #[test]
    fn the_last_step_again() {
        let mut c = calc();
        type_in(&mut c, "5+3===");
        assert_eq!(c.field.text, "14");
        type_in(&mut c, "*2==");
        assert_eq!(c.field.text, "56");
        // A number alone has no step, nor is there one of a sum before it.
        type_in(&mut c, "7==");
        assert_eq!(c.field.text, "7");
        assert_eq!(last_step("2×(1+3)"), Some("×(1+3)"));
        assert_eq!(last_step("2×−3"), Some("×−3"));
        assert_eq!(
            (last_step("−3"), last_step("1E−5"), last_step("(1+2")),
            (None, None, None)
        );
        assert_eq!(without_number("12×3.5"), "12×");
        c.clear();
        type_in(&mut c, "9=");
        assert_eq!(c.field.text, "9");
    }

    #[test]
    fn keys_on_the_screen() {
        let mut c = calc();
        type_in(&mut c, "4=");
        assert!(c.history.is_empty()); // nothing was worked out
        c.act(Act::Over);
        c.equals();
        assert_eq!(c.field.text, "0.25");
        c.act(Act::Sign);
        assert_eq!(c.field.text, "−0.25");
        c.act(Act::Sign);
        assert_eq!(c.field.text, "0.25");
        c.clear();
        type_in(&mut c, "2+3");
        c.act(Act::Sign);
        assert_eq!(c.field.text, "−(2+3)");
        c.memory('S');
        c.memory('+');
        assert_eq!(c.memory[0].show(16), "-10");
        c.clear();
        type_in(&mut c, "1/0=");
        assert_eq!(c.below, Err("Can't divide by zero"));
        // Memory never holds what no number can be.
        c.clear();
        type_in(&mut c, "1E308=");
        c.memory('S');
        c.memory('+');
        assert_eq!(c.below, Err("Too large"));
        c.memory('-');
        c.memory('-');
        assert_eq!(c.memory[0].show(16), "-1e+308");
    }

    #[test]
    fn statistics() {
        let mut c = calc();
        c.set_mode(Mode::Statistics);
        for n in ["2", "4", "4", "4", "5", "5", "7", "2×4.5"] {
            c.stat.insert(n);
            assert_eq!(c.add_number(), Ok(()));
        }
        assert!(c.stat.text.is_empty());
        assert_eq!(c.stats.last().unwrap().show(16), "9");
        let s = stats::summary(&c.stats).unwrap();
        assert_eq!(
            (s.mean.show(16), s.deviation.unwrap().show(16)),
            ("5".into(), "2".into())
        );
        assert!(c.answer().starts_with("Count n\t8\r\nSum Σx\t40\r\n"));
        // What is not finished stays; many at once go in, what is no number stays.
        c.stat.insert("3+");
        assert_eq!(c.add_number(), Err("Something is missing"));
        assert_eq!(c.stat.text, "3+");
        c.stat.set("1 2,5 x");
        assert_eq!(c.add_number(), Err("Not all of it was a number"));
        assert_eq!((c.stats.len(), c.stat.text.as_str()), (10, "x"));
        // Kept and back; the keys on the screen.
        let mut d = calc();
        d.load(&c.to_text());
        assert_eq!(d.stats.len(), 10);
        assert_eq!(d.stats[9].show(16), "2.5");
        assert_eq!(c.stat_act(Act::ClearAll), Ok(()));
        assert!(c.stats.is_empty());
        assert_eq!(Mode::by_name("statistics"), Some(Mode::Statistics));
    }

    #[test]
    fn lines_have_a_menu() {
        let _com = crow_win32::com::init_sta(); // the picture is written by WIC
        let mut c = calc();
        type_in(&mut c, "1+1=");
        type_in(&mut c, "2*3=");
        c.memory('S');
        let r = Renderer::new().unwrap();
        let out = std::env::temp_dir().join(format!("crow-calc-menu-{}.png", std::process::id()));
        app::snapshot(out.to_str().unwrap(), SIZE, &r, &mut c, |d| {
            let down = |id| Ev::Down {
                x: 10.0,
                y: 10.0,
                id: Some(id),
                button: Button::Right,
                clicks: 1,
            };
            let (_, menu) = d.tell_asking(down((PAST, 0)));
            assert_eq!(menu.map(|m| m.len()), Some(3));
            d.tell(Ev::Picked(PICK_ITEM + 2));
            let (_, menu) = d.tell_asking(down((MEM_ROW, 0)));
            assert_eq!(menu.map(|m| m.len()), Some(2));
            d.tell(Ev::Picked(PICK_ITEM + 2));
            // The overlay itself has none.
            let (_, menu) = d.tell_asking(down((PAST, usize::MAX)));
            assert!(menu.is_none());
        })
        .unwrap();
        let _ = std::fs::remove_file(&out);
        assert_eq!(c.history, [("2×3".into(), "6".into())]);
        assert!(c.memory.is_empty());
    }

    #[test]
    fn memory_is_a_list() {
        let mut c = calc();
        // M+ with nothing in memory keeps a new number, as MS does.
        type_in(&mut c, "4=");
        c.memory('+');
        type_in(&mut c, "1/3=");
        c.memory('S');
        type_in(&mut c, "2=");
        c.memory('S');
        let shown = |c: &Calc| c.memory.iter().map(|m| m.show(16)).collect::<Vec<_>>();
        assert_eq!(shown(&c), ["2", "0.3333333333333333", "4"]);
        // M+ and M− change the newest; MR recalls it.
        type_in(&mut c, "3=");
        c.memory('+');
        assert_eq!(shown(&c)[0], "5");
        c.memory('R');
        assert_eq!(c.field.text, "5");
        // One of them alone: the third is added to three times and is one.
        c.clear();
        type_in(&mut c, "1/3=");
        c.memory_item(1, 2);
        c.memory_item(1, 2);
        assert_eq!(shown(&c)[1], "1");
        c.memory_item(1, 3);
        c.memory_item(2, 1);
        assert_eq!(shown(&c), ["5", "0.6666666666666667"]);
        c.clear();
        c.memory_item(1, 0);
        assert_eq!(c.field.text, "0.6666666666666667");
        // Kept and back, exactly.
        let mut d = calc();
        d.load(&c.to_text());
        assert_eq!(shown(&d), shown(&c));
        d.memory[1] = d.memory[1].mul(Num::int(3));
        assert_eq!(d.memory[1].show(16), "2");
        c.memory('C');
        assert!(c.memory.is_empty());
        for _ in 0..MEMORY + 5 {
            c.memory('S');
        }
        assert_eq!(c.memory.len(), MEMORY);
    }

    #[test]
    fn programmers() {
        let mut c = calc();
        c.set_mode(Mode::Programmer);
        c.insert("255");
        c.set_base(16);
        assert_eq!(c.field.text, "FF");
        c.insert(" and ");
        c.insert("F");
        c.equals();
        assert_eq!((c.field.text.as_str(), c.value), ("F", 15));
        c.word = 16;
        c.act(Act::Word); // 8
        c.show_value(-1);
        c.set_base(2);
        assert_eq!(c.field.text, "11111111");
        c.set_base(10);
        assert_eq!(c.field.text, "−1");
        assert_eq!(spaced("FFFF0", 4), "F FFF0");
    }

    #[test]
    fn dates_are_typed() {
        let mut c = calc();
        c.mode = Mode::Dates;
        c.set_date(
            0,
            Date {
                y: 2026,
                m: 1,
                d: 5,
            },
        );
        c.seg_on = 2;
        for ch in "31022024".chars() {
            c.type_seg(ch);
        }
        assert_eq!(
            c.date(0),
            Date {
                y: 2024,
                m: 2,
                d: 29
            }
        );
        c.seg[6..9].copy_from_slice(&[1, 0, 1]);
        assert_eq!(
            c.later(),
            Date {
                y: 2025,
                m: 3,
                d: 1
            }
        );
    }

    #[test]
    fn comes_back() {
        let mut c = calc();
        type_in(&mut c, "2*3=");
        c.angle = Angle::Radians;
        c.mode = Mode::Units;
        c.word = 8;
        let mut d = calc();
        d.load(&c.to_text());
        assert_eq!((d.mode, d.angle, d.word), (Mode::Units, Angle::Radians, 8));
        assert_eq!(d.history, [("2×3".into(), "6".into())]);
    }
}
