//! Minesweeper. The first field that is opened is never a mine, nor next to one.

use std::time::Instant;

use crow_render::{Align, Color, Rect, Renderer, TextStyle, WEIGHT_BOLD};
use crow_theme::{ACCENT, FONT_DISPLAY, TEXT};
use crow_ui::app::{Button, Cx, Ev, Ui};
use crow_win32::msg::*;

use crate::cards::Rng;
use crate::{Clock, News, PLAY, T_FRAME};

/// Name, columns, rows, mines.
pub const LEVELS: [(&str, usize, usize, usize); 3] = [
    ("Beginner", 9, 9, 10),
    ("Intermediate", 16, 16, 40),
    ("Expert", 30, 16, 99),
];

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Cell {
    mine: bool,
    open: bool,
    flag: bool,
    /// Mines around it.
    near: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Fresh,
    Playing,
    Won,
    /// And where it went wrong.
    Lost(usize),
}

pub struct Mines {
    pub level: usize,
    cols: usize,
    rows: usize,
    mines: usize,
    cells: Vec<Cell>,
    pub phase: Phase,
    pub clock: Clock,
    news: Option<News>,
    /// When the fields that are opening began to, and where from.
    wave: Option<(Instant, usize)>,
    /// How many steps from there each field is (those that take part).
    steps: Vec<u16>,
    /// The field the mouse is on, or the keyboard.
    over: Option<usize>,
    keys: bool,
    /// The buttons that are down.
    left: bool,
    right: bool,
    /// Both were: the fields around are opened when they are let go.
    chord: bool,
    area: Rect,
    size: f32,
    font: Option<(f32, TextStyle)>,
}

/// Seconds a step of the wave takes.
const STEP: f32 = 0.018;
const FADE: f32 = 0.16;

impl Mines {
    pub fn new(level: usize) -> Self {
        let level = level.min(2);
        let (_, cols, rows, mines) = LEVELS[level];
        Self {
            level,
            cols,
            rows,
            mines,
            cells: vec![Cell::default(); cols * rows],
            phase: Phase::Fresh,
            clock: Clock::default(),
            news: None,
            wave: None,
            steps: vec![u16::MAX; cols * rows],
            over: None,
            keys: false,
            left: false,
            right: false,
            chord: false,
            area: Rect::default(),
            size: 0.0,
            font: None,
        }
    }

    pub fn take_news(&mut self) -> Option<News> {
        self.news.take()
    }

    fn around(&self, i: usize) -> impl Iterator<Item = usize> + use<> {
        let (x, y) = ((i % self.cols) as i32, (i / self.cols) as i32);
        let (cols, rows) = (self.cols as i32, self.rows as i32);
        (-1..=1)
            .flat_map(move |dy| (-1..=1).map(move |dx| (x + dx, y + dy)))
            .filter(move |&(nx, ny)| {
                (nx, ny) != (x, y) && (0..cols).contains(&nx) && (0..rows).contains(&ny)
            })
            .map(move |(nx, ny)| (ny * cols + nx) as usize)
    }

    /// Lays the mines, anywhere but at a field and around it.
    fn lay(&mut self, first: usize, rng: &mut Rng) {
        let near: Vec<usize> = self.around(first).collect();
        let mut free: Vec<usize> = (0..self.cells.len())
            .filter(|i| *i != first && !near.contains(i))
            .collect();
        rng.shuffle(&mut free);
        for &i in free.iter().take(self.mines) {
            self.cells[i].mine = true;
        }
        for i in 0..self.cells.len() {
            self.cells[i].near = self.around(i).filter(|&k| self.cells[k].mine).count() as u8;
        }
    }

