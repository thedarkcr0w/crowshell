//! Pinball: a table of our own, a town at night that crows live in. Light C, R, O and W for a
//! greater bonus, put the lanterns out, light the windows: then the nest is open, and a ball
//! in it brings out the flock.
//!
//! Left and right arrow (or Z and M, or the mouse's buttons) are the flippers; Space is held
//! and let go to shoot; X and N push the table, P pauses.

pub mod sim;

use std::time::Instant;

use crow_render::{Align, Canvas, Color, Image, Pen, Rect, TextStyle, WEIGHT_BOLD};
use crow_theme::{ACCENT, AMBER, FAINT, FONT_DISPLAY, GREEN, MUTED, TEXT};
use crow_ui::app::{Button, Cx, Ev, Ui, utf16};
use crow_win32::msg::*;

use crate::cards::{self, Rng};
use crate::{News, PLAY, T_FRAME};
use sim::{
    ARCH_R, BALL, BUMPER, BUMPERS, F_MOON, F_SPIN, FLIPPER_R, FLOOR, HOUSE, LANE, LETTERS, MOON,
    MOON_R, NEST, P, SLING, Sim, What, mirror, number,
};

const PANEL: f32 = 236.0;

pub struct Pinball {
    sim: Sim,
    last: Option<Instant>,
    paused: bool,
    news: Option<News>,
    counted: bool,
    /// Fonts and the table's picture, for the size they are shown in.
    key: (u32, u32),
    back: Option<Image>,
    letter: Option<TextStyle>,
    digits: Option<TextStyle>,
    /// How far the spinner is round.
    spin: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Do {
    Flip(bool),
    Pull,
    Push(bool),
}

fn what(vk: u16) -> Option<Do> {
    Some(match vk {
        k if k == VK_LEFT.0 => Do::Flip(false),
        k if k == VK_RIGHT.0 => Do::Flip(true),
        k if k == VK_DOWN.0 => Do::Pull,
        0x20 => Do::Pull,
        0x5A | 0x41 => Do::Flip(false),       // Z, A
        0x4D | 0x44 | 0xBF => Do::Flip(true), // M, D, the key beside the right Shift
        0x58 => Do::Push(true),               // X
        0x4E => Do::Push(false),              // N
        _ => return None,
    })
}

impl Pinball {
    pub fn new() -> Self {
        Self::with(Sim::new(Rng::from_clock().0))
    }

    fn with(sim: Sim) -> Self {
        Self {
            sim,
            last: None,
            paused: false,
            news: None,
            counted: false,
            key: (0, 0),
            back: None,
            letter: None,
            digits: None,
            spin: 0.0,
        }
    }

    pub fn from_text(s: &str) -> Option<Self> {
        let mut g = Self::with(Sim::from_text(s, Rng::from_clock().0)?);
        g.counted = true;
        Some(g)
    }

    pub fn to_text(&self) -> String {
        self.sim.to_text()
    }

    pub fn started(&self) -> bool {
        self.counted && !self.sim.over
    }

    pub fn is_over(&self) -> bool {
        self.sim.over
    }

    pub fn score(&self) -> u32 {
        self.sim.score
    }

    pub fn take_news(&mut self) -> Option<News> {
        self.news.take()
    }

    pub fn release(&mut self) {
        self.back = None;
        self.key = (0, 0);
    }

    /// Goes on.
    pub fn wake(&mut self, cx: &Cx<'_>) {
        self.paused = false;
        self.last = None;
        cx.timer(T_FRAME, 8);
    }

    /// Stands still until a key is pressed.
    pub fn pause(&mut self, cx: &Cx<'_>) {
        for right in [false, true] {
            self.sim.flip(right, false);
        }
        self.sim.pull(false);
        // Nothing to wait for while the ball is not on its way.
        self.paused = !self.sim.waiting() && !self.sim.over;
        cx.stop(T_FRAME);
        self.last = None;
    }

