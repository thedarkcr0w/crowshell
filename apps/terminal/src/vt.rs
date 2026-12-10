//! The terminal model: a VT parser and the screen grid it draws into (pure; unit tested).
//!
//! It follows xterm (<https://invisible-island.net/xterm/ctlseqs/ctlseqs.html>) as far as
//! programs on Windows use it. What arrives is either what ConPTY paints of its own screen, or
//! (from the console hosts that hand programs over to us) what programs wrote themselves, so
//! both must work. Lines scrolled off the main screen go to the scrollback. Questions are
//! answered through [`Term::take_responses`]. Sequences it does not know are consumed and
//! ignored.

mod cells;
mod parse;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};

use crate::widths;

pub use cells::*;
pub use parse::folder_of_url as path_of_url;

pub const SCROLLBACK: usize = 10_000;

pub type Rgb = (u8, u8, u8);

/// The colors programs get when they don't choose any, and what is told to those that ask.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Colors {
    pub ansi: [Rgb; 16],
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
}

impl Colors {
    /// One of the 256: the 16, a cube of 6×6×6, and grays.
    pub fn indexed(&self, i: u8) -> Rgb {
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let i = i - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                (level(i / 36), level(i / 6 % 6), level(i % 6))
            }
            _ => {
                let g = 8 + (i - 232) * 10;
                (g, g, g)
            }
        }
    }
}

/// CrowShell's own colors (Lucent hues on dark glass).
impl Default for Colors {
    fn default() -> Self {
        Self {
            ansi: [
                (44, 44, 50),
                (255, 95, 87),
                (48, 209, 88),
                (255, 214, 10),
                (10, 132, 255),
                (191, 90, 242),
                (100, 210, 255),
                (214, 214, 222),
                (118, 118, 128),
                (255, 133, 125),
                (110, 230, 140),
                (255, 230, 110),
                (94, 172, 255),
                (218, 143, 255),
                (152, 230, 255),
                (250, 250, 252),
            ],
            fg: (236, 236, 242),
            bg: (20, 20, 24),
            cursor: (10, 132, 255),
        }
    }
}

/// What the mouse is told to programs of.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, PartialOrd, Ord)]
pub enum Mouse {
    #[default]
    Off,
    /// Only presses (X10).
    Presses,
    /// Presses and releases.
    Buttons,
    /// And moving with a button down.
    Drags,
    /// And moving.
    Moves,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Shape {
    /// As the user likes it.
    #[default]
    Own,
    Block,
    Underline,
    Bar,
}

/// What programs turn on and off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Modes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    pub focus: bool,
    pub mouse: Mouse,
    /// Mouse reports as CSI < ... M (the old form has no room past column 223).
    pub sgr_mouse: bool,
    /// The wheel moves the cursor of full-screen programs.
    pub alternate_scroll: bool,
    /// Keys as ConPTY wants them: every key event with all there is to it.
    pub win32_input: bool,
    pub cursor_visible: bool,
    pub shape: Shape,
    /// What the program says about blinking.
    pub blink: Option<bool>,
    /// The program is in the middle of a frame: don't show it yet.
    pub sync: bool,
    /// Light and dark exchanged.
    pub reverse: bool,
    origin: bool,
    wrap: bool,
    insert: bool,
    newline: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            app_cursor: false,
            app_keypad: false,
            bracketed_paste: false,
            focus: false,
            mouse: Mouse::Off,
            sgr_mouse: false,
            alternate_scroll: true,
            win32_input: false,
            cursor_visible: true,
            shape: Shape::Own,
            blink: None,
            sync: false,
            reverse: false,
            origin: false,
            wrap: true,
            insert: false,
            newline: false,
        }
    }
}

/// What a program is getting done (OSC 9;4).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Progress {
    #[default]
    None,
    /// Percent.
    Done(u8),
    Failed,
    /// It does not say how far it is.
    Busy,
}

/// What a cell has that few cells have.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Extra {
    /// Where a click goes, and what tells it from another link to the same place.
    pub link: Option<(String, String)>,
    /// The underline's color.
    pub under: Color,
}

/// What DECSC remembers.
#[derive(Clone, Copy, Debug)]
struct Saved {
    cursor: (usize, usize),
    attr: Attr,
    wrap_pending: bool,
    origin: bool,
    lines: [bool; 2],
    shift: usize,
}

/// Characters that stand for several ([`Term::clusters`]): the end of the last private plane.
const CLUSTER: u32 = 0x10_F000;
const CLUSTERS: usize = 0xFF0;
/// Kinds of links and underline colors kept, beyond which there are none.
const EXTRAS: usize = 4096;
/// The place of one that no cell has any more.
const NO_EXTRA: Extra = Extra {
    link: None,
    under: Color::Default,
};