    /// Opens fields, and from those with no mines around on.
    fn open(&mut self, from: &[usize]) {
        let mut todo: std::collections::VecDeque<(usize, u16)> =
            from.iter().map(|&i| (i, 0)).collect();
        self.steps.fill(u16::MAX);
        let mut hit = None;
        while let Some((i, n)) = todo.pop_front() {
            let c = &mut self.cells[i];
            if c.open || c.flag {
                continue;
            }
            c.open = true;
            self.steps[i] = n;
            if c.mine {
                hit = Some(i);
            } else if c.near == 0 {
                todo.extend(self.around(i).map(|k| (k, n + 1)));
            }
        }
        if let Some(i) = hit {
            self.phase = Phase::Lost(i);
            // The others show themselves, one ring after the other.
            let (x, y) = ((i % self.cols) as i32, (i / self.cols) as i32);
            for k in 0..self.cells.len() {
                if self.cells[k].mine && !self.cells[k].flag {
                    let (kx, ky) = ((k % self.cols) as i32, (k / self.cols) as i32);
                    self.steps[k] = (2 * (kx - x).abs().max((ky - y).abs())) as u16;
                    self.cells[k].open = true;
                }
            }
        } else if self.cells.iter().all(|c| c.open != c.mine) {
            self.phase = Phase::Won;
            for c in &mut self.cells {
                c.flag = c.mine;
            }
        }
    }

    fn after(&mut self, i: usize, cx: &Cx<'_>) {
        self.wave = Some((Instant::now(), i));
        cx.timer(T_FRAME, 10);
        match self.phase {
            Phase::Won => {
                self.clock.stop(cx);
                self.news = Some(News::Won(self.clock.secs()));
            }
            Phase::Lost(_) => self.clock.stop(cx),
            _ => {}
        }
    }

    fn dig(&mut self, i: usize, cx: &Cx<'_>) {
        if self.phase == Phase::Fresh {
            self.lay(i, &mut Rng::from_clock());
            self.phase = Phase::Playing;
            self.news = Some(News::Played);
            self.clock.start(cx);
        }
        if self.phase != Phase::Playing || self.cells[i].flag {
            return;
        }
        if self.cells[i].open {
            return self.dig_around(i, cx);
        }
        self.open(&[i]);
        self.after(i, cx);
    }

    /// Opens what is around a number all of whose mines have a flag.
    fn dig_around(&mut self, i: usize, cx: &Cx<'_>) {
        let c = self.cells[i];
        if self.phase != Phase::Playing || !c.open || c.near == 0 {
            return;
        }
        let around: Vec<usize> = self.around(i).collect();
        let flags = around.iter().filter(|&&k| self.cells[k].flag).count();
        let closed = around
            .iter()
            .any(|&k| !self.cells[k].open && !self.cells[k].flag);
        if flags == usize::from(c.near) && closed {
            self.open(&around);
            self.after(i, cx);
        }
    }

    fn mark(&mut self, i: usize) {
        if matches!(self.phase, Phase::Fresh | Phase::Playing) && !self.cells[i].open {
            self.cells[i].flag = !self.cells[i].flag;
        }
    }

    pub fn left_over(&self) -> i32 {
        self.mines as i32 - self.cells.iter().filter(|c| c.flag).count() as i32
    }

    pub fn started(&self) -> bool {
        self.phase == Phase::Playing
    }

    // --- The mouse and the keyboard ---

    fn origin(&self) -> (f32, f32) {
        (
            (self.area.x + (self.area.w - self.size * self.cols as f32) / 2.0).round(),
            (self.area.y + (self.area.h - self.size * self.rows as f32) / 2.0).round(),
        )
    }

    fn at(&self, x: f32, y: f32) -> Option<usize> {
        let (ox, oy) = self.origin();
        let (cx, cy) = (
            ((x - ox) / self.size).floor(),
            ((y - oy) / self.size).floor(),
        );
        let inside = cx >= 0.0 && cy >= 0.0 && cx < self.cols as f32 && cy < self.rows as f32;
        inside.then(|| cy as usize * self.cols + cx as usize)
    }

