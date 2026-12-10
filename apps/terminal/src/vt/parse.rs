//! Control sequences: telling them apart, and what each does.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum State {
    #[default]
    Ground,
    Esc,
    /// ESC and an intermediate ('(', '#', ...).
    EscInter,
    Csi,
    /// A CSI that makes no sense, up to its end.
    CsiIgnore,
    /// OSC, DCS and their like, up to BEL or ST.
    Text,
    /// ESC in one of them: the start of ST, or of something else.
    TextEsc,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Kind {
    Osc,
    Dcs,
    /// SOS, PM, APC.
    #[default]
    Other,
}

/// A number of a control sequence, and whether a colon was before it.
#[derive(Clone, Copy, Debug)]
struct Param {
    n: u16,
    sub: bool,
}

#[derive(Debug, Default)]
pub struct Parser {
    state: State,
    params: Vec<Param>,
    number: Option<u32>,
    sub: bool,
    private: Option<u8>,
    inter: Option<u8>,
    kind: Kind,
    text: Vec<u8>,
    utf8: Vec<u8>,
}

/// More numbers than any sequence has.
const PARAMS: usize = 32;
/// The longest text of an OSC (the clipboard's).
const TEXT: usize = 1 << 20;

impl Parser {
    /// What comes next is text, unless it is a control character.
    pub fn idle(&self) -> bool {
        self.state == State::Ground && self.utf8.is_empty()
    }

    fn push(&mut self) {
        let n = self.number.take().unwrap_or(0).min(65_535) as u16;
        if self.params.len() < PARAMS {
            self.params.push(Param { n, sub: self.sub });
        }
    }

    /// Number `i`, or `default` when it is 0 or not there.
    fn p(&self, i: usize, default: usize) -> usize {
        match self.params.get(i) {
            Some(p) if p.n != 0 => p.n as usize,
            _ => default,
        }
    }
}

impl Term {
    pub(super) fn byte(&mut self, b: u8) {
        match self.parser.state {
            State::Ground => self.ground(b),
            State::Esc => self.esc(b),
            State::EscInter => match b {
                0x1B => self.parser.state = State::Esc,
                0x18 | 0x1A => self.parser.state = State::Ground,
                0x00..=0x1F => self.control(b),
                0x20..=0x2F => {}
                _ => {
                    self.parser.state = State::Ground;
                    self.esc_inter(b);
                }
            },
            State::Csi => self.csi_byte(b),
            State::CsiIgnore => match b {
                0x1B => self.parser.state = State::Esc,
                0x18 | 0x1A | 0x40..=0x7E => self.parser.state = State::Ground,
                0x00..=0x1F => self.control(b),
                _ => {}
            },
            State::Text => match b {
                0x07 if self.parser.kind == Kind::Osc => self.end_text("\x07"),
                0x1B => self.parser.state = State::TextEsc,
                0x18 | 0x1A => {
                    self.parser.text.clear();
                    self.parser.state = State::Ground;
                }
                _ => {
                    let keep = self.parser.kind != Kind::Other;
                    if keep && self.parser.text.len() <= TEXT {
                        self.parser.text.push(b);
                    }
                }
            },
            State::TextEsc => {
                if b == b'\\' {
                    self.end_text("\x1b\\");
                } else {
                    self.parser.text.clear();
                    self.parser.state = State::Esc;
                    self.esc(b);
                }
            }
        }
    }

    fn ground(&mut self, b: u8) {
        if !self.parser.utf8.is_empty() || b >= 0x80 {
            return self.utf8_byte(b);
        }
        match b {
            0x1B => self.parser.state = State::Esc,
            0x00..=0x1F | 0x7F => self.control(b),
            _ => self.print(b as char),
        }
    }

    fn control(&mut self, b: u8) {
        self.last_char = None;
        match b {
            0x07 => self.bell = true,
            0x08 => {
                self.cursor.1 = self.cursor.1.saturating_sub(1);
                self.wrap_pending = false;
            }
            b'\t' => self.tab(),
            b'\n' | 0x0B | 0x0C => {
                self.linefeed();
                if self.modes.newline {
                    self.cursor.1 = 0;
                }
            }
            b'\r' => {
                self.cursor.1 = 0;
                self.wrap_pending = false;
            }
            0x0E => self.shift = 1,
            0x0F => self.shift = 0,
            _ => {}
        }
    }