pub struct Term {
    cols: usize,
    rows: usize,
    screen: Vec<Vec<Cell>>,
    /// The main screen, kept while the alternate screen is shown.
    main: Option<Vec<Vec<Cell>>>,
    scrollback: VecDeque<Line>,
    limit: usize,
    /// Lines that are gone from the scrollback's start: lines keep their numbers.
    gone: usize,
    /// (row, col)
    pub cursor: (usize, usize),
    /// Of the main and the alternate screen.
    saved: [Option<Saved>; 2],
    attr: Attr,
    wrap_pending: bool,
    top: usize,
    bottom: usize,
    pub modes: Modes,
    tabs: Vec<bool>,
    /// The G0 and G1 sets are DEC's lines, and which of them is in use.
    lines: [bool; 2],
    shift: usize,
    pub title: Option<String>,
    titles: Vec<Option<String>>,
    /// The folder the shell says it is in.
    pub folder: Option<String>,
    pub progress: Progress,
    pub colors: Colors,
    /// The colors the program set.
    changed_colors: HashMap<ColorSlot, Rgb>,
    extras: Vec<Extra>,
    clusters: Vec<String>,
    /// How often there was no room for another of either.
    missed: usize,
    /// Marks join the character before them, as in the newer console hosts; otherwise they
    /// have cells of their own, as ConPTY has them.
    pub joining: bool,
    /// A resize that comes in the output (CSI 8 t) is done: ConPTY says so right before it
    /// paints its screen in that size.
    pub follow_size: bool,
    pub resized: bool,
    /// The size changed a moment ago: what ConPTY painted for the one before may still come,
    /// with more lines than there are now. Those are no news.
    pub settling: bool,
    /// Such a painting began.
    painting: bool,
    /// The bell rang.
    pub bell: bool,
    /// Text the program put on the clipboard (OSC 52).
    pub clipboard: Option<String>,
    responses: Vec<u8>,
    /// What REP repeats: the character right before it.
    last_char: Option<char>,
    parser: parse::Parser,
    /// Lines pushed to the scrollback since the last [`Term::take_scrolled`].
    scrolled: usize,
    /// The first and last line of the screen that changed since [`Term::take_changed`].
    changed: Option<(usize, usize)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum ColorSlot {
    Index(u8),
    Fg,
    Bg,
    Cursor,
}

fn every_eighth(cols: usize) -> Vec<bool> {
    (0..cols).map(|c| c % 8 == 0).collect()
}

impl Term {
    pub fn new(cols: usize, rows: usize) -> Self {
        let (cols, rows) = (cols.max(2), rows.max(1));
        Self {
            cols,
            rows,
            screen: vec![vec![Cell::default(); cols]; rows],
            main: None,
            scrollback: VecDeque::new(),
            limit: SCROLLBACK,
            gone: 0,
            cursor: (0, 0),
            saved: [None; 2],
            attr: Attr::default(),
            wrap_pending: false,
            top: 0,
            bottom: rows - 1,
            modes: Modes::default(),
            tabs: every_eighth(cols),
            lines: [false; 2],
            shift: 0,
            title: None,
            titles: Vec::new(),
            folder: None,
            progress: Progress::None,
            colors: Colors::default(),
            changed_colors: HashMap::new(),
            extras: Vec::new(),
            clusters: Vec::new(),
            missed: 0,
            joining: false,
            follow_size: false,
            resized: false,
            settling: false,
            painting: false,
            bell: false,
            clipboard: None,
            responses: Vec::new(),
            last_char: None,
            parser: parse::Parser::default(),
            scrolled: 0,
            changed: Some((0, rows - 1)),
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    /// How many lines are kept.
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit.max(1);
        while self.scrollback.len() > self.limit {
            self.scrollback.pop_front();
            self.gone += 1;
        }
    }

    /// The lines of the screen (first, last) that changed since this was last asked.
    pub fn take_changed(&mut self) -> Option<(usize, usize)> {
        self.changed.take()
    }

    fn touch(&mut self, from: usize, to: usize) {
        let (a, b) = self.changed.unwrap_or((from, to));
        self.changed = Some((a.min(from), b.max(to)));
    }

    fn touch_all(&mut self) {
        self.touch(0, self.rows - 1);
    }

    /// A line of the screen, to be changed. (Everything that writes to the screen goes through
    /// this or calls [`Term::touch`].)
    fn line_mut(&mut self, r: usize) -> &mut Vec<Cell> {
        self.touch(r, r);
        &mut self.screen[r]
    }

    pub fn alt_screen(&self) -> bool {
        self.main.is_some()
    }

    /// Replies the program asked for (cursor position, device attributes); write them back.
    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.responses)
    }

    fn reply(&mut self, s: &str) {
        self.responses.extend_from_slice(s.as_bytes());
    }

    pub fn take_scrolled(&mut self) -> usize {
        std::mem::take(&mut self.scrolled)
    }

    // --- Lines --------------------------------------------------------------------------------

    /// How far one can scroll back.
    pub fn back(&self) -> usize {
        self.scrollback.len()
    }

    /// The number of the oldest line there is. Lines keep their numbers while they move up
    /// the scrollback, until the window's width changes.
    pub fn first_line(&self) -> usize {
        self.gone
    }