    fn act(&mut self, d: Do, on: bool, cx: &Cx<'_>) {
        if self.sim.over {
            return;
        }
        if on && (self.paused || self.last.is_none()) {
            self.wake(cx);
        }
        match d {
            Do::Flip(right) => self.sim.flip(right, on),
            Do::Pull => {
                if self.sim.pull(on) && !std::mem::replace(&mut self.counted, true) {
                    self.news = Some(News::Played);
                }
            }
            Do::Push(right) if on => self.sim.nudge(if right { 1.0 } else { -1.0 }),
            Do::Push(_) => {}
        }
    }

    pub fn on(&mut self, ev: &Ev, cx: &mut Cx<'_>) -> bool {
        match *ev {
            Ev::Timer(T_FRAME) => {
                if self.paused || self.sim.over {
                    cx.stop(T_FRAME);
                    return true;
                }
                let now = Instant::now();
                let secs = self.last.map_or(0.0, |t| (now - t).as_secs_f32());
                self.last = Some(now);
                self.sim.advance(secs.min(0.05));
                self.spin += secs * 26.0 * self.sim.flash[F_SPIN];
                if self.sim.over {
                    self.news = Some(News::Score(self.sim.score));
                }
            }
            Ev::Key(0x50) if self.paused => self.wake(cx),
            Ev::Key(0x50) => self.pause(cx),
            Ev::Key(vk) => match what(vk) {
                Some(d) => self.act(d, true, cx),
                None => return false,
            },
            Ev::KeyUp(vk) => match what(vk) {
                Some(d) => self.act(d, false, cx),
                None => return false,
            },
            Ev::Down { button, .. } => {
                let d = match button {
                    Button::Left if self.sim.waiting() => Do::Pull,
                    Button::Left => Do::Flip(false),
                    Button::Right => Do::Flip(true),
                    Button::Middle => Do::Push(true),
                };
                self.act(d, true, cx);
            }
            Ev::Up { button, .. } => match button {
                Button::Left => {
                    self.act(Do::Pull, false, cx);
                    self.act(Do::Flip(false), false, cx);
                }
                Button::Right => self.act(Do::Flip(true), false, cx),
                Button::Middle => {}
            },
            _ => return false,
        }
        true
    }

    // --- Drawing ---

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, area: Rect, scale: f32, best: &[u32]) {
        ui.hit(area, PLAY);
        let k = ((area.h - 12.0) / sim::H).min((area.w - PANEL - 60.0) / 600.0);
        let (w, h) = (600.0 * k, sim::H * k);
        let x = (area.x + (area.w - w - PANEL - 20.0) / 2.0).round();
        let t = Rect::new(x, (area.y + area.h - h).round(), w, h);
        let key = (k.to_bits(), scale.to_bits());
        if self.key != key || self.back.is_none() {
            self.key = key;
            self.back = ui.r.picture(w, h, scale, |c| paint(c, k)).ok();
            let font = |s: f32| {
                ui.r.text_style(FONT_DISPLAY, s, WEIGHT_BOLD, Align::Center)?
                    .untrimmed()
            };
            self.letter = font(19.0 * k).ok();
            self.digits =
                ui.r.text_style(FONT_DISPLAY, 34.0, WEIGHT_BOLD, Align::Leading)
                    .ok();
        }
        if let Some(b) = &self.back {
            ui.c.image(b, t, 1.0);
        }
        ui.clip(t, |ui| self.draw_table(ui, t, k));
        self.draw_word(ui, t, k);
        let p = Rect::new(t.right() + 20.0, t.y + 20.0, PANEL, t.h - 20.0);
        self.draw_panel(ui, p, best);
    }