    pub fn on(&mut self, ev: &Ev, cx: &mut Cx<'_>) -> bool {
        match *ev {
            Ev::Timer(T_FRAME) => {
                let done = self.wave.is_none_or(|(t, _)| {
                    let most = self.steps.iter().filter(|s| **s != u16::MAX).max();
                    let all = f32::from(*most.unwrap_or(&0)) * STEP + FADE;
                    t.elapsed().as_secs_f32() > all
                });
                if done {
                    self.wave = None;
                    cx.stop(T_FRAME);
                }
            }
            Ev::Down { x, y, button, .. } => {
                self.keys = false;
                self.over = self.at(x, y);
                match button {
                    Button::Left => self.left = true,
                    Button::Right => {
                        self.right = true;
                        if !self.left
                            && let Some(i) = self.over
                        {
                            // A flag at once, where one can be; on a number, what a click
                            // of both buttons does.
                            if self.cells[i].open {
                                self.chord = true;
                            } else {
                                self.mark(i);
                            }
                        }
                    }
                    Button::Middle => self.chord = true,
                }
                self.chord |= self.left && self.right;
            }
            Ev::Move { x, y } => {
                let i = self.at(x, y);
                if self.keys || i == self.over {
                    if !self.keys {
                        return false;
                    }
                    self.keys = false;
                }
                self.over = i;
            }
            Ev::Up { x, y, button } => {
                let i = self.at(x, y);
                let chord = std::mem::take(&mut self.chord);
                let was = match button {
                    Button::Left => std::mem::take(&mut self.left),
                    Button::Right => std::mem::take(&mut self.right),
                    Button::Middle => true,
                };
                if chord {
                    (self.left, self.right) = (false, false);
                }
                if let Some(i) = i.filter(|_| was) {
                    if chord {
                        self.dig_around(i, cx);
                    } else if button == Button::Left {
                        self.dig(i, cx);
                    }
                }
            }
            Ev::Leave => {
                (self.left, self.right, self.chord) = (false, false, false);
                if !self.keys {
                    self.over = None;
                }
            }
            Ev::Key(vk) => {
                let i = self.over.unwrap_or(self.cells.len() / 2 + self.cols / 2);
                let (x, y) = (i % self.cols, i / self.cols);
                let to = match vk {
                    k if k == VK_LEFT.0 => (x.saturating_sub(1), y),
                    k if k == VK_RIGHT.0 => ((x + 1).min(self.cols - 1), y),
                    k if k == VK_UP.0 => (x, y.saturating_sub(1)),
                    k if k == VK_DOWN.0 => (x, (y + 1).min(self.rows - 1)),
                    0x20 => {
                        self.dig(i, cx);
                        (x, y)
                    }
                    0x46 => {
                        self.mark(i);
                        (x, y)
                    }
                    _ => return false,
                };
                self.keys = true;
                self.over = Some(to.1 * self.cols + to.0);
            }
            _ => return false,
        }
        true
    }

    // --- Drawing ---