    /// The number of the screen's first line.
    pub fn screen_line(&self) -> usize {
        self.gone + self.scrollback.len()
    }

    /// The number after the last line's.
    pub fn end_line(&self) -> usize {
        self.screen_line() + self.rows
    }

    /// Line `y` of the view scrolled back by `offset` lines (0: the live screen). Blank cells
    /// at its end may be missing.
    pub fn view_line(&self, y: usize, offset: usize) -> Cow<'_, [Cell]> {
        self.line(self.screen_line().saturating_sub(offset) + y)
    }

    /// Line number `n`.
    pub fn line(&self, n: usize) -> Cow<'_, [Cell]> {
        let i = n.wrapping_sub(self.gone);
        match self.scrollback.get(i) {
            Some(l) => Cow::Owned(l.cells()),
            None => {
                let line = self.screen.get(i.wrapping_sub(self.scrollback.len()));
                Cow::Borrowed(line.map_or(&[], Vec::as_slice))
            }
        }
    }

    /// Line `n` goes on in the next one.
    pub fn soft(&self, n: usize) -> bool {
        let i = n.wrapping_sub(self.gone);
        match self.scrollback.get(i) {
            Some(l) => l.soft(),
            None => {
                let line = self.screen.get(i.wrapping_sub(self.scrollback.len()));
                line.and_then(|l| l.last()).is_some_and(Cell::soft)
            }
        }
    }

    /// [`PROMPT`] and [`OUTPUT`] of line `n`.
    pub fn marks(&self, n: usize) -> u8 {
        let i = n.wrapping_sub(self.gone);
        match self.scrollback.get(i) {
            Some(l) => l.marks(),
            None => {
                let line = self.screen.get(i.wrapping_sub(self.scrollback.len()));
                line.and_then(|l| l.first()).map_or(0, |c| c.bits & MARKS)
            }
        }
    }

    /// What a cell's character stands for.
    pub fn cluster(&self, ch: char) -> Option<&str> {
        let i = (ch as u32).checked_sub(CLUSTER)?;
        self.clusters.get(i as usize).map(String::as_str)
    }

    fn push_char(&self, out: &mut String, ch: char) {
        match self.cluster(ch) {
            Some(s) => out.push_str(s),
            None => out.push(ch),
        }
    }

    /// Characters of line `n` (no second halves), and the cell each is in.
    pub fn letters(&self, n: usize) -> Vec<(char, usize)> {
        self.line(n)
            .iter()
            .enumerate()
            .filter(|(_, c)| c.wide != 2)
            .map(|(i, c)| (c.ch, i))
            .collect()
    }

    /// The text from (line, column) to (line, column) inclusive; blanks at the ends of lines
    /// are dropped, lines that were wrapped are put together, and others joined with CRLF.
    pub fn text(&self, from: (usize, usize), to: (usize, usize)) -> String {
        let (a, b) = if from <= to { (from, to) } else { (to, from) };
        let last = self.end_line() - 1;
        let b = if b.0 > last {
            (last, usize::MAX - 1)
        } else {
            b
        };
        let mut out = String::new();
        for n in a.0.max(self.gone)..=b.0 {
            let cells = self.line(n);
            let start = if n == a.0 { a.1 } else { 0 };
            let end = match n == b.0 {
                true => (b.1 + 1).min(cells.len()),
                false => cells.len(),
            };
            let goes_on = n != b.0 && cells.last().is_some_and(Cell::soft);
            let mut s = String::new();
            for c in cells.get(start..end.max(start)).unwrap_or(&[]) {
                if c.wide != 2 {
                    self.push_char(&mut s, c.ch);
                }
            }
            if !goes_on {
                s.truncate(s.trim_end().len());
            }
            out.push_str(&s);
            if n != b.0 && !goes_on {
                out.push_str("\r\n");
            }
        }
        out
    }

    /// The text of a rectangle: columns `a.1` to `b.1` of lines `a.0` to `b.0`.
    pub fn block(&self, from: (usize, usize), to: (usize, usize)) -> String {
        let lines = from.0.min(to.0)..=from.0.max(to.0);
        let (l, r) = (from.1.min(to.1), from.1.max(to.1));
        let text = lines.map(|n| {
            let cells = self.line(n);
            let mut s = String::new();
            for c in cells.iter().take(r + 1).skip(l).filter(|c| c.wide != 2) {
                self.push_char(&mut s, c.ch);
            }
            s.truncate(s.trim_end().len());
            s
        });
        text.collect::<Vec<_>>().join("\r\n")
    }

    /// All there is, from the oldest line; blank lines at the end are dropped.
    pub fn everything(&self) -> String {
        let mut s = self.text((self.gone, 0), (self.end_line() - 1, usize::MAX - 1));
        s.truncate(s.trim_end().len());
        s
    }

    /// What tells a cell apart that few have.
    pub fn extra(&self, attr: Attr) -> Option<&Extra> {
        self.extras.get((attr.extra as usize).checked_sub(1)?)
    }

    pub fn link(&self, attr: Attr) -> Option<&str> {
        let e = self.extra(attr)?;
        e.link.as_ref().map(|l| l.1.as_str())
    }

    fn set_extra(&mut self, e: Extra) {
        if e.link.is_none() && e.under == Color::Default {
            self.attr.extra = 0;
            return;
        }
        let i = match self.extras.iter().rposition(|x| *x == e) {
            Some(i) => i,
            None if self.extras.len() < EXTRAS => {
                self.extras.push(e);
                self.extras.len() - 1
            }
            None => {
                if !self.extras.contains(&NO_EXTRA) {
                    self.sweep();
                }
                let Some(i) = self.extras.iter().position(|x| *x == NO_EXTRA) else {
                    self.attr.extra = 0;
                    return;
                };
                self.extras[i] = e;
                i
            }
        };
        self.attr.extra = i as u16 + 1;
    }

    /// Makes room for new extras and clusters: those that no cell has any more go. (Every time
    /// when that helps, else only now and then.)
    fn sweep(&mut self) {
        self.missed += 1;
        if self.missed % 256 != 1 {
            return;
        }
        let mut extras = vec![false; EXTRAS];
        let mut clusters = vec![false; CLUSTERS];
        let mut attr = |a: Attr| {
            if let Some(i) = (a.extra as usize).checked_sub(1) {
                extras[i] = true;
            }
        };
        let mut char = |c: char| {
            let i = (c as u32).checked_sub(CLUSTER).map(|i| i as usize);
            if let Some(used) = i.and_then(|i| clusters.get_mut(i)) {
                *used = true;
            }
        };
        attr(self.attr);
        self.saved.iter().flatten().for_each(|s| attr(s.attr));
        for l in &self.scrollback {
            l.attrs().for_each(&mut attr);
            l.text().chars().for_each(&mut char);
        }
        for c in self.main.iter().chain([&self.screen]).flatten().flatten() {
            attr(c.attr);
            char(c.ch);
        }
        let mut free = 0;
        for (e, _) in self.extras.iter_mut().zip(extras).filter(|(_, used)| !used) {
            *e = NO_EXTRA;
            free += 1;
        }
        for (c, _) in self
            .clusters
            .iter_mut()
            .zip(clusters)
            .filter(|(_, used)| !used)
        {
            c.clear();
            free += 1;
        }
        if free > 64 {
            self.missed = 0;
        }
    }

    fn extra_now(&self) -> Extra {
        self.extra(self.attr).cloned().unwrap_or(Extra {
            link: None,
            under: Color::Default,
        })
    }

    // --- Colors -------------------------------------------------------------------------------

    fn slot(&self, s: ColorSlot) -> Rgb {
        self.changed_colors.get(&s).copied().unwrap_or(match s {
            ColorSlot::Index(i) => self.colors.indexed(i),
            ColorSlot::Fg => self.colors.fg,
            ColorSlot::Bg => self.colors.bg,
            ColorSlot::Cursor => self.colors.cursor,
        })
    }

    /// A color as it is drawn; `None`: the program left it to us.
    pub fn rgb(&self, c: Color) -> Option<Rgb> {
        match c {
            Color::Default => None,
            Color::Indexed(i) if self.changed_colors.is_empty() => Some(self.colors.indexed(i)),
            Color::Indexed(i) => Some(self.slot(ColorSlot::Index(i))),
            Color::Rgb(r, g, b) => Some((r, g, b)),
        }
    }

    pub fn foreground(&self) -> Rgb {
        self.slot(ColorSlot::Fg)
    }

    /// The background the program asked for.
    pub fn own_background(&self) -> Option<Rgb> {
        self.changed_colors.get(&ColorSlot::Bg).copied()
    }

    pub fn own_cursor(&self) -> Option<Rgb> {
        self.changed_colors.get(&ColorSlot::Cursor).copied()
    }

    /// Foreground and background of a cell: after making bold ones brighter, and inverse.
    pub fn cell_colors(&self, c: &Cell) -> (Rgb, Option<Rgb>) {
        let mut fg = match c.attr.fg {
            Color::Indexed(i) if i < 8 && c.attr.flags & BOLD != 0 => {
                self.rgb(Color::Indexed(i + 8))
            }
            other => self.rgb(other),
        }
        .unwrap_or_else(|| self.foreground());
        let mut bg = self.rgb(c.attr.bg);
        if (c.attr.flags & INVERSE != 0) != self.modes.reverse {
            let b = bg.unwrap_or_else(|| self.slot(ColorSlot::Bg));
            bg = Some(fg);
            fg = b;
        }
        (fg, bg)
    }

    // --- Size ---------------------------------------------------------------------------------

    /// Fits the model to a new size the way ConPTY fits its own screen: what is on the screen
    /// (not the scrollback) is wrapped to the new width; lines that no longer fit go off the
    /// top, and new room is at the bottom.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.resized = true;
        let blank = vec![Cell::default(); cols];
        self.changed = Some((0, rows - 1));
        if let Some(main) = self.main.take() {
            // The alternate screen belongs to a program that draws it again; only the main
            // one behind it is worth wrapping.
            let mut alt = std::mem::take(&mut self.screen);
            for l in &mut alt {
                l.resize(cols, Cell::default());
                // Half of a character at the new edge.
                if let Some(c) = l.last_mut().filter(|c| c.wide == 1) {
                    *c = Cell::default();
                }
                for c in l.iter_mut() {
                    c.bits &= !SOFT;
                }
            }
            let over = (self.cursor.0 + 1).saturating_sub(rows);
            alt.drain(..over);
            self.cursor.0 -= over;
            alt.resize(rows, blank);
            self.screen = alt;
            let at = self.saved[0].map_or((0, 0), |s| s.cursor);
            let (main, at) = self.refit(main, at, cols, rows);
            if let Some(s) = &mut self.saved[0] {
                (s.cursor, s.wrap_pending) = (at, false);
            }
            self.main = Some(main);
        } else {
            let screen = std::mem::take(&mut self.screen);
            let mut cursor = self.cursor;
            // Past the last column, where the next character wraps.
            cursor.1 += usize::from(self.wrap_pending && cols > self.cols);
            (self.screen, self.cursor) = self.refit(screen, cursor, cols, rows);
        }
        if cols != self.cols {
            self.refit_scrollback(cols);
            let kept = std::mem::take(&mut self.tabs);
            self.tabs = every_eighth(cols);
            let n = kept.len().min(cols);
            self.tabs[..n].copy_from_slice(&kept[..n]);
        }
        (self.cols, self.rows) = (cols, rows);
        (self.top, self.bottom) = (0, rows - 1);
        self.cursor.0 = self.cursor.0.min(rows - 1);
        self.cursor.1 = self.cursor.1.min(cols - 1);
        self.wrap_pending = false;
    }

    fn refit_scrollback(&mut self, cols: usize) {
        // One whole line at a time, so it is never all unpacked at once.
        let old = std::mem::take(&mut self.scrollback);
        let mut whole: Vec<Vec<Cell>> = Vec::new();
        let mut left = old.len();
        for line in old {
            left -= 1;
            let goes_on = line.soft();
            // Most lines fit as they are.
            if !goes_on && whole.is_empty() && line.text().len() <= cols {
                self.keep(line);
                continue;
            }
            whole.push(line.cells());
            if goes_on && left > 0 {
                continue;
            }
            for l in reflow(&whole, cols, None).0 {
                self.keep(Line::pack(&l));
            }
            whole.clear();
        }
    }

    /// A screen wrapped to a new size, and where the cursor is then. Lines off the top go to
    /// the scrollback.
    fn refit(
        &mut self,
        screen: Vec<Vec<Cell>>,
        cursor: (usize, usize),
        cols: usize,
        rows: usize,
    ) -> (Vec<Vec<Cell>>, (usize, usize)) {
        let used = screen
            .iter()
            .rposition(|l| !l.iter().all(Cell::empty))
            .map_or(0, |r| r + 1)
            .max(cursor.0 + 1)
            .min(screen.len());
        let (mut lines, at) = reflow(&screen[..used], cols, Some(cursor));
        let mut at = at.unwrap_or((0, 0));
        let over = lines.len().saturating_sub(rows);
        for line in lines.drain(..over) {
            self.push_scrollback(&line);
        }
        at.0 = at.0.saturating_sub(over);
        lines.resize(rows, vec![Cell::default(); cols]);
        (lines, at)
    }

    fn keep(&mut self, line: Line) {
        if self.scrollback.len() >= self.limit {
            self.scrollback.pop_front();
            self.gone += 1;
        }
        self.scrollback.push_back(line);
    }

    fn push_scrollback(&mut self, line: &[Cell]) {
        self.scrolled += 1;
        self.keep(Line::pack(line));
    }

    // --- Writing ------------------------------------------------------------------------------

    fn blank(&self) -> Cell {
        Cell {
            attr: Attr {
                bg: self.attr.bg,
                ..Attr::default()
            },
            ..Cell::default()
        }
    }

    /// Scrolls the region up by `n` lines.
    fn scroll_up(&mut self, n: usize) {
        let old_news = self.settling && self.painting;
        self.roll_up(n, self.top == 0 && self.main.is_none() && !old_news);
    }

    /// Moves the lines of the region up by `n`; the ones that go are kept in the scrollback.
    fn roll_up(&mut self, n: usize, keep: bool) {
        let blank = self.blank();
        let n = n.min(self.bottom + 1 - self.top);
        for r in self.top..self.top + n {
            if keep {
                let line = std::mem::take(&mut self.screen[r]);
                self.push_scrollback(&line);
                self.screen[r] = line;
            }
            self.screen[r].fill(blank);
        }
        self.screen[self.top..=self.bottom].rotate_left(n);
        // The line above what moved goes on in none that is here now.
        if self.top > 0 {
            self.harden(self.top - 1);
        }
        self.touch(self.top, self.bottom);
    }

    fn scroll_down(&mut self, n: usize) {
        let blank = self.blank();
        let n = n.min(self.bottom + 1 - self.top);
        self.screen[self.top..=self.bottom].rotate_right(n);
        for r in self.top..self.top + n {
            self.screen[r].fill(blank);
        }
        self.harden(self.bottom);
        self.touch(self.top, self.bottom);
    }

    /// Line `r` ends where it ends.
    fn harden(&mut self, r: usize) {
        if let Some(c) = self.screen[r].last_mut() {
            c.bits &= !SOFT;
        }
    }

    fn linefeed(&mut self) {
        self.wrap_pending = false;
        if self.cursor.0 == self.bottom {
            self.scroll_up(1);
        } else if self.cursor.0 + 1 < self.rows {
            self.cursor.0 += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.wrap_pending = false;
        if self.cursor.0 == self.top {
            self.scroll_down(1);
        } else {
            self.cursor.0 = self.cursor.0.saturating_sub(1);
        }
    }

    /// The line goes on in the next one, and the cursor with it.
    fn wrap(&mut self) {
        if let Some(last) = self.line_mut(self.cursor.0).last_mut() {
            last.bits |= SOFT;
        }
        self.cursor.1 = 0;
        // Scrolling fills with the colors of now, but the soft line is kept as it is.
        self.linefeed();
    }

    fn print(&mut self, c: char) {
        let c = match self.lines[self.shift] {
            true => dec_line(c),
            false => c,
        };
        if self.joining && self.join(c) {
            return;
        }
        let w = widths::columns(c).min(self.cols);
        if self.wrap_pending {
            self.wrap_pending = false;
            if self.modes.wrap {
                self.wrap();
            }
        }
        if w == 2 && self.cursor.1 + 1 >= self.cols {
            if !self.modes.wrap {
                return;
            }
            // A wide character does not fit in the last column: wrap first.
            let (r, col) = self.cursor;
            self.unjoin(r, col);
            let blank = self.blank();
            self.line_mut(r)[col] = blank;
            self.wrap();
        }
        let (r, col) = self.cursor;
        if self.modes.insert {
            self.insert(r, col, w);
        }
        for k in col..(col + w).min(self.cols) {
            self.unjoin(r, k);
        }
        let attr = self.attr;
        let put = |cell: &mut Cell, ch, wide| {
            *cell = Cell {
                ch,
                attr,
                wide,
                bits: cell.bits & MARKS,
            }
        };
        let line = self.line_mut(r);
        if w == 2 {
            put(&mut line[col], c, 1);
            put(&mut line[col + 1], ' ', 2);
        } else {
            put(&mut line[col], c, 0);
        }
        self.last_char = Some(c);
        if col + w >= self.cols {
            self.cursor.1 = self.cols - 1;
            self.wrap_pending = true;
        } else {
            self.cursor.1 = col + w;
        }
    }

    /// Adds a mark to the character before it, if it is one.
    fn join(&mut self, c: char) -> bool {
        let (r, mut col) = self.cursor;
        if !self.wrap_pending {
            let Some(before) = col.checked_sub(1) else {
                return widths::joins(c);
            };
            col = before;
        }
        if self.screen[r][col].wide == 2 && col > 0 {
            col -= 1;
        }
        let cell = self.screen[r][col];
        let mut text = String::new();
        self.push_char(&mut text, cell.ch);
        // What a joiner joins.
        if !widths::joins(c) && (c.is_ascii() || !text.ends_with('\u{200D}')) {
            return false;
        }
        text.push(c);
        // An emoji by its variation selector is as wide as the others.
        let widen = c == '\u{FE0F}'
            && cell.wide == 0
            && !cell.ch.is_ascii()
            && !self.wrap_pending
            && col + 2 <= self.cols;
        if let Some(ch) = self.cluster_of(text) {
            self.line_mut(r)[col].ch = ch;
        }
        if widen {
            if col + 1 < self.cols {
                self.unjoin(r, col + 1);
                let line = self.line_mut(r);
                line[col].wide = 1;
                line[col + 1] = Cell {
                    ch: ' ',
                    wide: 2,
                    ..line[col]
                };
            }
            match col + 2 >= self.cols {
                true => {
                    self.cursor.1 = self.cols - 1;
                    self.wrap_pending = true;
                }
                false => self.cursor.1 = col + 2,
            }
        }
        true
    }

    fn cluster_of(&mut self, text: String) -> Option<char> {
        let i = match self.clusters.iter().position(|c| *c == text) {
            Some(i) => i,
            None if self.clusters.len() < CLUSTERS => {
                self.clusters.push(text);
                self.clusters.len() - 1
            }
            None => {
                if !self.clusters.iter().any(String::is_empty) {
                    self.sweep();
                }
                let i = self.clusters.iter().position(String::is_empty)?;
                self.clusters[i] = text;
                i
            }
        };
        char::from_u32(CLUSTER + i as u32)
    }

    /// The cell is about to change: when it is half of a wide character, the other half goes.
    fn unjoin(&mut self, r: usize, col: usize) {
        let other = match self.screen[r][col].wide {
            1 if col + 1 < self.cols => col + 1,
            2 if col > 0 => col - 1,
            _ => return,
        };
        let cell = &mut self.line_mut(r)[other];
        (cell.ch, cell.wide) = (' ', 0);
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let plain = |b: &u8| matches!(b, 0x20..=0x7E);
        let mut rest = bytes;
        while let Some(b) = rest.first() {
            // Plain text, most of what there is: straight into the line.
            if plain(b) && self.parser.idle() && !self.lines[self.shift] && !self.modes.insert {
                let n = rest.iter().take_while(|b| plain(b)).count();
                let (text, after) = rest.split_at(n);
                self.print_ascii(text);
                rest = after;
                continue;
            }
            self.byte(*b);
            rest = &rest[1..];
        }
    }

    /// [`Term::print`] for a run of printable ASCII.
    fn print_ascii(&mut self, mut text: &[u8]) {
        while let Some(&first) = text.first() {
            let (r, col) = self.cursor;
            if self.wrap_pending || col + 1 >= self.cols {
                self.print(first as char);
                text = &text[1..];
                continue;
            }
            // All but the last column, where a line wraps.
            let n = text.len().min(self.cols - 1 - col);
            self.unjoin(r, col);
            self.unjoin(r, col + n - 1);
            let attr = self.attr;
            for (cell, &b) in self.line_mut(r)[col..col + n].iter_mut().zip(text) {
                *cell = Cell {
                    ch: b as char,
                    attr,
                    wide: 0,
                    bits: cell.bits & MARKS,
                };
            }
            self.last_char = Some(text[n - 1] as char);
            self.cursor.1 = col + n;
            text = &text[n..];
        }
    }

    // --- Changing lines -----------------------------------------------------------------------

    /// Room for `n` cells at a place in a line; what is at its end goes.
    fn insert(&mut self, r: usize, c: usize, n: usize) {
        let blank = self.blank();
        let cols = self.cols;
        let n = n.min(cols - c);
        self.part(r, c);
        let line = self.line_mut(r);
        let marks = line[0].bits & MARKS;
        line[c..].rotate_right(n);
        line[c..c + n].fill(blank);
        line[0].bits |= marks;
        if line[cols - 1].wide == 1 {
            line[cols - 1] = blank;
        }
        self.harden(r);
    }

    fn delete(&mut self, r: usize, c: usize, n: usize) {
        let blank = self.blank();
        let n = n.min(self.cols - c);
        self.part(r, c);
        if c + n < self.cols {
            self.part(r, c + n);
        }
        self.harden(r);
        let line = self.line_mut(r);
        line[c..].rotate_left(n);
        let from = line.len() - n;
        line[from..].fill(blank);
    }

    /// A wide character that a line is cut in the middle of goes.
    fn part(&mut self, r: usize, c: usize) {
        if c < self.cols && self.screen[r][c].wide == 2 {
            let blank = self.blank();
            let line = self.line_mut(r);
            line[c] = blank;
            line[c - 1] = blank;
        }
    }

    /// Blanks the cells `from` up to `to` of a line.
    fn erase(&mut self, r: usize, from: usize, to: usize) {
        let to = to.min(self.cols);
        if from >= to {
            return;
        }
        self.part(r, from);
        self.part(r, to);
        let blank = self.blank();
        self.line_mut(r)[from..to].fill(blank);
    }

    fn erase_display(&mut self, mode: usize) {
        let (r, c) = self.cursor;
        match mode {
            0 => {
                self.erase(r, c, self.cols);
                for r in r + 1..self.rows {
                    self.erase(r, 0, self.cols);
                }
            }
            1 => {
                for r in 0..r {
                    self.erase(r, 0, self.cols);
                }
                self.erase(r, 0, c + 1);
            }
            2 => {
                for r in 0..self.rows {
                    self.erase(r, 0, self.cols);
                }
            }
            3 => self.forget(),
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: usize) {
        let (r, c) = self.cursor;
        match mode {
            0 => self.erase(r, c, self.cols),
            1 => self.erase(r, 0, c + 1),
            2 => self.erase(r, 0, self.cols),
            _ => {}
        }
    }

    /// Forgets the scrollback (the user's wish). The screen stays: ConPTY knows what is on it.
    pub fn forget(&mut self) {
        self.gone += self.scrollback.len();
        self.scrollback.clear();
        self.touch_all();
    }

    // --- The cursor ---------------------------------------------------------------------------

    fn saved_mut(&mut self) -> &mut Option<Saved> {
        &mut self.saved[usize::from(self.main.is_some())]
    }

    fn save_cursor(&mut self) {
        // In origin mode it counts from the region's top, wherever that is later.
        let top = if self.modes.origin { self.top } else { 0 };
        let s = Saved {
            cursor: (self.cursor.0.saturating_sub(top), self.cursor.1),
            attr: self.attr,
            wrap_pending: self.wrap_pending,
            origin: self.modes.origin,
            lines: self.lines,
            shift: self.shift,
        };
        *self.saved_mut() = Some(s);
    }

    fn restore_cursor(&mut self) {
        let s = *self.saved_mut();
        let s = s.unwrap_or(Saved {
            cursor: (0, 0),
            attr: Attr::default(),
            wrap_pending: false,
            origin: false,
            lines: [false; 2],
            shift: 0,
        });
        self.cursor = (s.cursor.0.min(self.rows - 1), s.cursor.1.min(self.cols - 1));
        self.attr = s.attr;
        self.wrap_pending = s.wrap_pending && self.cursor.1 == self.cols - 1;
        self.modes.origin = s.origin;
        if s.origin {
            self.cursor.0 = (self.top + s.cursor.0).min(self.bottom);
        }
        (self.lines, self.shift) = (s.lines, s.shift);
    }

    /// To a line and column, from the region's top when origin mode is on.
    fn move_to(&mut self, row: usize, col: usize) {
        let row = match self.modes.origin {
            true => (self.top + row).min(self.bottom),
            false => row.min(self.rows - 1),
        };
        self.cursor = (row, col.min(self.cols - 1));
        self.wrap_pending = false;
    }

    fn top_for_move(&self) -> usize {
        if self.cursor.0 >= self.top {
            self.top
        } else {
            0
        }
    }

    fn bottom_for_move(&self) -> usize {
        if self.cursor.0 <= self.bottom {
            self.bottom
        } else {
            self.rows - 1
        }
    }

    /// To the next tab stop.
    fn tab(&mut self) {
        let next = (self.cursor.1 + 1..self.cols).find(|&c| self.tabs[c]);
        self.cursor.1 = next.unwrap_or(self.cols - 1);
    }

    fn tab_back(&mut self) {
        let before = (0..self.cursor.1).rev().find(|&c| self.tabs[c]);
        self.cursor.1 = before.unwrap_or(0);
        self.wrap_pending = false;
    }

    fn show_alt(&mut self, on: bool) {
        if on && self.main.is_none() {
            let alt = vec![vec![Cell::default(); self.cols]; self.rows];
            self.main = Some(std::mem::replace(&mut self.screen, alt));
        } else if !on && let Some(main) = self.main.take() {
            self.screen = main;
            self.saved[1] = None;
        } else {
            return;
        }
        (self.top, self.bottom) = (0, self.rows - 1);
        self.wrap_pending = false;
        self.touch_all();
    }

    /// As it was when it was new (the scrollback stays).
    fn reset(&mut self) {
        let mut new = Term::new(self.cols, self.rows);
        std::mem::swap(&mut new.scrollback, &mut self.scrollback);
        new.gone = self.gone;
        new.limit = self.limit;
        new.colors = self.colors;
        new.joining = self.joining;
        new.follow_size = self.follow_size;
        new.scrolled = self.scrolled;
        new.modes.win32_input = self.modes.win32_input;
        new.modes.focus = self.modes.focus;
        new.folder = self.folder.take();
        new.extras = std::mem::take(&mut self.extras);
        new.clusters = std::mem::take(&mut self.clusters);
        new.responses = std::mem::take(&mut self.responses);
        *self = new;
    }

    /// DECSTR: modes and colors as they were, text as it is.
    fn soft_reset(&mut self) {
        let m = std::mem::take(&mut self.modes);
        self.modes.win32_input = m.win32_input;
        self.modes.focus = m.focus;
        self.attr = Attr::default();
        (self.top, self.bottom) = (0, self.rows - 1);
        self.saved = [None; 2];
        self.lines = [false; 2];
        self.shift = 0;
        self.wrap_pending = false;
        self.touch_all();
    }

    /// Writes a notice in the program's place (process ended): own colors, on a new line.
    pub fn notice(&mut self, text: &str) {
        self.modes = Modes {
            cursor_visible: self.modes.cursor_visible,
            ..Modes::default()
        };
        self.show_alt(false);
        if self.cursor.1 > 0 || self.wrap_pending {
            self.feed(b"\r\n");
        }
        self.feed(format!("\x1b[0m\r\n\x1b[2m{text}\x1b[0m\r\n").as_bytes());
    }
}

/// DEC's special graphics.
fn dec_line(c: char) -> char {
    match c {
        '`' => '◆',
        'a' => '▒',
        'b' => '␉',
        'c' => '␌',
        'd' => '␍',
        'e' => '␊',
        'f' => '°',
        'g' => '±',
        'h' => '␤',
        'i' => '␋',
        'j' => '┘',
        'k' => '┐',
        'l' => '┌',
        'm' => '└',
        'n' => '┼',
        'o' => '⎺',
        'p' => '⎻',
        'q' => '─',
        'r' => '⎼',
        's' => '⎽',
        't' => '├',
        'u' => '┤',
        'v' => '┴',
        'w' => '┬',
        'x' => '│',
        'y' => '≤',
        'z' => '≥',
        '{' => 'π',
        '|' => '≠',
        '}' => '£',
        '~' => '·',
        c => c,
    }
}