    fn draw_table(&self, ui: &mut Ui<'_, '_>, t: Rect, k: f32) {
        let s = &self.sim;
        let at = |p: P| (t.x + p.0 * k, t.y + p.1 * k);
        let disc = |c: &mut Canvas<'_>, p: P, r: f32, color: Color| {
            let (x, y) = at(p);
            c.fill_ellipse(x, y, r * k, r * k, color);
        };
        let pen = |w: f32| Pen {
            width: w * k,
            round: true,
            ..Pen::default()
        };
        let line = |c: &mut Canvas<'_>, a: P, b: P, color: Color, w: f32| {
            c.stroke(&[at(a), at(b)], color, pen(w));
        };
        let gold = |a| Color::rgba(255, 200, 90, a);
        // The nest: a hole, and twigs around it.
        let blink = s.balls.iter().any(|b| b.held > 0.0);
        let open = s.nest || s.flock;
        disc(ui.c, NEST, 24.0, Color::rgba(110, 74, 44, 1.0));
        disc(ui.c, NEST, 17.0, Color::rgba(10, 8, 14, 1.0));
        let (nx, ny) = at(NEST);
        let glow = if open || blink { 0.95 } else { 0.25 };
        ui.c.stroke_ellipse(nx, ny, 26.0 * k, 26.0 * k, gold(glow), 3.0 * k);
        // The letters.
        for (i, p) in LETTERS.into_iter().enumerate() {
            let lit = s.letters[i];
            let (x, y) = at(p);
            let bg = if lit { gold(0.95) } else { gold(0.12) };
            disc(ui.c, p, 15.0, bg);
            let color = if lit {
                Color::rgba(40, 24, 8, 1.0)
            } else {
                gold(0.6)
            };
            if let Some(f) = &self.letter {
                let r = Rect::new(x - 20.0 * k, y - 14.0 * k, 40.0 * k, 28.0 * k);
                ui.c.text(&utf16(["C", "R", "O", "W"][i]), f, r, color);
            }
        }
        // What can be hit.
        for w in sim::walls() {
            match w.what {
                What::Lantern(i) => {
                    let (a, n) = if s.lanterns[i] {
                        (1.0, 8.0)
                    } else {
                        (0.15, 3.0)
                    };
                    line(ui.c, w.a, w.b, Color::rgba(255, 140, 64, a), n);
                }
                What::Window(i) => {
                    let lit = s.windows[i] || s.nest;
                    let color = if lit {
                        Color::rgba(255, 232, 150, 1.0)
                    } else {
                        Color::rgba(110, 150, 255, 0.55)
                    };
                    line(ui.c, w.a, w.b, color, 8.0);
                }
                What::Sling(i) if s.flash[3 + i] > 0.0 => {
                    line(ui.c, w.a, w.b, Color::rgba(255, 255, 255, 0.95), 9.0);
                }
                What::Gate => line(ui.c, w.a, w.b, Color::rgba(190, 200, 230, 0.5), 2.5),
                _ => {}
            }
        }
        // The spinner, seen from the side it turns to.
        let tall = (self.spin.cos() * 16.0).abs().max(1.5);
        let (sx, sy) = at((67.0, 470.0));
        ui.c.fill_ellipse(sx, sy, 21.0 * k, tall * k, Color::rgba(120, 220, 170, 0.8));
        for (i, p) in BUMPERS.into_iter().enumerate() {
            let hit = (s.flash[i] / 0.22).min(1.0);
            let ring = [
                Color::rgba(255, 96, 128, 1.0),
                Color::rgba(90, 190, 255, 1.0),
                Color::rgba(180, 140, 255, 1.0),
            ][i];
            if hit > 0.0 {
                disc(ui.c, p, BUMPER + 9.0, ring.with_alpha(0.35 * hit));
            }
            disc(ui.c, p, BUMPER, ring);
            disc(ui.c, p, BUMPER - 6.0, Color::rgba(22, 24, 48, 1.0));
            disc(ui.c, p, 15.0, ring.with_alpha(0.25 + 0.75 * hit));
            let (x, y) = at((p.0 - 9.0, p.1 - 10.0));
            let shine = Color::rgba(255, 255, 255, 0.25);
            ui.c.fill_ellipse(x, y, 5.0 * k, 4.0 * k, shine);
        }
        let hit = s.flash[F_MOON] > 0.0;
        disc(ui.c, MOON, MOON_R + 8.0, gold(if hit { 0.35 } else { 0.1 }));
        disc(ui.c, MOON, MOON_R, Color::rgba(246, 232, 188, 1.0));
        for (dx, dy, r) in [(-5.0, -4.0, 3.6), (6.0, 2.0, 2.6), (-1.0, 7.0, 2.2)] {
            let p = (MOON.0 + dx, MOON.1 + dy);
            disc(ui.c, p, r, Color::rgba(212, 192, 140, 1.0));
        }
        // The ball comes back when it is lost.
        if s.saving > 0.0 {
            disc(ui.c, (278.0, 960.0), 7.0, GREEN.with_alpha(0.9));
        }
        // The plunger, and a ball on it goes down with it.
        let down = s.pull * 34.0;
        let (px, py) = at((LANE - 13.0, FLOOR + down));
        let head = Rect::new(px, py, 26.0 * k, 8.0 * k);
        ui.c.fill_round_rect(head, 2.0 * k, Color::rgba(230, 90, 90, 1.0));
        let (px, py) = at((LANE - 4.0, FLOOR + down + 8.0));
        let rod = Rect::new(px, py, 8.0 * k, 60.0 * k);
        ui.c.fill_rect(rod, Color::rgba(170, 176, 190, 1.0));
        for f in &s.flippers {
            let color = if s.tilted {
                Color::rgba(120, 124, 140, 1.0)
            } else {
                Color::rgba(240, 244, 255, 1.0)
            };
            let dark = Color::rgba(0, 0, 0, 0.35);
            let (a, b) = (f.pivot, f.tip());
            line(
                ui.c,
                (a.0, a.1 + 5.0),
                (b.0, b.1 + 5.0),
                dark,
                2.0 * FLIPPER_R,
            );
            line(ui.c, a, b, color, 2.0 * FLIPPER_R);
            disc(ui.c, a, 5.0, ACCENT);
        }
        for b in &s.balls {
            let waits = b.p.0 > 516.0 && b.p.1 > FLOOR - BALL - 6.0;
            let p = (b.p.0, b.p.1 + if waits { down } else { 0.0 });
            disc(
                ui.c,
                (p.0 + 2.0, p.1 + 4.0),
                BALL,
                Color::rgba(0, 0, 0, 0.35),
            );
            disc(ui.c, p, BALL, Color::rgba(132, 140, 160, 1.0));
            let lit = Color::rgba(196, 204, 220, 1.0);
            disc(ui.c, (p.0 - 1.2, p.1 - 1.4), BALL * 0.84, lit);
            let lit = Color::rgba(255, 255, 255, 0.95);
            disc(ui.c, (p.0 - 3.4, p.1 - 4.0), BALL * 0.3, lit);
        }
    }

    fn draw_word(&self, ui: &mut Ui<'_, '_>, t: Rect, k: f32) {
        let st = ui.st;
        let word = match &self.sim.word {
            _ if self.paused => "Paused. Any flipper goes on",
            Some((w, _)) => w,
            None if self.sim.waiting() && self.sim.pull == 0.0 => "Hold Space, and let go",
            None => return,
        };
        let w = ui.width(word, &st.heading) + 40.0;
        let x = t.x + 278.0 * k;
        let r = Rect::new(x - w / 2.0, t.y + 618.0 * k, w, 36.0);
        ui.c.fill_round_rect(r, 18.0, Color::rgba(10, 12, 26, 0.78));
        let tw = ui.width(word, &st.heading);
        let r = Rect::new(x - tw / 2.0, r.y, tw + 4.0, r.h);
        ui.text(word, &st.heading, r, TEXT);
    }

    fn draw_panel(&self, ui: &mut Ui<'_, '_>, r: Rect, best: &[u32]) {
        let st = ui.st;
        let s = &self.sim;
        let row = |y: f32, h: f32| Rect::new(r.x, y, r.w, h);
        if let Some(f) = &self.digits {
            ui.text(&number(s.score), f, row(r.y, 46.0), TEXT);
        }
        let left = match s.left() {
            0 => "the last one".to_string(),
            n => format!("{n} more"),
        };
        let line = format!("Ball {},  {left}", s.number);
        ui.text(&line, &st.body, row(r.y + 48.0, 22.0), MUTED);
        let line = format!("Bonus {} × {}", number(s.bonus), s.times);
        ui.text(&line, &st.body, row(r.y + 70.0, 22.0), MUTED);
        let lit = |v: &[bool]| v.iter().filter(|b| **b).count();
        let todo = [
            (
                "C R O W",
                format!("{} of 4: a greater bonus", lit(&s.letters)),
                false,
            ),
            (
                "Lanterns",
                format!("{} of 3 are out", 3 - lit(&s.lanterns)),
                false,
            ),
            if s.flock {
                ("Flock", "the nest is the jackpot".into(), true)
            } else if s.nest {
                ("Nest", "a ball in it calls the flock".into(), true)
            } else {
                (
                    "Windows",
                    format!("{} of 3 open the nest", lit(&s.windows)),
                    false,
                )
            },
        ];
        let mut y = r.y + 112.0;
        for (name, text, now) in todo {
            let color = if now { AMBER } else { TEXT };
            ui.text(name, &st.strong, row(y, 20.0), color);
            ui.text(&text, &st.small, row(y + 20.0, 18.0), MUTED);
            y += 48.0;
        }
        if !best.is_empty() {
            y += 8.0;
            ui.text("Best", &st.strong, row(y, 20.0), TEXT);
            y += 24.0;
            for (i, n) in best.iter().take(5).enumerate() {
                let one = Rect::new(r.x, y, 150.0, 20.0);
                ui.text(&format!("{}.", i + 1), &st.body, one, FAINT);
                ui.text(&number(*n), &st.body_r, one, MUTED);
                y += 22.0;
            }
        }
        let keys = [
            "Flippers: left and right arrow, or the mouse",
            "Shoot: hold Space, and let go",
            "Push the table: X and N     Pause: P",
        ];
        let mut y = r.bottom() - 70.0;
        for text in keys {
            ui.text(text, &st.small, row(y, 18.0), FAINT);
            y += 18.0;
        }
    }

    /// Something to look at.
    pub fn demo(&mut self, secs: f32) {
        self.sim = Sim::new(4);
        self.counted = true;
        self.sim.play_alone(secs, |_| ());
    }
}

