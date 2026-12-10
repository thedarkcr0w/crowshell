//! The terminal model: a VT parser and the screen grid it draws into (pure; unit tested).
//!
//! It understands what ConPTY emits and what console programs send through it: UTF-8 text,
//! C0 controls, CSI cursor movement, erase, insert and delete, scroll regions, SGR colors
//! (16, 256 and 24-bit), the alternate screen, DEC private modes (cursor keys, cursor
//! visibility, bracketed paste), OSC window titles, and status reports (answered through
//! [`Term::take_responses`]). Lines scrolled off the main screen go to the scrollback.
//! Sequences it does not know are consumed and ignored.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::widths::columns;

pub const SCROLLBACK: usize = 10_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

pub const BOLD: u8 = 1;
pub const DIM: u8 = 2;
pub const ITALIC: u8 = 4;
pub const UNDERLINE: u8 = 8;
pub const INVERSE: u8 = 16;
pub const STRIKE: u8 = 32;
pub const HIDDEN: u8 = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Attr {
    pub fg: Color,
    pub bg: Color,
    pub flags: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub attr: Attr,
    /// 0: an ordinary cell; 1: the first half of a wide character; 2: its second half.
    pub wide: u8,
    /// In a line's last cell: the line goes on in the next one (it was wrapped, not ended).
    pub soft: bool,
}

impl Cell {
    /// Nothing to see.
    fn empty(&self) -> bool {
        self.ch == ' ' && self.attr == Attr::default()
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            attr: Attr::default(),
            wide: 0,
            soft: false,
        }
    }
}

/// A line of the scrollback. Ten thousand lines of [`Cell`]s would take tens of megabytes, so
/// it holds one character per cell and how many cells in a row look alike; blank cells at the
/// end are left out.
pub struct Line {
    text: Box<str>,
    runs: Box<[(u16, Look)]>,
}

/// What a cell has besides its character.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    attr: Attr,
    wide: u8,
    soft: bool,
}

impl Line {
    fn pack(cells: &[Cell]) -> Self {
        let blank = Cell::default();
        let end = cells.iter().rposition(|c| *c != blank).map_or(0, |e| e + 1);
        let mut text = String::with_capacity(end);
        let mut runs: Vec<(u16, Look)> = Vec::new();
        for c in &cells[..end] {
            text.push(c.ch);
            let look = Look {
                attr: c.attr,
                wide: c.wide,
                soft: c.soft,
            };
            match runs.last_mut() {
                Some((n, l)) if *l == look && *n < u16::MAX => *n += 1,
                _ => runs.push((1, look)),
            }
        }
        Self {
            text: text.into(),
            runs: runs.into(),
        }
    }