    fn utf8_byte(&mut self, b: u8) {
        let need = |first: u8| match first {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 0,
        };
        let Some(&first) = self.parser.utf8.first() else {
            match need(b) {
                0 => self.print('\u{FFFD}'),
                _ => self.parser.utf8.push(b),
            }
            return;
        };
        if b & 0xC0 != 0x80 {
            // A broken sequence: replace it and handle this byte afresh.
            self.parser.utf8.clear();
            self.print('\u{FFFD}');
            return self.ground(b);
        }
        self.parser.utf8.push(b);
        if self.parser.utf8.len() == need(first) {
            let c = std::str::from_utf8(&self.parser.utf8).ok();
            let c = c.and_then(|s| s.chars().next()).unwrap_or('\u{FFFD}');
            self.parser.utf8.clear();
            if !c.is_control() {
                self.print(c);
            }
        }
    }

    fn esc(&mut self, b: u8) {
        self.parser.state = State::Ground;
        if b != b'[' {
            self.last_char = None;
        }
        match b {
            b'[' => {
                let p = &mut self.parser;
                p.params.clear();
                (p.number, p.sub) = (None, false);
                (p.private, p.inter) = (None, None);
                p.state = State::Csi;
            }
            b']' | b'P' | b'X' | b'^' | b'_' => {
                self.parser.text.clear();
                self.parser.kind = match b {
                    b']' => Kind::Osc,
                    b'P' => Kind::Dcs,
                    _ => Kind::Other,
                };
                self.parser.state = State::Text;
            }
            0x20..=0x2F => {
                self.parser.inter = Some(b);
                self.parser.state = State::EscInter;
            }
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'=' => self.modes.app_keypad = true,
            b'>' => self.modes.app_keypad = false,
            b'D' => self.linefeed(),
            b'E' => {
                self.cursor.1 = 0;
                self.linefeed();
            }
            b'H' => self.tabs[self.cursor.1] = true,
            b'M' => self.reverse_index(),
            b'Z' => self.who(),
            b'c' => self.reset(),
            0x1B => self.parser.state = State::Esc,
            0x18 | 0x1A => {}
            0x00..=0x1F => {
                self.control(b);
                self.parser.state = State::Esc;
            }
            _ => {}
        }
    }

    fn esc_inter(&mut self, b: u8) {
        match (self.parser.inter, b) {
            (Some(b'('), _) => self.lines[0] = b == b'0',
            (Some(b')'), _) => self.lines[1] = b == b'0',
            // DECALN: a screen of E's.
            (Some(b'#'), b'8') => {
                let e = Cell {
                    ch: 'E',
                    ..Cell::default()
                };
                for line in &mut self.screen {
                    line.fill(e);
                }
                (self.top, self.bottom) = (0, self.rows - 1);
                self.modes.origin = false;
                self.move_to(0, 0);
                self.touch_all();
            }
            _ => {}
        }
    }

    fn csi_byte(&mut self, b: u8) {
        let p = &mut self.parser;
        match b {
            b'0'..=b'9' if p.inter.is_none() => {
                let n = p.number.unwrap_or(0) * 10 + u32::from(b - b'0');
                p.number = Some(n.min(65_535));
            }
            b';' | b':' if p.inter.is_none() => {
                p.push();
                p.sub = b == b':';
                // There is a number after it, if only 0.
                p.number = Some(0);
            }
            b'<'..=b'?' if p.params.is_empty() && p.number.is_none() && p.private.is_none() => {
                p.private = Some(b);
            }
            0x30..=0x3F => p.state = State::CsiIgnore,
            0x20..=0x2F => p.inter = Some(b),
            0x40..=0x7E => {
                if p.number.is_some() {
                    p.push();
                }
                p.state = State::Ground;
                self.csi(b);
            }
            0x1B => p.state = State::Esc,
            0x18 | 0x1A => p.state = State::Ground,
            0x00..=0x1F => self.control(b),
            _ => {}
        }
    }