    fn fit(&mut self, r: &Renderer, area: Rect) {
        self.area = area;
        let s = ((area.w - 32.0) / self.cols as f32).min((area.h - 32.0) / self.rows as f32);
        self.size = s.clamp(12.0, 46.0).floor();
        if self.font.as_ref().is_none_or(|f| f.0 != self.size)
            && let Ok(t) = r.text_style(
                FONT_DISPLAY,
                (self.size * 0.56).round(),
                WEIGHT_BOLD,
                Align::Center,
            )
            && let Ok(t) = t.untrimmed()
        {
            self.font = Some((self.size, t));
        }
    }

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        self.fit(ui.r, area);
        ui.hit(area, PLAY);
        let s = self.size;
        let (ox, oy) = self.origin();
        let white = |a| Color::rgba(255, 255, 255, a);
        let board = Rect::new(ox, oy, s * self.cols as f32, s * self.rows as f32);
        ui.c.fill_round_rect(board.inset(-8.0, -8.0), 12.0, Color::rgba(0, 0, 0, 0.28));
        let wave = self.wave.map(|w| w.0.elapsed().as_secs_f32());
        let playing = matches!(self.phase, Phase::Fresh | Phase::Playing);
        // Those that would be opened show as pressed.
        let mut pressed = Vec::new();
        if playing && let Some(i) = self.over {
            if self.chord {
                pressed.extend(self.around(i));
                pressed.push(i);
            } else if self.left {
                pressed.push(i);
            }
        }
        for (i, c) in self.cells.iter().enumerate() {
            let x = ox + (i % self.cols) as f32 * s;
            let y = oy + (i / self.cols) as f32 * s;
            let r = Rect::new(x + 1.0, y + 1.0, s - 2.0, s - 2.0);
            let k = (s * 0.16).min(6.0);
            // How far it is open.
            let t = match (c.open, wave) {
                (false, _) => 0.0,
                (true, Some(w)) if self.steps[i] != u16::MAX => {
                    ((w - f32::from(self.steps[i]) * STEP) / FADE).clamp(0.0, 1.0)
                }
                _ => 1.0,
            };
            if t < 1.0 {
                let down = pressed.contains(&i) && !c.flag;
                let hot = playing && self.over == Some(i) && !self.keys;
                let (a, b) = match (down, hot) {
                    (true, _) => (0.10, 0.08),
                    (_, true) => (0.32, 0.24),
                    _ => (0.24, 0.15),
                };
                let lift = 1.0 - t;
                ui.c.fill_round_rect_vgradient(
                    r,
                    k,
                    Color::rgba(120, 170, 255, a * lift),
                    Color::rgba(96, 140, 235, b * lift),
                );
                if !down {
                    let edge = Rect::new(r.x + k, r.y + 0.5, r.w - 2.0 * k, 1.0);
                    ui.c.fill_rect(edge, white(0.22 * lift));
                }
            }
            if t > 0.0 {
                ui.c.fill_round_rect(r, k, white(0.045 * t));
            }
            if c.open && c.mine && t > 0.0 {
                let here = self.phase == Phase::Lost(i);
                if here {
                    ui.c.fill_round_rect(r, k, Color::rgba(220, 50, 50, 0.85 * t));
                }
                mine(ui, x + s / 2.0, y + s / 2.0, s * 0.26, t);
            } else if c.open && c.near > 0 {
                let color = match c.near {
                    1 => Color::rgba(90, 170, 255, t),
                    2 => Color::rgba(96, 211, 122, t),
                    3 => Color::rgba(255, 107, 107, t),
                    4 => Color::rgba(180, 142, 255, t),
                    5 => Color::rgba(255, 180, 84, t),
                    6 => Color::rgba(77, 208, 225, t),
                    7 => Color::rgba(245, 245, 247, t),
                    _ => Color::rgba(170, 170, 180, t),
                };
                if let Some((_, f)) = &self.font {
                    let n = [u16::from(b'0') + u16::from(c.near)];
                    ui.c.text(&n, f, r, color);
                }
            } else if c.flag {
                flag(ui, x + s / 2.0, y + s / 2.0, s * 0.5);
                if matches!(self.phase, Phase::Lost(_)) && !c.mine {
                    // It was in the wrong place.
                    let d = s * 0.26;
                    let (cx, cy) = (x + s / 2.0, y + s / 2.0);
                    let red = Color::rgba(255, 70, 70, 1.0);
                    ui.c.line((cx - d, cy - d), (cx + d, cy + d), red, s * 0.09);
                    ui.c.line((cx - d, cy + d), (cx + d, cy - d), red, s * 0.09);
                }
            }
            if self.keys && playing && self.over == Some(i) {
                ui.c.stroke_round_rect(r, k, ACCENT, 2.0);
            }
        }
    }

    // --- Kept for the next time ---

    pub fn to_text(&self) -> String {
        let cells: String = self
            .cells
            .iter()
            .map(|c| match (c.mine, c.open, c.flag) {
                (false, false, false) => '.',
                (false, true, _) => 'o',
                (false, false, true) => 'f',
                (true, _, false) => 'm',
                (true, _, true) => 'F',
            })
            .collect();
        format!("{} {} {cells}", self.level, self.clock.secs())
    }

    pub fn from_text(s: &str) -> Option<Self> {
        let mut it = s.split(' ');
        let level: usize = it.next()?.parse().ok()?;
        let secs = it.next()?.parse().ok()?;
        let mut m = Self::new(level);
        let cells = it.next()?;
        if cells.chars().count() != m.cells.len() || level > 2 {
            return None;
        }
        for (c, t) in m.cells.iter_mut().zip(cells.chars()) {
            *c = Cell {
                mine: matches!(t, 'm' | 'F'),
                open: t == 'o',
                flag: matches!(t, 'f' | 'F'),
                near: 0,
            };
        }
        if m.cells.iter().filter(|c| c.mine).count() != m.mines {
            return None;
        }
        for i in 0..m.cells.len() {
            m.cells[i].near = m.around(i).filter(|&k| m.cells[k].mine).count() as u8;
        }
        m.phase = Phase::Playing;
        m.clock = Clock::at(secs);
        Some(m)
    }

    /// Something to look at.
    pub fn demo(&mut self, lost: bool) {
        let first = self.cols * 2 + 2;
        self.lay(first, &mut Rng(11));
        self.phase = Phase::Playing;
        self.open(&[first]);
        for k in 0..self.cells.len() {
            if self.cells[k].mine && self.around(k).any(|n| self.cells[n].open) && k % 3 != 0 {
                self.cells[k].flag = true;
            }
        }
        if lost
            && let Some(k) =
                (0..self.cells.len()).find(|&k| self.cells[k].mine && !self.cells[k].flag)
        {
            self.open(&[k]);
        }
    }
}