    fn cells(&self) -> Vec<Cell> {
        let looks = self
            .runs
            .iter()
            .flat_map(|(n, l)| std::iter::repeat_n(l, *n as usize));
        let cell = |(ch, l): (char, &Look)| Cell {
            ch,
            attr: l.attr,
            wide: l.wide,
            soft: l.soft,
        };
        self.text.chars().zip(looks).map(cell).collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Ground,
    Esc,
    /// ESC followed by an intermediate ('(' ')' '#' ...): one more byte, ignored.
    EscSkip,
    Csi,
    Osc,
    /// ESC seen inside an OSC (the start of ST).
    OscEsc,
    /// DCS, SOS, PM, APC: ignored until ST.
    Ignore,
    IgnoreEsc,
}

/// Lines wrapped to a new width: the pieces of one wrapped line are put together and cut
/// again. `cursor` (line, column) is followed to where it ends up.
fn reflow(
    lines: &[Vec<Cell>],
    cols: usize,
    cursor: Option<(usize, usize)>,
) -> (Vec<Vec<Cell>>, Option<(usize, usize)>) {
    let mut out: Vec<Vec<Cell>> = Vec::with_capacity(lines.len());
    let mut at = None;
    let mut whole: Vec<Cell> = Vec::new();
    // The cursor's place in the line being put together.
    let mut mark = None;
    for (i, line) in lines.iter().enumerate() {
        let goes_on = line.last().is_some_and(|c| c.soft) && i + 1 < lines.len();
        let here = cursor.filter(|c| c.0 == i).map(|c| c.1);
        let mut end = line.len();
        if !goes_on {
            end = line.iter().rposition(|c| !c.empty()).map_or(0, |e| e + 1);
        }
        if let Some(col) = here {
            mark = Some(whole.len() + col);
        }
        whole.extend(line[..end].iter().map(|c| Cell { soft: false, ..*c }));
        if goes_on {
            continue;
        }
        let mut start = 0;
        loop {
            let mut stop = (start + cols).min(whole.len());
            // A wide character is not cut in two.
            if stop < whole.len() && whole[stop - 1].wide == 1 && stop - start > 1 {
                stop -= 1;
            }
            let last = stop >= whole.len();
            if let Some(m) = mark
                && at.is_none()
                && m >= start
                && (m < stop || last)
            {
                at = Some((out.len(), (m - start).min(cols - 1)));
            }
            let mut piece = whole[start..stop].to_vec();
            piece.resize(cols, Cell::default());
            piece[cols - 1].soft = !last;
            out.push(piece);
            if last {
                break;
            }
            start = stop;
        }
        whole.clear();
        mark = None;
    }
    (out, at)
}

pub struct Term {
    cols: usize,
    rows: usize,
    screen: Vec<Vec<Cell>>,
    /// The main screen, kept while the alternate screen is shown.
    saved_main: Option<Vec<Vec<Cell>>>,
    pub scrollback: VecDeque<Line>,
    /// (row, col)
    pub cursor: (usize, usize),
    saved_cursor: Option<((usize, usize), Attr)>,
    attr: Attr,
    wrap_pending: bool,
    top: usize,
    bottom: usize,
    pub cursor_visible: bool,
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub title: Option<String>,
    responses: Vec<u8>,
    last_char: char,
    state: State,
    params: Vec<u16>,
    param: Option<u32>,
    private: Option<u8>,
    intermediate: Option<u8>,
    osc: Vec<u8>,
    utf8: Vec<u8>,
    /// Lines pushed to the scrollback since the last [`Term::take_scrolled`] (for keeping a
    /// scrolled-back view and a selection in place).
    scrolled: usize,
    /// The first and last line of the screen that changed since [`Term::take_changed`].
    changed: Option<(usize, usize)>,
}

impl Term {
    pub fn new(cols: usize, rows: usize) -> Self {
        let (cols, rows) = (cols.max(2), rows.max(1));
        Self {
            cols,
            rows,
            screen: vec![vec![Cell::default(); cols]; rows],
            saved_main: None,
            scrollback: VecDeque::new(),
            cursor: (0, 0),
            saved_cursor: None,
            attr: Attr::default(),
            wrap_pending: false,
            top: 0,
            bottom: rows - 1,
            cursor_visible: true,
            app_cursor: false,
            bracketed_paste: false,
            title: None,
            responses: Vec::new(),
            last_char: ' ',
            state: State::Ground,
            params: Vec::new(),
            param: None,
            private: None,
            intermediate: None,
            osc: Vec::new(),
            utf8: Vec::new(),
            scrolled: 0,
            changed: Some((0, rows - 1)),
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

    /// A line of the screen, to be changed. (Everything that writes to the screen goes through
    /// this or calls [`Term::touch`].)
    fn line_mut(&mut self, r: usize) -> &mut Vec<Cell> {
        self.touch(r, r);
        &mut self.screen[r]
    }

    pub fn alt_screen(&self) -> bool {
        self.saved_main.is_some()
    }

    /// Replies the program asked for (cursor position, device attributes); write them back.
    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.responses)
    }

    pub fn take_scrolled(&mut self) -> usize {
        std::mem::take(&mut self.scrolled)
    }

    /// Line `y` of the view scrolled back by `offset` lines (0: the live screen). Blank cells
    /// at its end may be missing.
    pub fn view_line(&self, y: usize, offset: usize) -> Cow<'_, [Cell]> {
        let sb = self.scrollback.len();
        self.abs_line(sb.saturating_sub(offset) + y)
    }