/// What does not change: the night, the town, the walls.
fn paint(c: &mut Canvas<'_>, k: f32) {
    let at = |p: P| (p.0 * k, p.1 * k);
    let rect = |x: f32, y: f32, w: f32, h: f32| Rect::new(x * k, y * k, w * k, h * k);
    let edge = rect(34.0, 34.0, 532.0, 1400.0);
    c.fill_round_rect(edge, (ARCH_R + 6.0) * k, Color::rgba(96, 120, 220, 0.5));
    let night = rect(40.0, 40.0, 520.0, 1400.0);
    c.fill_round_rect(night, ARCH_R * k, Color::rgba(18, 20, 48, 1.0));
    c.fill_round_rect_vgradient(
        rect(40.0, 40.0, 520.0, 960.0 + ARCH_R),
        ARCH_R * k,
        Color::rgba(38, 44, 104, 1.0),
        Color::rgba(14, 14, 34, 1.0),
    );
    let mut rng = Rng(12);
    let star = Color::rgba(255, 255, 255, 1.0);
    for _ in 0..70 {
        let p = (70.0 + rng.unit() * 440.0, 110.0 + rng.unit() * 460.0);
        let (x, y) = at(p);
        let r = (0.7 + rng.unit()) * k;
        c.fill_ellipse(x, y, r, r, star.with_alpha(0.12 + 0.4 * rng.unit()));
    }
    // A crow over the town.
    let (x, y) = at((278.0, 590.0));
    cards::crow(c, x, y, 120.0 * k, Color::rgba(150, 170, 255, 0.10));
    let mut x = 42.0;
    while x < 514.0 {
        let w = (30.0 + rng.unit() * 26.0).min(515.0 - x);
        let top = 660.0 + rng.unit() * 110.0;
        c.fill_rect(rect(x, top, w, 1000.0 - top), Color::rgba(9, 10, 26, 0.75));
        let mut y = top + 12.0;
        while y < 980.0 {
            let mut wx = x + 6.0;
            while wx + 6.0 < x + w - 2.0 {
                if rng.unit() < 0.22 {
                    let a = 0.10 + 0.22 * rng.unit();
                    c.fill_rect(rect(wx, y, 5.0, 7.0), Color::rgba(255, 214, 130, a));
                }
                wx += 11.0;
            }
            y += 17.0;
        }
        x += w + 2.0;
    }
    c.fill_rect(rect(516.0, 300.0, 44.0, 700.0), Color::rgba(6, 7, 20, 0.6));
    let pen = |w: f32| Pen {
        width: w * k,
        round: true,
        ..Pen::default()
    };
    for right in [false, true] {
        let m = |p: &P| at(if right { mirror(*p) } else { *p });
        let house: Vec<P> = HOUSE.iter().map(m).collect();
        c.fill_polygon(&house, Color::rgba(44, 50, 100, 1.0));
        let sling: Vec<P> = SLING.iter().map(m).collect();
        c.fill_polygon(&sling, Color::rgba(74, 40, 96, 1.0));
    }
    let walls = sim::walls();
    let solid = |w: &&sim::Wall| matches!(w.what, What::Plain | What::Sling(_));
    for (wide, a) in [(13.0, 0.14), (5.0, 1.0)] {
        for w in walls.iter().filter(solid) {
            let color = match w.what {
                What::Sling(_) => Color::rgba(255, 110, 180, a),
                _ => Color::rgba(142, 168, 255, a),
            };
            // Nothing glows beyond the field.
            c.stroke(&[at(w.a), at(w.b)], color, pen(wide));
        }
    }
}