fn mine(ui: &mut Ui<'_, '_>, x: f32, y: f32, r: f32, a: f32) {
    let dark = Color::rgba(236, 238, 245, a);
    for i in 0..4 {
        let t = i as f32 * std::f32::consts::FRAC_PI_4;
        let (dx, dy) = (t.cos() * r * 1.35, t.sin() * r * 1.35);
        ui.c.line((x - dx, y - dy), (x + dx, y + dy), dark, r * 0.28);
    }
    ui.c.fill_ellipse(x, y, r, r, dark);
    let shine = Color::rgba(40, 44, 56, a);
    ui.c.fill_ellipse(x - r * 0.3, y - r * 0.3, r * 0.26, r * 0.26, shine);
}

fn flag(ui: &mut Ui<'_, '_>, x: f32, y: f32, s: f32) {
    let pole = x + s * 0.12;
    ui.c.line((pole, y - s * 0.5), (pole, y + s * 0.42), TEXT, s * 0.1);
    let cloth = [
        (pole + s * 0.02, y - s * 0.52),
        (pole + s * 0.02, y + s * 0.06),
        (pole - s * 0.58, y - s * 0.22),
    ];
    ui.c.fill_polygon(&cloth, Color::rgba(255, 82, 82, 1.0));
    let foot = Rect::new(x - s * 0.28, y + s * 0.36, s * 0.74, s * 0.12);
    ui.c.fill_round_rect(foot, s * 0.05, TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_is_never_a_mine() {
        for seed in 0..200 {
            let mut m = Mines::new(seed % 3);
            let first = seed * 7 % m.cells.len();
            m.lay(first, &mut Rng(seed as u64));
            assert_eq!(m.cells.iter().filter(|c| c.mine).count(), m.mines);
            assert_eq!(m.cells[first].near, 0);
            assert!(!m.cells[first].mine);
        }
    }

    /// Opening everything that is no mine wins; a mine loses.
    #[test]
    fn won_and_lost() {
        let mut m = Mines::new(0);
        m.lay(40, &mut Rng(3));
        m.phase = Phase::Playing;
        for i in 0..m.cells.len() {
            if !m.cells[i].mine && !m.cells[i].open {
                assert_eq!(m.phase, Phase::Playing);
                m.open(&[i]);
            }
        }
        assert_eq!(m.phase, Phase::Won);
        assert_eq!(m.left_over(), 0);
        let mut m = Mines::new(1);
        m.lay(40, &mut Rng(3));
        m.phase = Phase::Playing;
        let k = m.cells.iter().position(|c| c.mine).unwrap();
        m.mark(k);
        m.open(&[k]);
        assert_eq!(m.phase, Phase::Playing); // a flag keeps it shut
        m.mark(k);
        m.open(&[k]);
        assert_eq!(m.phase, Phase::Lost(k));
    }

    #[test]
    fn comes_back() {
        let mut m = Mines::new(2);
        m.demo(false);
        let b = Mines::from_text(&m.to_text()).unwrap();
        assert_eq!(b.cells, m.cells);
        assert!(Mines::from_text("0 0 ...").is_none());
        assert!(Mines::from_text("7 0 ...").is_none());
    }
}