    /// Line `abs` counted from the oldest scrollback line.
    pub fn abs_line(&self, abs: usize) -> Cow<'_, [Cell]> {
        match self.scrollback.get(abs) {
            Some(l) => Cow::Owned(l.cells()),
            None => {
                let line = self.screen.get(abs - self.scrollback.len());
                Cow::Borrowed(line.map_or(&[], Vec::as_slice))
            }
        }
    }

    pub fn total_lines(&self) -> usize {
        self.scrollback.len() + self.rows
    }

    /// The text from (line, col) to (line, col) inclusive, in absolute lines; trailing
    /// blanks of each line are dropped and lines are joined with CRLF.
    pub fn text(&self, from: (usize, usize), to: (usize, usize)) -> String {
        let (a, b) = if from <= to { (from, to) } else { (to, from) };
        let mut out = String::new();
        for line in a.0..=b.0 {
            let cells = self.abs_line(line);
            let start = if line == a.0 { a.1 } else { 0 };
            let end = if line == b.0 {
                (b.1 + 1).min(cells.len())
            } else {
                cells.len()
            };
            let mut s: String = cells
                .get(start..end.max(start))
                .unwrap_or(&[])
                .iter()
                .filter(|c| c.wide != 2)
                .map(|c| c.ch)
                .collect();
            if line != b.0 || end == cells.len() {
                s.truncate(s.trim_end().len());
            }
            out.push_str(&s);
            if line != b.0 {
                out.push_str("\r\n");
            }
        }
        out
    }

    /// Fits the model to a new size the way ConPTY fits its own screen, which it paints again
    /// right after: what is on the screen (not the scrollback) is wrapped to the new width;
    /// lines that no longer fit go off the top, and new room is at the bottom.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        if cols == self.cols && rows == self.rows {
            return;
        }
        let blank = vec![Cell::default(); cols];
        self.touch(0, rows - 1);
        if let Some(main) = self.saved_main.take() {
            // The alternate screen belongs to a program that draws it again; only the main
            // one behind it is worth wrapping.
            for l in &mut self.screen {
                l.resize(cols, Cell::default());
            }
            let gone = self.screen.len().saturating_sub(rows).min(self.cursor.0);
            self.screen.drain(..gone);
            self.cursor.0 -= gone;
            self.screen.resize(rows, blank.clone());
            let at = self.saved_cursor.map_or((0, 0), |c| c.0);
            let (main, at) = self.refit(main, at, cols, rows);
            if let Some(c) = &mut self.saved_cursor {
                c.0 = at;
            }
            self.saved_main = Some(main);
        } else {
            let screen = std::mem::take(&mut self.screen);
            let (screen, cursor) = self.refit(screen, self.cursor, cols, rows);
            (self.screen, self.cursor) = (screen, cursor);
        }
        if cols != self.cols {
            // One whole line at a time, so it is never all unpacked at once.
            let old = std::mem::take(&mut self.scrollback);
            let mut whole: Vec<Vec<Cell>> = Vec::new();
            let mut left = old.len();
            for line in old {
                left -= 1;
                whole.push(line.cells());
                let goes_on = whole.last().and_then(|l| l.last()).is_some_and(|c| c.soft);
                if goes_on && left > 0 {
                    continue;
                }
                for l in reflow(&whole, cols, None).0 {
                    if self.scrollback.len() == SCROLLBACK {
                        self.scrollback.pop_front();
                    }
                    self.scrollback.push_back(Line::pack(&l));
                }
                whole.clear();
            }
        }
        self.cols = cols;
        self.rows = rows;
        self.top = 0;
        self.bottom = rows - 1;
        self.cursor.0 = self.cursor.0.min(rows - 1);
        self.cursor.1 = self.cursor.1.min(cols - 1);
        self.wrap_pending = false;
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

    fn push_scrollback(&mut self, line: &[Cell]) {
        if self.scrollback.len() == SCROLLBACK {
            self.scrollback.pop_front();
        } else {
            self.scrolled += 1;
        }
        self.scrollback.push_back(Line::pack(line));
    }

    fn blank(&self) -> Cell {
        Cell {
            ch: ' ',
            attr: Attr {
                fg: Color::Default,
                bg: self.attr.bg,
                flags: 0,
            },
            wide: 0,
            soft: false,
        }
    }

    /// Scrolls the region up by `n` lines.
    fn scroll_up(&mut self, n: usize) {
        self.roll_up(n, self.top == 0 && self.saved_main.is_none());
    }

    /// Moves the lines of the region up by `n`; the ones that go are kept in the scrollback.
    fn roll_up(&mut self, n: usize, keep: bool) {
        let blank = self.blank();
        for _ in 0..n.min(self.bottom + 1 - self.top) {
            let mut line = self.screen.remove(self.top);
            if keep {
                self.push_scrollback(&line);
            }
            line.fill(blank);
            self.screen.insert(self.bottom, line);
        }
        self.touch(self.top, self.bottom);
    }

    fn scroll_down(&mut self, n: usize) {
        let blank = self.blank();
        for _ in 0..n.min(self.bottom + 1 - self.top) {
            let mut line = self.screen.remove(self.bottom);
            line.fill(blank);
            self.screen.insert(self.top, line);
        }
        self.touch(self.top, self.bottom);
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
        if self.cursor.0 == self.top {
            self.scroll_down(1);
        } else {
            self.cursor.0 = self.cursor.0.saturating_sub(1);
        }
    }

    fn print(&mut self, c: char) {
        let w = columns(c);
        if self.wrap_pending {
            if let Some(last) = self.line_mut(self.cursor.0).last_mut() {
                last.soft = true;
            }
            self.cursor.1 = 0;
            self.linefeed();
        }
        if w == 2 && self.cursor.1 + 1 >= self.cols {
            // A wide character does not fit in the last column: wrap first.
            let (r, col) = self.cursor;
            let blank = self.blank();
            self.line_mut(r)[col] = Cell {
                soft: true,
                ..blank
            };
            self.cursor.1 = 0;
            self.linefeed();
        }
        let (r, col) = self.cursor;
        for k in col..(col + w).min(self.cols) {
            self.unjoin(r, k);
        }
        let cell = |ch, wide| Cell {
            ch,
            attr: self.attr,
            wide,
            soft: false,
        };
        if w == 2 && col + 1 < self.cols {
            let halves = [cell(c, 1), cell(' ', 2)];
            self.line_mut(r)[col..col + 2].copy_from_slice(&halves);
        } else {
            let cell = cell(c, 0);
            self.line_mut(r)[col] = cell;
        }
        self.last_char = c;
        if col + w >= self.cols {
            self.cursor.1 = self.cols - 1;
            self.wrap_pending = true;
        } else {
            self.cursor.1 = col + w;
        }
    }

    /// The cell is about to change: when it is half of a wide character, the other half goes.
    fn unjoin(&mut self, r: usize, col: usize) {
        let blank = self.blank();
        match self.screen[r][col].wide {
            1 if col + 1 < self.cols => self.line_mut(r)[col + 1] = blank,
            2 if col > 0 => self.line_mut(r)[col - 1] = blank,
            _ => {}
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let plain = |b: &u8| matches!(b, 0x20..=0x7E);
        let mut rest = bytes;
        while let Some(b) = rest.first() {
            // Plain text, most of what there is: straight into the line.
            if plain(b) && self.state == State::Ground && self.utf8.is_empty() {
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
                    soft: false,
                };
            }
            self.last_char = text[n - 1] as char;
            self.cursor.1 = col + n;
            text = &text[n..];
        }
    }

    fn byte(&mut self, b: u8) {
        match self.state {
            State::Ground => self.ground(b),
            State::Esc => self.esc(b),
            State::EscSkip => self.state = State::Ground,
            State::Csi => self.csi_byte(b),
            State::Osc => match b {
                0x07 => self.end_osc(),
                0x1B => self.state = State::OscEsc,
                _ => {
                    if self.osc.len() < 4096 {
                        self.osc.push(b);
                    }
                }
            },
            State::OscEsc => {
                if b == b'\\' {
                    self.end_osc();
                } else {
                    self.osc.clear();
                    self.state = State::Esc;
                    self.esc(b);
                }
            }
            State::Ignore => match b {
                0x1B => self.state = State::IgnoreEsc,
                0x07 => self.state = State::Ground,
                _ => {}
            },
            State::IgnoreEsc => {
                self.state = if b == b'\\' {
                    State::Ground
                } else {
                    State::Ignore
                };
            }
        }
    }

    fn ground(&mut self, b: u8) {
        if !self.utf8.is_empty() || b >= 0x80 {
            self.utf8_byte(b);
            return;
        }
        match b {
            0x1B => {
                self.state = State::Esc;
            }
            b'\r' => {
                self.cursor.1 = 0;
                self.wrap_pending = false;
            }
            b'\n' | 0x0B | 0x0C => self.linefeed(),
            0x08 => {
                self.cursor.1 = self.cursor.1.saturating_sub(1);
                self.wrap_pending = false;
            }
            b'\t' => {
                let next = (self.cursor.1 / 8 + 1) * 8;
                self.cursor.1 = next.min(self.cols - 1);
            }
            0x00..=0x1F | 0x7F => {}
            _ => self.print(b as char),
        }
    }

    fn utf8_byte(&mut self, b: u8) {
        if self.utf8.is_empty() {
            let need = match b {
                0xC0..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF7 => 4,
                _ => {
                    self.print('\u{FFFD}');
                    return;
                }
            };
            self.utf8.reserve(need);
            self.utf8.push(b);
            return;
        }
        if b & 0xC0 != 0x80 {
            // A broken sequence: replace it and handle this byte afresh.
            self.utf8.clear();
            self.print('\u{FFFD}');
            self.ground(b);
            return;
        }
        self.utf8.push(b);
        let need = match self.utf8[0] {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            _ => 4,
        };
        if self.utf8.len() == need {
            let s = std::str::from_utf8(&self.utf8)
                .ok()
                .and_then(|s| s.chars().next())
                .unwrap_or('\u{FFFD}');
            self.utf8.clear();
            self.print(s);
        }
    }

    fn esc(&mut self, b: u8) {
        self.state = State::Ground;
        match b {
            b'[' => {
                self.params.clear();
                self.param = None;
                self.private = None;
                self.intermediate = None;
                self.state = State::Csi;
            }
            b']' => {
                self.osc.clear();
                self.state = State::Osc;
            }
            b'P' | b'X' | b'^' | b'_' => self.state = State::Ignore,
            b'(' | b')' | b'*' | b'+' | b'#' | b'%' | b' ' => self.state = State::EscSkip,
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'D' => self.linefeed(),
            b'E' => {
                self.cursor.1 = 0;
                self.linefeed();
            }
            b'M' => self.reverse_index(),
            b'c' => {
                let (c, r) = (self.cols, self.rows);
                let scrollback = std::mem::take(&mut self.scrollback);
                *self = Term::new(c, r);
                self.scrollback = scrollback;
            }
            _ => {}
        }
    }

    fn csi_byte(&mut self, b: u8) {
        match b {
            b'0'..=b'9' => {
                let d = u32::from(b - b'0');
                self.param = Some((self.param.unwrap_or(0) * 10 + d).min(65_535));
            }
            b';' | b':' => {
                self.params.push(self.param.take().unwrap_or(0) as u16);
            }
            b'<'..=b'?' if self.params.is_empty() && self.param.is_none() => {
                self.private = Some(b);
            }
            0x20..=0x2F => self.intermediate = Some(b),
            0x40..=0x7E => {
                if let Some(p) = self.param.take() {
                    self.params.push(p as u16);
                }
                self.state = State::Ground;
                self.csi(b);
            }
            0x1B => self.state = State::Esc,
            0x18 | 0x1A => self.state = State::Ground,
            _ => {}
        }
    }

    fn p(&self, i: usize, default: usize) -> usize {
        match self.params.get(i) {
            Some(&v) if v != 0 => v as usize,
            _ => default,
        }
    }

    fn csi(&mut self, f: u8) {
        let n = self.p(0, 1);
        match (self.private, self.intermediate, f) {
            (Some(b'?'), None, b'h') => self.modes(true),
            (Some(b'?'), None, b'l') => self.modes(false),
            (Some(b'>'), None, b'c') => self.responses.extend_from_slice(b"\x1b[>0;10;1c"),
            (Some(_), _, _) | (None, Some(_), _) => {}
            (None, None, f) => self.csi_plain(f, n),
        }
    }

    fn csi_plain(&mut self, f: u8, n: usize) {
        let last_row = self.rows - 1;
        let last_col = self.cols - 1;
        match f {
            b'@' => {
                let (r, c) = self.cursor;
                let blank = self.blank();
                let n = n.min(self.cols - c);
                let line = self.line_mut(r);
                for _ in 0..n {
                    line.insert(c, blank);
                    line.pop();
                }
            }
            b'A' => self.cursor.0 = self.cursor.0.saturating_sub(n).max(self.top_for_move()),
            b'B' | b'e' => self.cursor.0 = (self.cursor.0 + n).min(self.bottom_for_move()),
            b'C' | b'a' => self.cursor.1 = (self.cursor.1 + n).min(last_col),
            b'D' => self.cursor.1 = self.cursor.1.saturating_sub(n),
            b'E' => {
                self.cursor = ((self.cursor.0 + n).min(self.bottom_for_move()), 0);
            }
            b'F' => {
                self.cursor = (self.cursor.0.saturating_sub(n).max(self.top_for_move()), 0);
            }
            b'G' | b'`' => self.cursor.1 = (n - 1).min(last_col),
            b'H' | b'f' => {
                self.cursor = (
                    (self.p(0, 1) - 1).min(last_row),
                    (self.p(1, 1) - 1).min(last_col),
                );
            }
            b'd' => self.cursor.0 = (n - 1).min(last_row),
            b'J' => self.erase_display(self.params.first().copied().unwrap_or(0)),
            b'K' => self.erase_line(self.params.first().copied().unwrap_or(0)),
            b'L' | b'M' => {
                let r = self.cursor.0;
                if r >= self.top && r <= self.bottom {
                    let top = self.top;
                    self.top = r;
                    if f == b'L' {
                        self.scroll_down(n);
                    } else {
                        // Deleted lines never go to the scrollback.
                        self.roll_up(n, false);
                    }
                    self.top = top;
                    self.cursor.1 = 0;
                }
            }
            b'P' => {
                let (r, c) = self.cursor;
                let blank = self.blank();
                let n = n.min(self.cols - c);
                let line = self.line_mut(r);
                for _ in 0..n {
                    line.remove(c);
                    line.push(blank);
                }
            }
            b'X' => {
                let (r, c) = self.cursor;
                let blank = self.blank();
                for cell in self.line_mut(r).iter_mut().skip(c).take(n) {
                    *cell = blank;
                }
            }
            b'S' => self.scroll_up(n),
            b'T' => self.scroll_down(n),
            b'b' => {
                let ch = self.last_char;
                for _ in 0..n.min(self.cols * self.rows) {
                    self.print(ch);
                }
            }
            b'm' => self.sgr(),
            b'n' => match self.params.first().copied().unwrap_or(0) {
                5 => self.responses.extend_from_slice(b"\x1b[0n"),
                6 => {
                    let s = format!("\x1b[{};{}R", self.cursor.0 + 1, self.cursor.1 + 1);
                    self.responses.extend_from_slice(s.as_bytes());
                }
                _ => {}
            },
            b'c' => self.responses.extend_from_slice(b"\x1b[?1;2c"),
            b'r' => {
                let top = self.p(0, 1) - 1;
                let bottom = self.p(1, self.rows) - 1;
                if top < bottom && bottom < self.rows {
                    self.top = top;
                    self.bottom = bottom;
                } else {
                    self.top = 0;
                    self.bottom = last_row;
                }
                self.cursor = (0, 0);
            }
            b's' => self.save_cursor(),
            b'u' => self.restore_cursor(),
            _ => {}
        }
        if !matches!(f, b'm' | b'n' | b'c') {
            self.wrap_pending = false;
        }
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

    fn erase_display(&mut self, mode: u16) {
        let blank = self.blank();
        let (r, c) = self.cursor;
        self.touch(0, self.rows - 1);
        match mode {
            0 => {
                for cell in self.screen[r].iter_mut().skip(c) {
                    *cell = blank;
                }
                for line in self.screen.iter_mut().skip(r + 1) {
                    line.fill(blank);
                }
            }
            1 => {
                for line in self.screen.iter_mut().take(r) {
                    line.fill(blank);
                }
                for cell in self.screen[r].iter_mut().take(c + 1) {
                    *cell = blank;
                }
            }
            2 => {
                for line in self.screen.iter_mut() {
                    line.fill(blank);
                }
            }
            3 => self.scrollback.clear(),
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: u16) {
        let blank = self.blank();
        let (r, c) = self.cursor;
        let line = self.line_mut(r);
        match mode {
            0 => line.iter_mut().skip(c).for_each(|x| *x = blank),
            1 => line.iter_mut().take(c + 1).for_each(|x| *x = blank),
            2 => line.fill(blank),
            _ => {}
        }
    }

    fn save_cursor(&mut self) {
        self.saved_cursor = Some((self.cursor, self.attr));
    }

    fn restore_cursor(&mut self) {
        if let Some((c, a)) = self.saved_cursor {
            self.cursor = (c.0.min(self.rows - 1), c.1.min(self.cols - 1));
            self.attr = a;
        }
        self.wrap_pending = false;
    }

    fn modes(&mut self, on: bool) {
        for i in 0..self.params.len() {
            match self.params[i] {
                1 => self.app_cursor = on,
                25 => self.cursor_visible = on,
                2004 => self.bracketed_paste = on,
                47 | 1047 | 1049 => {
                    if on && self.saved_main.is_none() {
                        if self.params[i] == 1049 {
                            self.save_cursor();
                        }
                        let alt = vec![vec![Cell::default(); self.cols]; self.rows];
                        self.saved_main = Some(std::mem::replace(&mut self.screen, alt));
                        self.touch(0, self.rows - 1);
                        self.top = 0;
                        self.bottom = self.rows - 1;
                    } else if !on && let Some(main) = self.saved_main.take() {
                        self.screen = main;
                        self.touch(0, self.rows - 1);
                        self.top = 0;
                        self.bottom = self.rows - 1;
                        if self.params[i] == 1049 {
                            self.restore_cursor();
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn sgr(&mut self) {
        if self.params.is_empty() {
            self.attr = Attr::default();
            return;
        }
        let mut i = 0;
        while i < self.params.len() {
            let p = self.params[i];
            match p {
                0 => self.attr = Attr::default(),
                1 => self.attr.flags |= BOLD,
                2 => self.attr.flags |= DIM,
                3 => self.attr.flags |= ITALIC,
                4 => self.attr.flags |= UNDERLINE,
                7 => self.attr.flags |= INVERSE,
                8 => self.attr.flags |= HIDDEN,
                9 => self.attr.flags |= STRIKE,
                21 | 22 => self.attr.flags &= !(BOLD | DIM),
                23 => self.attr.flags &= !ITALIC,
                24 => self.attr.flags &= !UNDERLINE,
                27 => self.attr.flags &= !INVERSE,
                28 => self.attr.flags &= !HIDDEN,
                29 => self.attr.flags &= !STRIKE,
                30..=37 => self.attr.fg = Color::Indexed((p - 30) as u8),
                39 => self.attr.fg = Color::Default,
                40..=47 => self.attr.bg = Color::Indexed((p - 40) as u8),
                49 => self.attr.bg = Color::Default,
                90..=97 => self.attr.fg = Color::Indexed((p - 90 + 8) as u8),
                100..=107 => self.attr.bg = Color::Indexed((p - 100 + 8) as u8),
                38 | 48 => {
                    let color = match self.params.get(i + 1) {
                        Some(5) => {
                            let c = self.params.get(i + 2).copied().unwrap_or(0).min(255) as u8;
                            i += 2;
                            Some(Color::Indexed(c))
                        }
                        Some(2) => {
                            let g = |k: usize| {
                                self.params.get(i + k).copied().unwrap_or(0).min(255) as u8
                            };
                            let c = Color::Rgb(g(2), g(3), g(4));
                            i += 4;
                            Some(c)
                        }
                        _ => None,
                    };
                    if let Some(c) = color {
                        if p == 38 {
                            self.attr.fg = c;
                        } else {
                            self.attr.bg = c;
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn end_osc(&mut self) {
        self.state = State::Ground;
        let s = String::from_utf8_lossy(&self.osc).into_owned();
        self.osc.clear();
        if let Some((code, text)) = s.split_once(';')
            && (code == "0" || code == "2")
        {
            self.title = Some(text.to_string());
        }
    }

    /// Writes a notice in the program's place (process ended): own colors, on a new line.
    pub fn notice(&mut self, text: &str) {
        if self.cursor.1 > 0 || self.wrap_pending {
            self.feed(b"\r\n");
        }
        self.feed(format!("\x1b[0m\r\n\x1b[2m{text}\x1b[0m\r\n").as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(t: &Term, r: usize) -> String {
        let s: String = t.view_line(r, 0).iter().map(|c| c.ch).collect();
        s.trim_end().to_string()
    }

    #[test]
    fn prints_wraps_and_scrolls() {
        let mut t = Term::new(5, 2);
        t.feed(b"hello world");
        assert_eq!((row(&t, 0), row(&t, 1)), (" worl".into(), "d".into()));
        assert_eq!(t.scrollback.len(), 1);
        assert_eq!(t.cursor, (1, 1));
        t.feed(b"\r\nok");
        assert_eq!(row(&t, 1), "ok");
        assert_eq!(t.scrollback.len(), 2);
    }

    #[test]
    fn cursor_moves_and_erases() {
        let mut t = Term::new(10, 3);
        t.feed(b"abcdefghij\x1b[2;3Hxy\x1b[1;5H\x1b[K");
        assert_eq!(row(&t, 0), "abcd");
        assert_eq!(row(&t, 1), "  xy");
        t.feed(b"\x1b[2J");
        assert_eq!(row(&t, 1), "");
        t.feed(b"\x1b[3;1Habc\x1b[2D\x1b[P");
        assert_eq!(row(&t, 2), "ac");
    }

    #[test]
    fn colors_and_reports() {
        let mut t = Term::new(10, 2);
        t.feed(b"\x1b[1;31mR\x1b[38;2;1;2;3mG\x1b[48;5;200mB\x1b[0mn");
        let l = t.view_line(0, 0).into_owned();
        assert_eq!(l[0].attr.fg, Color::Indexed(1));
        assert!(l[0].attr.flags & BOLD != 0);
        assert_eq!(l[1].attr.fg, Color::Rgb(1, 2, 3));
        assert_eq!(l[2].attr.bg, Color::Indexed(200));
        assert_eq!(l[3].attr, Attr::default());
        t.feed(b"\x1b[6n");
        assert_eq!(t.take_responses(), b"\x1b[1;5R");
    }

    #[test]
    fn alt_screen_title_and_utf8() {
        let mut t = Term::new(6, 2);
        t.feed("main\x1b]0;My title\x07".as_bytes());
        assert_eq!(t.title.as_deref(), Some("My title"));
        t.feed(b"\x1b[?1049h\x1b[Halt");
        assert_eq!(row(&t, 0), "alt");
        t.feed(b"\x1b[?1049l");
        assert_eq!(row(&t, 0), "main");
        t.feed("\r\n█界".as_bytes());
        let l = t.view_line(1, 0);
        assert_eq!(l[0].ch, '█');
        assert_eq!((l[1].ch, l[1].wide, l[2].wide), ('界', 1, 2));
    }

    #[test]
    fn scroll_region_and_text() {
        let mut t = Term::new(4, 4);
        t.feed(b"1\r\n2\r\n3\r\n4\x1b[2;3r\x1b[3;1H\n");
        assert_eq!(
            (row(&t, 0), row(&t, 1), row(&t, 2), row(&t, 3)),
            ("1".into(), "3".into(), "".into(), "4".into())
        );
        assert!(t.scrollback.is_empty());
        let mut t = Term::new(6, 2);
        t.feed(b"ab  \r\ncd");
        assert_eq!(t.text((0, 0), (1, 5)), "ab\r\ncd");
    }

    #[test]
    fn the_scrollback_keeps_lines_as_they_were() {
        let mut t = Term::new(12, 2);
        t.feed("\x1b[31mred\x1b[0m 界x\x1b[44m  \x1b[0m\r\n".as_bytes());
        t.feed(b"long line that wraps\r\n\r\n");
        let l = t.abs_line(0).into_owned();
        let s: String = l.iter().map(|c| c.ch).collect();
        assert_eq!(s, "red 界 x  "); // the blue blanks stay, the plain ones do not
        assert_eq!(l[1].attr.fg, Color::Indexed(1));
        assert_eq!((l[4].wide, l[5].wide), (1, 2));
        assert_eq!(l[8].attr.bg, Color::Indexed(4));
        assert!(t.abs_line(1).last().is_some_and(|c| c.soft));
        // Wrapped lines of the scrollback are put together again when there is room.
        t.resize(30, 2);
        let l: String = t.abs_line(1).iter().map(|c| c.ch).collect();
        assert_eq!(l.trim_end(), "long line that wraps");
    }

    #[test]
    fn says_which_lines_changed() {
        let mut t = Term::new(10, 6);
        assert_eq!(t.take_changed(), Some((0, 5)));
        assert_eq!(t.take_changed(), None);
        t.feed(b"\x1b[3;2Hab");
        assert_eq!(t.take_changed(), Some((2, 2)));
        t.feed(b"\x1b[2;1H\x1b[K\x1b[5;1Hx");
        assert_eq!(t.take_changed(), Some((1, 4)));
        t.feed(b"\x1b[6;1H\n");
        assert_eq!(t.take_changed(), Some((0, 5)));
    }

    #[test]
    fn plain_text_prints_like_single_characters() {
        let text = b"abc\x1b[31mdefghijklmnop\x1b[2;2Hxy qrstuvwxyz0123456789 and more text";
        let (mut a, mut b) = (Term::new(7, 4), Term::new(7, 4));
        a.feed(text);
        for &c in text {
            b.byte(c);
        }
        assert_eq!((&a.screen, a.cursor), (&b.screen, b.cursor));
        assert_eq!(a.scrollback.len(), b.scrollback.len());
        for i in 0..a.scrollback.len() {
            assert_eq!(a.abs_line(i), b.abs_line(i));
        }
        assert_eq!(a.wrap_pending, b.wrap_pending);
    }

    #[test]
    fn resize_keeps_the_cursor_line() {
        let mut t = Term::new(4, 4);
        t.feed(b"a\r\nb\r\nc\r\nd");
        t.resize(6, 2);
        assert_eq!((row(&t, 0), row(&t, 1)), ("c".into(), "d".into()));
        assert_eq!(t.cursor, (1, 1));
        assert_eq!(t.scrollback.len(), 2);
    }
}