/// Bumpers and a ball, for the game's tile.
pub fn art(ui: &mut Ui<'_, '_>, r: Rect) {
    let h = r.h;
    let mid = r.x + r.w / 2.0;
    let mut rng = Rng(5);
    for _ in 0..36 {
        let (x, y) = (r.x + rng.unit() * r.w, r.y + rng.unit() * h);
        let a = 0.15 + 0.4 * rng.unit();
        ui.c.fill_ellipse(x, y, 1.0, 1.0, Color::rgba(255, 255, 255, a));
    }
    for (dx, dy, color) in [
        (-0.42, 0.30, Color::rgba(255, 96, 128, 1.0)),
        (0.42, 0.30, Color::rgba(90, 190, 255, 1.0)),
        (0.0, 0.48, Color::rgba(180, 140, 255, 1.0)),
    ] {
        let (x, y) = (mid + dx * h, r.y + dy * h);
        let s = h * 0.15;
        ui.c.fill_ellipse(x, y, s * 1.25, s * 1.25, color.with_alpha(0.18));
        ui.c.fill_ellipse(x, y, s, s, color);
        ui.c.fill_ellipse(x, y, s * 0.78, s * 0.78, Color::rgba(22, 24, 48, 1.0));
        ui.c.fill_ellipse(x, y, s * 0.48, s * 0.48, color.with_alpha(0.5));
    }
    let pen = Pen {
        width: h * 0.085,
        round: true,
        ..Pen::default()
    };
    let white = Color::rgba(240, 244, 255, 1.0);
    let y = r.y + h * 0.8;
    ui.c.stroke(
        &[(mid - h * 0.5, y), (mid - h * 0.1, y - h * 0.06)],
        white,
        pen,
    );
    ui.c.stroke(
        &[(mid + h * 0.5, y), (mid + h * 0.12, y + h * 0.1)],
        white,
        pen,
    );
    let (x, y, s) = (mid - h * 0.14, r.y + h * 0.66, h * 0.065);
    ui.c.fill_ellipse(x, y, s, s, Color::rgba(196, 204, 220, 1.0));
    ui.c.fill_ellipse(x - s * 0.3, y - s * 0.35, s * 0.3, s * 0.3, white);
}