    fn csi(&mut self, f: u8) {
        if f != b'b' {
            self.last_char = None;
        }
        let first = self.parser.params.first().map_or(0, |p| p.n as usize);
        match (self.parser.private, self.parser.inter, f) {
            (None, None, f) => self.csi_plain(f, self.parser.p(0, 1)),
            (Some(b'?'), None, b'h' | b'l') => {
                for i in 0..self.parser.params.len() {
                    self.mode(self.parser.params[i].n, f == b'h');
                }
            }
            (Some(b'?'), None, b'J') => self.erase_display(first),
            (Some(b'?'), None, b'K') => self.erase_line(first),
            (Some(b'?'), None, b'n') if first == 6 => {
                let (r, c) = self.told_cursor();
                self.reply(&format!("\x1b[?{r};{c}R"));
            }
            (Some(b'?'), Some(b'$'), b'p') => {
                let state = self.mode_state(first as u16);
                self.reply(&format!("\x1b[?{first};{state}$y"));
            }
            (None, Some(b'$'), b'p') => {
                let state = match first {
                    4 => 2 - u8::from(self.modes.insert),
                    20 => 2 - u8::from(self.modes.newline),
                    _ => 0,
                };
                self.reply(&format!("\x1b[{first};{state}$y"));
            }
            (Some(b'>'), None, b'c') => self.reply("\x1b[>0;10;1c"),
            (Some(b'='), None, b'c') => self.reply("\x1bP!|00000000\x1b\\"),
            (Some(b'>'), None, b'q') => {
                let v = concat!("\x1bP>|CrowShell ", env!("CARGO_PKG_VERSION"), "\x1b\\");
                self.reply(v);
            }
            (None, Some(b'!'), b'p') => self.soft_reset(),
            (None, Some(b' '), b'q') => {
                self.modes.shape = match first {
                    1 | 2 => Shape::Block,
                    3 | 4 => Shape::Underline,
                    5 | 6 => Shape::Bar,
                    _ => Shape::Own,
                };
                self.modes.blink = (first > 0).then_some(first % 2 == 1);
                self.touch(self.cursor.0, self.cursor.0);
            }
            _ => {}
        }
    }

    /// What we are: a terminal with colors that can set the clipboard.
    fn who(&mut self) {
        self.reply("\x1b[?61;6;7;22;23;24;28;32;52c");
    }

    /// The cursor's place as programs count.
    fn told_cursor(&self) -> (usize, usize) {
        let top = if self.modes.origin { self.top } else { 0 };
        (self.cursor.0.saturating_sub(top) + 1, self.cursor.1 + 1)
    }

