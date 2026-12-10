//! Graphs: functions of x, drawn. Dragging moves the picture, the wheel goes nearer and
//! further, and the values under the mouse are told. Angles are in radians.

use crow_render::{Color, Rect};
use crow_theme::window::BORDER;
use crow_theme::{AMBER, FAINT, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{Button, Cx, Ev, Id, Kind, Ui};
use crow_win32::cursor::Cursor;
use crow_win32::msg::*;

use crate::eval;

pub const PLOT: Id = (30, 0);
const FIELD: u16 = 31;
const SEEN: u16 = 32;
const REMOVE: u16 = 33;
const ADD: Id = (34, 0);
const ZOOM: u16 = 35;

const MOST: usize = 6;
const ROW: f32 = 40.0;
/// DIPs a unit is wide at first.
const SCALE: f64 = 40.0;
const COLORS: [Color; MOST] = [
    Color::rgba(96, 178, 255, 1.0),
    Color::rgba(255, 142, 92, 1.0),
    Color::rgba(108, 214, 128, 1.0),
    Color::rgba(240, 118, 200, 1.0),
    Color::rgba(250, 210, 90, 1.0),
    Color::rgba(176, 148, 255, 1.0),
];

struct Function {
    field: Field,
    seen: bool,
}

impl Function {
    fn new(text: &str) -> Self {
        let mut field = Field::with(text);
        field.to_end();
        Self { field, seen: true }
    }

    /// What is drawn: without a "y =" or "f(x) =" in front.
    fn formula(&self) -> &str {
        let s = self.field.text.trim();
        for start in ["y", "f(x)"] {
            if let Some(rest) = s.strip_prefix(start)
                && let Some(rest) = rest.trim_start().strip_prefix('=')
            {
                return rest.trim();
            }
        }
        s
    }
}

pub struct Graph {
    functions: Vec<Function>,
    /// The function that is typed at.
    on: usize,
    /// What is in the middle of the picture, and DIPs per unit.
    center: (f64, f64),
    scale: f64,
    area: Rect,
    /// Where the mouse was while the picture is dragged.
    drag: Option<(f32, f32)>,
    /// Where the mouse is in the picture.
    at: Option<(f32, f32)>,
}

impl Default for Graph {
    fn default() -> Self {
        Self {
            functions: vec![Function::new("")],
            on: 0,
            center: (0.0, 0.0),
            scale: SCALE,
            area: Rect::new(0.0, 0.0, 400.0, 300.0),
            drag: None,
            at: None,
        }
    }
}

/// A number on an axis or under the mouse, as short as it can be.
fn number(v: f64, step: f64) -> String {
    let digits = (1.0 - step.log10()).ceil().clamp(0.0, 12.0) as usize;
    let a = v.abs();
    let s = if a != 0.0 && !(1e-4..1e7).contains(&a) {
        format!("{v:.2e}")
    } else {
        let s = format!("{v:.digits$}");
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    };
    if s == "-0" {
        "0".into()
    } else {
        s.replace('-', "−")
    }
}

/// Lines of the grid at least this far apart stand at 1, 2 or 5 times a power of ten.
fn grid_step(least: f64) -> f64 {
    let p = 10f64.powf(least.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|k| k * p)
        .find(|s| *s >= least * 0.999)
        .unwrap_or(10.0 * p)
}

/// The lines that show a function: they break where it is not defined, or jumps from one
/// end of the picture to the other.
fn strokes(
    points: impl Iterator<Item = (f32, f64)>,
    top: f64,
    bottom: f64,
) -> Vec<Vec<(f32, f32)>> {
    let h = bottom - top;
    let mut all = Vec::new();
    let mut now: Vec<(f32, f32)> = Vec::new();
    let mut last: Option<f64> = None;
    for (x, y) in points {
        let jumped = last.is_some_and(|l| {
            let over = |v: f64| if v < top { -1 } else { i32::from(v > bottom) };
            (y - l).abs() > h && over(y) * over(l) < 0
        });
        if (!y.is_finite() || jumped) && !now.is_empty() {
            all.push(std::mem::take(&mut now));
        }
        last = y.is_finite().then_some(y);
        if let Some(y) = last {
            now.push((x, y.clamp(top - 4.0 * h, bottom + 4.0 * h) as f32));
        }
    }
    if !now.is_empty() {
        all.push(now);
    }
    all
}

impl Graph {
    /// The functions, to be kept.
    pub fn kept(&self) -> impl Iterator<Item = &str> {
        let all = self.functions.iter().map(|f| f.field.text.trim());
        all.filter(|t| !t.is_empty())
    }

    pub fn load(&mut self, text: &str) {
        if self.kept().next().is_none() {
            self.functions.clear();
        }
        if self.functions.len() < MOST {
            self.functions.push(Function::new(text));
        }
    }

    pub fn field(&mut self) -> Option<&mut Field> {
        self.functions.get_mut(self.on).map(|f| &mut f.field)
    }

    fn add(&mut self) {
        if self.functions.len() < MOST {
            self.functions.push(Function::new(""));
            self.on = self.functions.len() - 1;
        }
    }

    fn remove(&mut self, i: usize) {
        if i < self.functions.len() {
            self.functions.remove(i);
        }
        if self.functions.is_empty() {
            self.add();
        }
        self.on = self.on.min(self.functions.len() - 1);
    }

    /// Nearer (or further), with what is at a point staying there.
    fn zoom(&mut self, by: f64, (x, y): (f32, f32)) {
        let to = (self.scale * by).clamp(1e-6, 1e9);
        let a = self.area;
        let dx = f64::from(x - a.x - a.w / 2.0);
        let dy = f64::from(a.y + a.h / 2.0 - y);
        self.center.0 += dx / self.scale - dx / to;
        self.center.1 += dy / self.scale - dy / to;
        self.scale = to;
    }

    fn middle(&self) -> (f32, f32) {
        let a = self.area;
        (a.x + a.w / 2.0, a.y + a.h / 2.0)
    }

    fn to_x(&self, x: f32) -> f64 {
        self.center.0 + f64::from(x - self.middle().0) / self.scale
    }

    /// Where a value is, in DIPs from the top of the window.
    fn at_y(&self, y: f64) -> f64 {
        f64::from(self.middle().1) - (y - self.center.1) * self.scale
    }

    fn at_x(&self, x: f64) -> f64 {
        f64::from(self.middle().0) + (x - self.center.0) * self.scale
    }

    // --- Drawing ---

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let rows = self.functions.len() + usize::from(self.functions.len() < MOST);
        let wide = area.w >= 600.0;
        let list = if wide {
            Rect::new(area.x, area.y, 260.0, area.h)
        } else {
            let h = rows as f32 * ROW;
            Rect::new(area.x, area.bottom() - h, area.w, h)
        };
        self.area = if wide {
            let x = list.right() + 12.0;
            Rect::new(x, area.y, area.right() - x, area.h)
        } else {
            Rect::new(area.x, area.y, area.w, area.h - list.h - 10.0)
        };
        self.draw_plot(ui);
        self.draw_list(ui, list);
    }

    fn draw_list(&mut self, ui: &mut Ui<'_, '_>, list: Rect) {
        let st = ui.st;
        let on = self.on;
        let mut y = list.y;
        for (i, f) in self.functions.iter_mut().enumerate() {
            let r = Rect::new(list.x, y, list.w, ROW - 6.0);
            y += ROW;
            let dot = Rect::new(r.x, r.y, 30.0, r.h);
            let (cx, cy) = (dot.x + 13.0, dot.y + dot.h / 2.0);
            let color = COLORS[i];
            if f.seen {
                ui.c.fill_ellipse(cx, cy, 7.0, 7.0, color);
            } else {
                ui.c.stroke_ellipse(cx, cy, 6.0, 6.0, color, 2.0);
            }
            ui.hit(dot, (SEEN, i));
            let at = Rect::new(r.x + 32.0, r.y, r.w - 32.0 - 36.0, r.h);
            let hint = ["sin(x)", "x²", "1/x", "√x", "2^x", "ln(x)"][i];
            f.field
                .draw(ui, at, (FIELD, i), i == on, &format!("y = {hint}"));
            let text = f.formula();
            if !text.is_empty() && eval::function(text).is_none() {
                let w = Rect::new(at.right() - 26.0, at.y, 20.0, at.h);
                ui.text("?", &st.strong_c, w, AMBER);
            }
            let x = Rect::new(r.right() - 32.0, r.y, 32.0, r.h);
            ui.icon(x, '\u{E711}', (REMOVE, i), Kind::Flat(false));
        }
        if self.functions.len() < MOST {
            let r = Rect::new(list.x + 32.0, y, 130.0, ROW - 6.0);
            let color = ui.plate(r, 8.0, ADD, Kind::Flat(false));
            let g = Rect::new(r.x + 6.0, r.y, 20.0, r.h);
            ui.glyph('\u{E710}', &st.glyph_small, g, color);
            let t = Rect::new(r.x + 32.0, r.y, r.w - 32.0, r.h);
            ui.text("Add a function", &st.small, t, MUTED);
        }
    }

    fn draw_plot(&mut self, ui: &mut Ui<'_, '_>) {
        let a = self.area;
        ui.c.fill_round_rect(a, 10.0, Color::rgba(0, 0, 0, 0.24));
        ui.hit(a, PLOT);
        let white = |x| Color::rgba(255, 255, 255, x);
        let st = ui.st;
        let step = grid_step(64.0 / self.scale);
        ui.clip(a, |ui| {
            // The grid, finer lines between, and the axes.
            let (left, right) = (self.to_x(a.x), self.to_x(a.right()));
            let low = self.center.1 - f64::from(a.h) / 2.0 / self.scale;
            let high = self.center.1 + f64::from(a.h) / 2.0 / self.scale;
            let lines = |from: f64, to: f64| {
                let first = (from / step * 5.0).floor() as i64;
                let n = ((to - from) / step * 5.0) as i64 + 2;
                (first..=first + n.min(1000)).map(|k| (k, k as f64 * step / 5.0))
            };
            let shade = |k: i64| match k {
                0 => white(0.42),
                k if k % 5 == 0 => white(0.11),
                _ => white(0.04),
            };
            for (k, v) in lines(left, right) {
                let x = (self.at_x(v) as f32).round() + 0.5;
                ui.c.line((x, a.y), (x, a.bottom()), shade(k), 1.0);
            }
            for (k, v) in lines(low, high) {
                let y = (self.at_y(v) as f32).round() + 0.5;
                ui.c.line((a.x, y), (a.right(), y), shade(k), 1.0);
            }
            // The numbers, along the axes or the edge nearest to them.
            let ax = (self.at_x(0.0) as f32).min(a.right() - 4.0).max(a.x + 40.0);
            let ay = (self.at_y(0.0) as f32).min(a.bottom() - 18.0).max(a.y);
            for (k, v) in lines(left, right) {
                if k % 5 == 0 && k != 0 {
                    let x = self.at_x(v) as f32;
                    let r = Rect::new(x - 32.0, ay + 1.0, 64.0, 16.0);
                    ui.text(&number(v, step), &st.small_c, r, FAINT);
                }
            }
            for (k, v) in lines(low, high) {
                if k % 5 == 0 {
                    let y = self.at_y(v) as f32;
                    let r = Rect::new(ax - 66.0, y - if k == 0 { -1.0 } else { 8.0 }, 62.0, 16.0);
                    ui.text(&number(v, step), &st.small_r, r, FAINT);
                }
            }
            for (f, color) in self.functions.iter().zip(COLORS) {
                if !f.seen {
                    continue;
                }
                let Some(f) = eval::function(f.formula()) else {
                    continue;
                };
                let n = (a.w * 2.0) as usize;
                let mut at = f.sampler();
                let points = (0..=n).map(|i| {
                    let x = a.x + i as f32 / 2.0;
                    (x, self.at_y(at(self.to_x(x))))
                });
                for s in strokes(points, f64::from(a.y), f64::from(a.bottom())) {
                    if let [(x, y)] = s[..] {
                        ui.c.fill_ellipse(x, y, 1.2, 1.2, color);
                    } else {
                        ui.c.polyline(&s, color, 2.2);
                    }
                }
            }
            if self.drag.is_none()
                && let Some((x, _)) = self.at
            {
                self.draw_values(ui, x);
            }
        });
        ui.c.stroke_round_rect(a.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        let mut x = a.right() - 108.0;
        for (i, g) in ['\u{E71F}', '\u{E8A3}', '\u{E80F}'].into_iter().enumerate() {
            let r = Rect::new(x, a.y + 8.0, 32.0, 30.0);
            ui.c.fill_round_rect(r, 8.0, Color::rgba(40, 40, 46, 0.85));
            ui.icon(r, g, (ZOOM, i), Kind::Normal);
            x += 34.0;
        }
    }

    /// What the functions are at a place, beside the mouse.
    fn draw_values(&self, ui: &mut Ui<'_, '_>, x: f32) {
        let a = self.area;
        let st = ui.st;
        let step = 1.0 / self.scale;
        let v = self.to_x(x);
        ui.c.line(
            (x, a.y),
            (x, a.bottom()),
            Color::rgba(255, 255, 255, 0.18),
            1.0,
        );
        let mut lines = vec![(format!("x = {}", number(v, step)), MUTED)];
        for (f, color) in self.functions.iter().zip(COLORS) {
            let Some(g) = eval::function(f.formula()).filter(|_| f.seen) else {
                continue;
            };
            let y = g.sampler()(v);
            if y.is_finite() {
                let at = self.at_y(y) as f32;
                if at > a.y && at < a.bottom() {
                    ui.c.fill_ellipse(x, at, 4.5, 4.5, color);
                }
                lines.push((format!("y = {}", number(y, step)), color));
            } else {
                lines.push(("not defined".into(), color));
            }
        }
        let w = lines
            .iter()
            .map(|l| ui.width(&l.0, &st.small))
            .fold(60.0, f32::max)
            + 20.0;
        let h = lines.len() as f32 * 17.0 + 10.0;
        let left = if x + 12.0 + w < a.right() {
            x + 12.0
        } else {
            x - 12.0 - w
        };
        let r = Rect::new(left, a.y + 46.0, w, h);
        ui.c.fill_round_rect(r, 8.0, Color::rgba(28, 28, 34, 0.92));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 7.5, BORDER, 1.0);
        for (i, (t, color)) in lines.iter().enumerate() {
            let at = Rect::new(r.x + 10.0, r.y + 5.0 + i as f32 * 17.0, w, 17.0);
            ui.text(t, &st.small, at, if i == 0 { TEXT } else { *color });
        }
    }

    // --- Input ---

    pub fn cursor(&self, over: Option<Id>) -> Cursor {
        match over {
            Some((FIELD, _)) => Cursor::Text,
            Some(PLOT) if self.drag.is_some() => Cursor::Move,
            _ => Cursor::Arrow,
        }
    }

    /// Puts something in front of, or behind what is typed at.
    pub fn insert(&mut self, s: &str) {
        if let Some(f) = self.field() {
            f.insert(s);
        }
    }

    pub fn key(&mut self, vk: u16, cx: &Cx<'_>) -> bool {
        let n = self.functions.len();
        match vk {
            k if k == VK_RETURN.0 || k == VK_DOWN.0 || k == VK_TAB.0 && !cx.mods.shift => {
                if self.on + 1 < n {
                    self.on += 1;
                } else if k == VK_RETURN.0 {
                    self.add();
                }
            }
            k if k == VK_UP.0 || k == VK_TAB.0 => self.on = self.on.saturating_sub(1),
            k if k == VK_PRIOR.0 || k == VK_NEXT.0 => {
                let by = if k == VK_PRIOR.0 { 1.25 } else { 0.8 };
                self.zoom(by, self.middle());
            }
            k => return self.field().is_some_and(|f| f.key(k, cx)),
        }
        true
    }

    /// Whether it was wanted.
    pub fn on(&mut self, ev: &Ev, cx: &Cx<'_>) -> bool {
        match *ev {
            Ev::Down {
                x,
                y,
                id: Some(id),
                button: Button::Left,
                clicks,
            } => match id {
                PLOT => self.drag = Some((x, y)),
                (FIELD, i) => {
                    self.on = i;
                    if let Some(f) = self.field() {
                        f.press(x, clicks, cx);
                    }
                }
                _ => return false,
            },
            Ev::Move { x, y } => {
                if let Some((px, py)) = self.drag {
                    self.center.0 -= f64::from(x - px) / self.scale;
                    self.center.1 += f64::from(y - py) / self.scale;
                    self.drag = Some((x, y));
                    return true;
                }
                let was = self.at;
                self.at = (cx.hover == Some(PLOT)).then_some((x, y));
                let dragged = self.field().is_some_and(|f| f.moved(x, cx));
                return dragged || was != self.at;
            }
            Ev::Up { .. } | Ev::Leave => {
                self.drag = None;
                self.at = None;
                for f in &mut self.functions {
                    f.field.release();
                }
            }
            Ev::Wheel { x, y, notches, .. } => {
                if self.area.contains(x, y) {
                    self.zoom(1.2f64.powf(f64::from(notches)), (x, y));
                }
            }
            Ev::Click(id) => match id {
                ADD => self.add(),
                (SEEN, i) => {
                    if let Some(f) = self.functions.get_mut(i) {
                        f.seen = !f.seen;
                    }
                }
                (REMOVE, i) => self.remove(i),
                (ZOOM, 0) => self.zoom(1.0 / 1.4, self.middle()),
                (ZOOM, 1) => self.zoom(1.4, self.middle()),
                (ZOOM, _) => {
                    self.center = (0.0, 0.0);
                    self.scale = SCALE;
                }
                _ => return false,
            },
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids_are_round() {
        assert_eq!(grid_step(1.6), 2.0);
        assert_eq!(grid_step(0.03), 0.05);
        assert_eq!(grid_step(700.0), 1000.0);
        assert_eq!(number(0.5, 0.5), "0.5");
        assert_eq!(number(-20.0, 10.0), "−20");
        assert_eq!(number(-0.0, 1.0), "0");
    }

    #[test]
    fn lines_break_where_nothing_is() {
        let f = eval::function("1/x").unwrap();
        let mut at = f.sampler();
        let points = (-10..=10).map(|i| (i as f32, -at(f64::from(i) / 100.0) * 100.0));
        let s = strokes(points, -100.0, 100.0);
        assert_eq!(s.len(), 2);
        let f = eval::function("√x").unwrap();
        let mut at = f.sampler();
        let points = (-4..=4).map(|i| (i as f32, at(f64::from(i))));
        let s = strokes(points, -10.0, 10.0);
        assert_eq!((s.len(), s[0][0]), (1, (0.0, 0.0)));
    }

    #[test]
    fn going_nearer_stays_at_the_mouse() {
        let mut g = Graph::default();
        let x = g.to_x(300.0);
        g.zoom(2.0, (300.0, 80.0));
        assert!((g.to_x(300.0) - x).abs() < 1e-9);
        assert_eq!(g.scale, 80.0);
    }

    #[test]
    fn what_functions_are_called() {
        assert_eq!(Function::new("y = 2x").formula(), "2x");
        assert_eq!(Function::new("f(x)=x²").formula(), "x²");
        assert_eq!(Function::new("sin(x)").formula(), "sin(x)");
    }
}