    fn csi_plain(&mut self, f: u8, n: usize) {
        let last_row = self.rows - 1;
        let last_col = self.cols - 1;
        let (r, c) = self.cursor;
        let first = self.parser.params.first().map_or(0, |p| p.n as usize);
        match f {
            b'@' => self.insert(r, c, n),
            b'A' => self.cursor.0 = r.saturating_sub(n).max(self.top_for_move()),
            b'B' | b'e' => self.cursor.0 = (r + n).min(self.bottom_for_move()),
            b'C' | b'a' => self.cursor.1 = (c + n).min(last_col),
            b'D' | b'j' => self.cursor.1 = c.saturating_sub(n),
            b'k' => self.cursor.0 = r.saturating_sub(n).max(self.top_for_move()),
            b'E' => self.cursor = ((r + n).min(self.bottom_for_move()), 0),
            b'F' => self.cursor = (r.saturating_sub(n).max(self.top_for_move()), 0),
            b'G' | b'`' => self.cursor.1 = (n - 1).min(last_col),
            b'H' | b'f' => {
                self.painting = self.settling && self.parser.params.is_empty();
                self.move_to(n - 1, self.parser.p(1, 1) - 1);
            }
            b'I' => (0..n.min(self.cols)).for_each(|_| self.tab()),
            b'Z' => (0..n.min(self.cols)).for_each(|_| self.tab_back()),
            b'd' => self.move_to(n - 1, c),
            b'J' => self.erase_display(first),
            b'K' => self.erase_line(first),
            b'L' | b'M' => {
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
            b'P' => self.delete(r, c, n),
            b'X' => self.erase(r, c, c + n),
            b'S' => self.scroll_up(n),
            // With more numbers it is about highlighting with the mouse.
            b'T' if self.parser.params.len() <= 1 => self.scroll_down(n),
            b'b' => {
                let Some(ch) = self.last_char.take() else {
                    return;
                };
                for _ in 0..n.min(self.cols * self.rows) {
                    self.print(ch);
                }
                self.last_char = None;
                return;
            }
            b'g' => match first {
                0 => self.tabs[c] = false,
                3 => self.tabs.fill(false),
                _ => {}
            },
            b'h' | b'l' => {
                for i in 0..self.parser.params.len() {
                    match self.parser.params[i].n {
                        4 => self.modes.insert = f == b'h',
                        20 => self.modes.newline = f == b'h',
                        _ => {}
                    }
                }
            }
            b'm' => self.sgr(),
            b'n' => match first {
                5 => self.reply("\x1b[0n"),
                6 => {
                    let (r, c) = self.told_cursor();
                    self.reply(&format!("\x1b[{r};{c}R"));
                }
                _ => {}
            },
            b'c' if first == 0 => self.who(),
            b'r' => {
                let top = n - 1;
                let bottom = self.parser.p(1, self.rows).min(self.rows) - 1;
                if top < bottom {
                    (self.top, self.bottom) = (top, bottom);
                } else {
                    (self.top, self.bottom) = (0, last_row);
                }
                self.move_to(0, 0);
            }
            b's' if self.parser.params.is_empty() => self.save_cursor(),
            b'u' => return self.restore_cursor(),
            b't' => self.window(first),
            _ => {}
        }
        if !matches!(
            f,
            b'm' | b'n' | b'c' | b'h' | b'l' | b's' | b't' | b'g' | b'I'
        ) {
            self.wrap_pending = false;
        }
    }

    /// CSI t: the window.
    fn window(&mut self, what: usize) {
        match what {
            8 if self.follow_size => {
                let (rows, cols) = (self.parser.p(1, 0), self.parser.p(2, 0));
                if (1..=1000).contains(&rows) && (2..=2000).contains(&cols) {
                    self.resize(cols, rows);
                }
            }
            18 => self.reply(&format!("\x1b[8;{};{}t", self.rows, self.cols)),
            22 if self.titles.len() < 10 => self.titles.push(self.title.clone()),
            23 => {
                if let Some(t) = self.titles.pop() {
                    self.title = t;
                }
            }
            _ => {}
        }
    }

    /// Turns a DEC private mode on or off.
    fn mode(&mut self, n: u16, on: bool) {
        let m = &mut self.modes;
        match n {
            1 => m.app_cursor = on,
            5 => {
                m.reverse = on;
                self.touch_all();
            }
            6 => {
                m.origin = on;
                self.move_to(0, 0);
            }
            7 => {
                m.wrap = on;
                if !on {
                    self.wrap_pending = false;
                }
            }
            9 | 1000 | 1002 | 1003 => {
                let kind = match n {
                    9 => Mouse::Presses,
                    1000 => Mouse::Buttons,
                    1002 => Mouse::Drags,
                    _ => Mouse::Moves,
                };
                m.mouse = if on { kind } else { Mouse::Off };
            }
            12 => m.blink = Some(on),
            25 => {
                m.cursor_visible = on;
                self.painting &= !on;
                self.touch(self.cursor.0, self.cursor.0);
            }
            66 => m.app_keypad = on,
            1004 => m.focus = on,
            1006 => m.sgr_mouse = on,
            1007 => m.alternate_scroll = on,
            2004 => m.bracketed_paste = on,
            2026 => m.sync = on,
            9001 => m.win32_input = on,
            47 | 1047 => self.show_alt(on),
            1048 if on => self.save_cursor(),
            1048 => self.restore_cursor(),
            1049 => {
                if on && self.main.is_none() {
                    self.save_cursor();
                    self.show_alt(true);
                } else if !on && self.main.is_some() {
                    self.show_alt(false);
                    self.restore_cursor();
                }
            }
            _ => {}
        }
    }

    /// 1: on, 2: off, 0: unknown.
    fn mode_state(&self, n: u16) -> u8 {
        let m = &self.modes;
        let on = match n {
            1 => m.app_cursor,
            5 => m.reverse,
            6 => m.origin,
            7 => m.wrap,
            9 => m.mouse == Mouse::Presses,
            12 => m.blink == Some(true),
            25 => m.cursor_visible,
            47 | 1047 | 1049 => self.main.is_some(),
            66 => m.app_keypad,
            1000 => m.mouse == Mouse::Buttons,
            1002 => m.mouse == Mouse::Drags,
            1003 => m.mouse == Mouse::Moves,
            1004 => m.focus,
            1006 => m.sgr_mouse,
            1007 => m.alternate_scroll,
            2004 => m.bracketed_paste,
            2026 => m.sync,
            9001 => m.win32_input,
            _ => return 0,
        };
        if on { 1 } else { 2 }
    }

    fn sgr(&mut self) {
        if self.parser.params.is_empty() {
            self.attr = Attr {
                extra: self.attr.extra,
                ..Attr::default()
            };
            self.under_color(Color::Default);
            return;
        }
        let params = std::mem::take(&mut self.parser.params);
        let mut i = 0;
        while i < params.len() {
            // The numbers after colons belong to the one before them.
            let subs = params[i + 1..].iter().take_while(|p| p.sub).count();
            let sub: Vec<u16> = params[i + 1..][..subs].iter().map(|p| p.n).collect();
            let p = params[i].n;
            i += 1 + subs;
            let a = &mut self.attr;
            match p {
                0 => {
                    *a = Attr {
                        extra: a.extra,
                        ..Attr::default()
                    };
                    self.under_color(Color::Default);
                }
                1 => a.flags |= BOLD,
                2 => a.flags |= DIM,
                3 => a.flags |= ITALIC,
                4 => {
                    a.flags &= !(UNDERLINE | UNDER_STYLES);
                    a.flags |= match sub.first() {
                        Some(0) => 0,
                        Some(2) => UNDERLINE | UNDER_DOUBLE,
                        Some(3) => UNDERLINE | UNDER_CURLY,
                        Some(4 | 5) => UNDERLINE | UNDER_DOTTED,
                        _ => UNDERLINE,
                    };
                }
                7 => a.flags |= INVERSE,
                8 => a.flags |= HIDDEN,
                9 => a.flags |= STRIKE,
                21 => a.flags = a.flags & !UNDER_STYLES | UNDERLINE | UNDER_DOUBLE,
                22 => a.flags &= !(BOLD | DIM),
                23 => a.flags &= !ITALIC,
                24 => a.flags &= !(UNDERLINE | UNDER_STYLES),
                27 => a.flags &= !INVERSE,
                28 => a.flags &= !HIDDEN,
                29 => a.flags &= !STRIKE,
                30..=37 => a.fg = Color::Indexed((p - 30) as u8),
                39 => a.fg = Color::Default,
                40..=47 => a.bg = Color::Indexed((p - 40) as u8),
                49 => a.bg = Color::Default,
                53 => a.flags |= OVERLINE,
                55 => a.flags &= !OVERLINE,
                59 => self.under_color(Color::Default),
                90..=97 => a.fg = Color::Indexed((p - 90 + 8) as u8),
                100..=107 => a.bg = Color::Indexed((p - 100 + 8) as u8),
                38 | 48 | 58 => {
                    let byte = |n: u16| n.min(255) as u8;
                    let color = if subs > 0 {
                        match sub[..] {
                            [5, n, ..] => Some(Color::Indexed(byte(n))),
                            // With and without the color space.
                            [2, _, r, g, b, ..] => Some(Color::Rgb(byte(r), byte(g), byte(b))),
                            [2, r, g, b] => Some(Color::Rgb(byte(r), byte(g), byte(b))),
                            _ => None,
                        }
                    } else {
                        let g = |k: usize| byte(params.get(i + k).map_or(0, |p| p.n));
                        match params.get(i).map(|p| p.n) {
                            Some(5) => {
                                let c = Color::Indexed(g(1));
                                i += 2;
                                Some(c)
                            }
                            Some(2) => {
                                let c = Color::Rgb(g(1), g(2), g(3));
                                i += 4;
                                Some(c)
                            }
                            _ => None,
                        }
                    };
                    match (p, color) {
                        (38, Some(c)) => self.attr.fg = c,
                        (48, Some(c)) => self.attr.bg = c,
                        (_, Some(c)) => self.under_color(c),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn under_color(&mut self, c: Color) {
        let now = self.extra_now();
        if now.under != c {
            self.set_extra(Extra { under: c, ..now });
        }
    }

    // --- OSC and DCS --------------------------------------------------------------------------

    fn end_text(&mut self, end: &str) {
        self.parser.state = State::Ground;
        let text = std::mem::take(&mut self.parser.text);
        if text.len() > TEXT {
            return;
        }
        let s = String::from_utf8_lossy(&text);
        match self.parser.kind {
            Kind::Osc => self.osc(&s, end),
            Kind::Dcs => self.dcs(&s),
            Kind::Other => {}
        }
    }

    fn osc(&mut self, s: &str, end: &str) {
        let (code, text) = s.split_once(';').unwrap_or((s, ""));
        match code {
            "0" | "2" => {
                let t: String = text.chars().filter(|c| !c.is_control()).take(500).collect();
                self.title = Some(t);
            }
            "4" => {
                let mut it = text.split(';');
                while let (Some(i), Some(spec)) = (it.next(), it.next()) {
                    if let Ok(i) = i.parse::<u8>() {
                        self.color(ColorSlot::Index(i), &format!("4;{i}"), spec, end);
                    }
                }
            }
            "10" | "11" | "12" => {
                let slots = [ColorSlot::Fg, ColorSlot::Bg, ColorSlot::Cursor];
                let from = usize::from(code.as_bytes()[1] - b'0');
                for (k, spec) in text.split(';').enumerate() {
                    if let Some(slot) = slots.get(from + k) {
                        self.color(*slot, &format!("{}", 10 + from + k), spec, end);
                    }
                }
            }
            "104" => {
                if text.is_empty() {
                    self.changed_colors
                        .retain(|s, _| !matches!(s, ColorSlot::Index(_)));
                }
                for i in text.split(';').filter_map(|i| i.parse().ok()) {
                    self.changed_colors.remove(&ColorSlot::Index(i));
                }
                self.touch_all();
            }
            "110" | "111" | "112" => {
                let slot = match code {
                    "110" => ColorSlot::Fg,
                    "111" => ColorSlot::Bg,
                    _ => ColorSlot::Cursor,
                };
                self.changed_colors.remove(&slot);
                self.touch_all();
            }
            "7" => {
                if let Some(f) = folder_of_url(text) {
                    self.folder = Some(f);
                }
            }
            "8" => {
                let (how, uri) = text.split_once(';').unwrap_or(("", ""));
                let id = how.split(':').find_map(|p| p.strip_prefix("id="));
                let now = self.extra_now();
                let link = (!uri.is_empty())
                    .then(|| (id.unwrap_or_default().to_string(), uri.to_string()));
                if link != now.link {
                    self.set_extra(Extra { link, ..now });
                }
            }
            "9" => self.osc9(text),
            "52" => {
                // Only setting it: what is on the clipboard is nobody's business.
                let data = text.split_once(';').map_or("", |t| t.1);
                if let Some(t) = base64(data).and_then(|b| String::from_utf8(b).ok())
                    && !t.is_empty()
                {
                    self.clipboard = Some(t);
                }
            }
            "133" => {
                let mark = match text.chars().next() {
                    Some('A') => PROMPT,
                    Some('C') => OUTPUT,
                    _ => return,
                };
                let r = self.cursor.0;
                self.line_mut(r)[0].bits |= mark;
            }
            _ => {}
        }
    }

    /// ConEmu's: the folder, and how far something is.
    fn osc9(&mut self, text: &str) {
        let (what, rest) = text.split_once(';').unwrap_or((text, ""));
        match what {
            "9" => {
                let f = rest.trim().trim_matches('"');
                if !f.is_empty() && !f.contains(char::is_control) {
                    self.folder = Some(f.to_string());
                }
            }
            "4" => {
                let mut it = rest
                    .split(';')
                    .map(|n| n.trim().parse::<u32>().unwrap_or(0));
                let (state, n) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
                self.progress = match state {
                    1 | 4 => Progress::Done(n.min(100) as u8),
                    2 => Progress::Failed,
                    3 => Progress::Busy,
                    _ => Progress::None,
                };
            }
            _ => {}
        }
    }

    /// Sets a color, or tells what it is.
    fn color(&mut self, slot: ColorSlot, code: &str, spec: &str, end: &str) {
        if spec == "?" {
            let (r, g, b) = self.slot(slot);
            let wide = |v: u8| u16::from(v) * 257;
            let (r, g, b) = (wide(r), wide(g), wide(b));
            self.reply(&format!("\x1b]{code};rgb:{r:04x}/{g:04x}/{b:04x}{end}"));
        } else if let Some(c) = color_of(spec) {
            self.changed_colors.insert(slot, c);
            self.touch_all();
        }
    }

    fn dcs(&mut self, s: &str) {
        if let Some(what) = s.strip_prefix("$q") {
            // How something is set (DECRQSS).
            let now = match what {
                "m" => "0m".to_string(),
                "r" => format!("{};{}r", self.top + 1, self.bottom + 1),
                " q" => {
                    let n = match self.modes.shape {
                        Shape::Own => 0,
                        Shape::Block => 2,
                        Shape::Underline => 4,
                        Shape::Bar => 6,
                    };
                    let blinks = n > 0 && self.modes.blink == Some(true);
                    format!("{} q", n - u8::from(blinks))
                }
                _ => return self.reply("\x1bP0$r\x1b\\"),
            };
            self.reply(&format!("\x1bP1$r{now}\x1b\\"));
        } else if s.starts_with("+q") {
            self.reply("\x1bP0+r\x1b\\");
        }
    }
}

/// "#rgb", "#rrggbb", "rgb:rr/gg/bb" (with one to four digits).
pub fn color_of(spec: &str) -> Option<Rgb> {
    let part = |s: &str| {
        if !(1..=4).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let max = (1u32 << (4 * s.len())) - 1;
        Some((u32::from_str_radix(s, 16).ok()? * 255 / max) as u8)
    };
    if let Some(hex) = spec.strip_prefix('#') {
        if !hex.is_ascii() || !matches!(hex.len(), 3 | 6 | 9 | 12) {
            return None;
        }
        let n = hex.len() / 3;
        return Some((
            part(&hex[..n])?,
            part(&hex[n..2 * n])?,
            part(&hex[2 * n..])?,
        ));
    }
    let mut it = spec.strip_prefix("rgb:")?.split('/');
    let c = (part(it.next()?)?, part(it.next()?)?, part(it.next()?)?);
    it.next().is_none().then_some(c)
}

/// The Windows folder a file URL stands for ("file://pc/C:/Users", "file:///c/Users").
pub fn folder_of_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    let path = &rest[rest.find('/')?..];
    let mut bytes = Vec::new();
    let mut it = path.bytes();
    while let Some(b) = it.next() {
        if b == b'%' {
            let hex = [it.next()?, it.next()?];
            let hex = std::str::from_utf8(&hex).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    let path = String::from_utf8(bytes).ok()?;
    windows_path(&path)
}

/// "/C:/Users" and "/c/Users" as Windows writes them.
pub fn windows_path(p: &str) -> Option<String> {
    let t = p.trim_start_matches('/');
    let b = t.as_bytes();
    let drive = *b.first()?;
    if !drive.is_ascii_alphabetic() || p.contains(char::is_control) {
        return None;
    }
    let rest = match b.get(1) {
        Some(b':') => &t[2..],
        Some(b'/') => &t[1..],
        None => "",
        _ => return None,
    };
    let rest = rest.replace('/', "\\");
    let rest = if rest.is_empty() { "\\" } else { &rest };
    Some(format!("{}:{rest}", drive.to_ascii_uppercase() as char))
}

/// What base64 text stands for.
fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}
