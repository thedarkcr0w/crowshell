//! The editor: a screenshot to crop, draw on and write on.
//!
//! The picture itself never changes; what was done to it is a list of steps ([`Step`]), and
//! undoing goes back in it. Saving writes a new file beside the first.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Canvas, Color, Image, Pixels, Rect, Renderer};
use crow_theme::{ACCENT, AMBER, FAINT, MUTED, TEXT};
use crow_ui::app::{App, Button, Cx, Ev, Id, Kind, Ui};
use crow_win32::cursor::Cursor;
use crow_win32::msg::*;
use crow_win32::shell::Bgra;

use crate::marks::{Mark, Point, View, between, squares, words};

pub const CLASS: &str = "CrowShell.Snip";
pub const SIZE: (f32, f32) = (1000.0, 700.0);
pub const MIN: (f32, f32) = (820.0, 420.0);
pub const TITLE_H: f32 = 44.0;
const BAR_H: f32 = 56.0;

const TOOL: u16 = 1;
const COLOR: u16 = 2;
const WIDTH: u16 = 3;
const UNDO: Id = (4, 0);
const REDO: Id = (4, 1);
const PICTURE: Id = (5, 0);
const COPY: Id = (6, 0);
const SAVE: Id = (6, 1);
const SAVE_AS: Id = (6, 2);
const PAINT: Id = (6, 3);
const READ: Id = (6, 4);
const CROP_OK: Id = (7, 0);
const CROP_NO: Id = (7, 1);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Crop,
    Pen,
    Marker,
    Arrow,
    Box,
    Round,
    Text,
    Hide,
}

const TOOLS: [(Tool, char, &str); 8] = [
    (Tool::Crop, '\u{E7A8}', "Crop (C)"),
    (Tool::Pen, '\u{E76D}', "Pen (P)"),
    (Tool::Marker, '\u{E7E6}', "Highlighter (H)"),
    (Tool::Arrow, '\u{E8AD}', "Arrow (A)"),
    (Tool::Box, '\u{E739}', "Box (B)"),
    (Tool::Round, '\u{EA3A}', "Circle (O)"),
    (Tool::Text, '\u{E8D2}', "Text (T)"),
    (
        Tool::Hide,
        '\u{E72E}',
        "Make unreadable (U): drag over what nobody is to see",
    ),
];

const COLORS: [Color; 7] = [
    Color::rgba(255, 59, 48, 1.0),
    Color::rgba(255, 159, 10, 1.0),
    Color::rgba(255, 214, 10, 1.0),
    Color::rgba(48, 209, 88, 1.0),
    Color::rgba(10, 132, 255, 1.0),
    Color::rgba(0, 0, 0, 1.0),
    Color::rgba(255, 255, 255, 1.0),
];

const WIDTHS: [f32; 3] = [3.0, 6.0, 12.0];

/// What was done so far: the part that is kept, and what is drawn on it.
#[derive(Clone)]
struct Step {
    part: Rect,
    marks: Vec<Mark>,
}

enum Found {
    Text(Result<Vec<String>, String>),
    SaveAs(Option<PathBuf>),
}

pub struct Editor {
    path: PathBuf,
    pixels: Pixels,
    image: Image,
    steps: Vec<Step>,
    /// Which of the steps is shown.
    at: usize,
    tool: Tool,
    color: usize,
    width: usize,
    /// What is being drawn, and where that began.
    doing: Option<(Mark, Point)>,
    /// The part to be kept, while it is chosen.
    cropping: Option<(Rect, bool)>,
    from: Point,
    /// The words being typed.
    typing: Option<(Point, String)>,
    /// Pixels to a DIP and where the picture is, when it was zoomed.
    zoom: Option<(f32, f32, f32)>,
    panning: Option<Point>,
    view: View,
    area: Rect,
    note: Option<(String, bool)>,
    hint: Option<&'static str>,
    channel: (Sender<Found>, Receiver<Found>),
    /// The step that was saved or copied last.
    kept: usize,
    asked: bool,
    /// The window's.
    dpi: f32,
}

const ASK_KEEP: Id = (8, 0);
const ASK_DROP: Id = (8, 1);
const ASK_BACK: Id = (8, 2);

impl Editor {
    pub fn new(r: &Renderer, path: &Path, pixels: Pixels) -> crow_win32::Result<Self> {
        let image = r.image_from_pixels(&pixels, 96.0)?;
        let part = Rect::new(0.0, 0.0, pixels.width as f32, pixels.height as f32);
        Ok(Self {
            path: path.to_path_buf(),
            pixels,
            image,
            steps: vec![Step {
                part,
                marks: Vec::new(),
            }],
            at: 0,
            tool: Tool::Pen,
            color: 0,
            width: 1,
            doing: None,
            cropping: None,
            from: (0.0, 0.0),
            typing: None,
            zoom: None,
            panning: None,
            view: View {
                x: 0.0,
                y: 0.0,
                k: 1.0,
            },
            area: Rect::default(),
            note: None,
            hint: None,
            channel: channel(),
            kept: 0,
            asked: false,
            dpi: std::env::var("CROWSHELL_SNAPSHOT_DPI")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| crow_win32::dpi::system_dpi() as f32),
        })
    }

    fn step(&self) -> &Step {
        &self.steps[self.at]
    }

    fn add(&mut self, s: Step) {
        self.steps.truncate(self.at + 1);
        // What was saved was taken back, and is no step any more.
        if self.kept > self.at {
            self.kept = usize::MAX;
        }
        // More than anyone goes back.
        if self.steps.len() >= 200 {
            self.steps.remove(0);
            self.kept = match self.kept {
                0 | usize::MAX => usize::MAX,
                n => n - 1,
            };
        }
        self.steps.push(s);
        self.at = self.steps.len() - 1;
        self.note = None;
    }

    fn add_mark(&mut self, m: Mark) {
        if m.counts() {
            let mut s = self.step().clone();
            s.marks.push(m);
            self.add(s);
        }
    }

    fn undo(&mut self) {
        self.at = self.at.saturating_sub(1);
        self.note = None;
    }

    fn redo(&mut self) {
        self.at = (self.at + 1).min(self.steps.len() - 1);
        self.note = None;
    }

    fn stop_typing(&mut self) {
        if let Some((at, text)) = self.typing.take() {
            self.add_mark(Mark::Words {
                at,
                text: text.trim_end().to_string(),
                color: COLORS[self.color],
                size: self.letters(),
            });
        }
    }

    fn letters(&self) -> f32 {
        WIDTHS[self.width] * 2.0 + 14.0
    }

    fn choose(&mut self, t: Tool) {
        self.stop_typing();
        self.cropping = (t == Tool::Crop).then(|| (self.step().part, false));
        self.tool = t;
    }

    fn end_crop(&mut self, keep: bool) {
        if let Some((r, _)) = self.cropping.take()
            && keep
        {
            let whole = self.step().part;
            let r = whole_pixels(crow_ui::app::intersect(whole, r));
            if r.w >= 2.0 && r.h >= 2.0 && r != whole {
                let mut s = self.step().clone();
                s.part = r;
                self.add(s);
                self.zoom = None;
            }
        }
        if self.tool == Tool::Crop {
            self.tool = Tool::Pen;
        }
    }

    /// The finished picture.
    fn result(&self, r: &Renderer) -> crow_render::Result<Pixels> {
        let s = self.step();
        let (w, h) = (s.part.w.max(1.0) as u32, s.part.h.max(1.0) as u32);
        let v = View {
            x: -s.part.x,
            y: -s.part.y,
            k: 1.0,
        };
        r.pixels(w, h, 96, |c| self.draw_step(c, r, v))
    }

    fn draw_step(&self, c: &mut Canvas<'_>, r: &Renderer, v: View) {
        let whole = Rect::new(
            0.0,
            0.0,
            self.pixels.width as f32,
            self.pixels.height as f32,
        );
        c.photo(&self.image, v.rect(whole), 1.0, v.k >= 3.0);
        for m in &self.step().marks {
            m.draw(c, r, v);
        }
    }

    fn say(&mut self, text: impl Into<String>, bad: bool) {
        self.note = Some((text.into(), bad));
    }

    fn copy(&mut self, cx: &Cx<'_>) {
        self.stop_typing();
        let Some(win) = cx.win else { return };
        let copied = self.result(cx.r).and_then(|p| {
            crow_win32::clipboard::set_dib(win, &crow_win32::capture::to_dib(&bgra(p)))
        });
        match copied {
            Ok(()) => {
                self.kept = self.at;
                self.say("Copied", false);
            }
            Err(e) => self.say(format!("Not copied: {}", e.message().trim()), true),
        }
    }

    /// A name beside the first file that is not taken.
    fn new_name(&self) -> PathBuf {
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let folder = self.path.parent().unwrap_or(Path::new("."));
        (1..)
            .map(|n| match n {
                1 => folder.join(format!("{stem} (edited).png")),
                n => folder.join(format!("{stem} (edited {n}).png")),
            })
            .find(|p| !p.exists())
            .unwrap_or_default()
    }

    fn save_to(&mut self, r: &Renderer, path: &Path) -> bool {
        self.stop_typing();
        match self.result(r).and_then(|p| r.save_picture(path, &p)) {
            Ok(()) => {
                self.kept = self.at;
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.say(format!("Saved as {name}"), false);
                true
            }
            Err(e) => {
                self.say(format!("Not saved: {}", e.message().trim()), true);
                false
            }
        }
    }

    fn save_as(&mut self, cx: &Cx<'_>) {
        let (owner, name) = (cx.win.map(|w| w.hwnd()), self.new_name());
        cx.work(&self.channel.0, move || {
            let kinds = [("PNG", "*.png"), ("JPEG", "*.jpg;*.jpeg"), ("BMP", "*.bmp")];
            let file = name.file_name().unwrap_or_default().to_string_lossy();
            let p = crow_win32::pick::save(owner, &kinds, name.parent(), &file, "png");
            Some(Found::SaveAs(p))
        });
    }

    fn print(&mut self, cx: &Cx<'_>) {
        self.stop_typing();
        let name = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let printed = self
            .result(cx.r)
            .and_then(|p| crow_ui::print::picture(cx.r, &p, &name));
        if let Err(e) = printed {
            self.say(format!("Can't print: {}", e.message().trim()), true);
        }
    }

    fn in_paint(&mut self, cx: &Cx<'_>) {
        self.stop_typing();
        let mut path = self.path.clone();
        if self.at != 0 || !path.is_file() {
            path = self.new_name();
            if !self.save_to(cx.r, &path) {
                return;
            }
        }
        let arg = format!("\"{}\"", path.display());
        if let Err(e) = crow_win32::shell::run(&crate::sibling("crowshell-paint.exe"), &arg) {
            self.say(format!("Can't open Paint: {}", e.message().trim()), true);
        }
    }

    fn read(&mut self, cx: &Cx<'_>) {
        self.stop_typing();
        self.say("Reading...", false);
        let picture = match self.result(cx.r) {
            Ok(p) => bgra(p),
            Err(e) => return self.say(e.message(), true),
        };
        cx.work(&self.channel.0, move || {
            Some(Found::Text(crate::text_in(&picture)))
        });
    }

    fn found(&mut self, f: Found, cx: &Cx<'_>) {
        match f {
            Found::Text(Ok(lines)) if lines.is_empty() => self.say("No words found", true),
            Found::Text(Ok(lines)) => {
                let n = lines.len();
                if cx.copy(&lines.join("\r\n")) {
                    let s = if n == 1 { "" } else { "s" };
                    self.say(format!("{n} line{s} of text copied"), false);
                } else {
                    self.say("The clipboard is in use by another program", true);
                }
            }
            Found::Text(Err(e)) => self.say(e, true),
            Found::SaveAs(Some(p)) => {
                self.save_to(cx.r, &p);
            }
            Found::SaveAs(None) => {}
        }
    }

    /// The scale at which all of it is seen, no larger than it is.
    fn fit(&self, dpi: f32) -> f32 {
        let p = self.step().part;
        let k = (self.area.w / p.w).min(self.area.h / p.h);
        k.min(96.0 / dpi).max(0.01)
    }

    fn zoom_by(&mut self, notches: f32, (x, y): Point) {
        let (px, py) = self.view.back((x, y));
        let k = (self.view.k * 1.2f32.powf(notches)).clamp(0.05, 16.0);
        self.zoom = Some((k, x - px * k, y - py * k));
    }

    fn mark_at(&self, p: Point) -> Option<Mark> {
        let (color, width) = (COLORS[self.color], WIDTHS[self.width]);
        Some(match self.tool {
            Tool::Pen => Mark::Line {
                points: vec![p],
                color,
                width,
                marker: false,
            },
            Tool::Marker => Mark::Line {
                points: vec![p],
                color,
                width: width * 4.0,
                marker: true,
            },
            Tool::Arrow => Mark::Arrow {
                from: p,
                to: p,
                color,
                width,
            },
            Tool::Box | Tool::Round => Mark::Shape {
                r: between(p, p),
                color,
                width,
                round: self.tool == Tool::Round,
            },
            Tool::Hide => Mark::Shape {
                r: between(p, p),
                color: TEXT,
                width: 2.0,
                round: false,
            },
            Tool::Crop | Tool::Text => return None,
        })
    }

    fn drag_to(&mut self, p: Point, straight: bool) {
        let Some((m, from)) = &mut self.doing else {
            return;
        };
        match m {
            Mark::Line { points, .. } if straight => {
                points.truncate(1);
                points.push(p);
            }
            Mark::Line { points, .. } => points.push(p),
            Mark::Arrow { to, .. } => *to = p,
            Mark::Shape { r, .. } => {
                let mut p = p;
                if straight {
                    // As high as it is wide.
                    let d = (p.0 - from.0).abs().max((p.1 - from.1).abs());
                    p = (
                        from.0 + d.copysign(p.0 - from.0),
                        from.1 + d.copysign(p.1 - from.1),
                    );
                }
                *r = between(*from, p);
            }
            _ => {}
        }
    }

    fn drop_mark(&mut self, r: &Renderer) {
        let Some((m, _)) = self.doing.take() else {
            return;
        };
        match (self.tool, m) {
            (Tool::Hide, Mark::Shape { r: at, .. }) => {
                let whole = Rect::new(
                    0.0,
                    0.0,
                    self.pixels.width as f32,
                    self.pixels.height as f32,
                );
                let at = whole_pixels(crow_ui::app::intersect(whole, at));
                if at.w < 4.0 || at.h < 4.0 {
                    return;
                }
                let s = squares(&self.pixels, at);
                if let Ok(image) = r.image_from_pixels(&s, 96.0) {
                    self.add_mark(Mark::Hidden {
                        r: at,
                        image: Rc::new(image),
                    });
                }
            }
            (_, m) => self.add_mark(m),
        }
    }

    // --- Drawing ---

    fn draw_tools(&mut self, ui: &mut Ui<'_, '_>) {
        let (w, _) = ui.size();
        let st = ui.st;
        let mut x = 14.0;
        self.hint = None;
        for (i, (t, g, label)) in TOOLS.iter().enumerate() {
            let id = (TOOL, i);
            let on = self.tool == *t;
            ui.icon(Rect::new(x, 6.0, 34.0, 32.0), *g, id, Kind::Flat(on));
            if ui.hot(id) {
                self.hint = Some(label);
            }
            x += 37.0;
        }
        x += 10.0;
        for (i, c) in COLORS.iter().enumerate() {
            let id = (COLOR, i);
            let (cx, cy) = (x + 12.0, 22.0);
            if self.color == i {
                ui.c.stroke_ellipse(cx, cy, 11.0, 11.0, TEXT, 1.5);
            }
            let k = if ui.hot(id) { 8.5 } else { 7.5 };
            ui.c.fill_ellipse(cx, cy, k, k, *c);
            ui.c.stroke_ellipse(cx, cy, k, k, Color::rgba(255, 255, 255, 0.25), 1.0);
            ui.hit(Rect::new(x, 8.0, 24.0, 28.0), id);
            x += 25.0;
        }
        x += 12.0;
        for (i, k) in WIDTHS.iter().enumerate() {
            let id = (WIDTH, i);
            let r = Rect::new(x, 8.0, 28.0, 28.0);
            ui.plate(r, 7.0, id, Kind::Flat(self.width == i));
            let k = k / 2.0 + 0.5;
            ui.c.fill_ellipse(r.x + 14.0, r.y + 14.0, k, k, TEXT);
            x += 30.0;
        }
        x += 10.0;
        let can = |on| if on { Kind::Flat(false) } else { Kind::Off };
        for (id, g, on) in [
            (UNDO, '\u{E7A7}', self.at > 0),
            (REDO, '\u{E7A6}', self.at + 1 < self.steps.len()),
        ] {
            let r = Rect::new(x, 6.0, 34.0, 32.0);
            if on {
                ui.icon(r, g, id, can(true));
            } else {
                ui.glyph(g, &st.glyph, r, FAINT);
            }
            x += 36.0;
        }
        let end = w - crow_ui::caption::WIDTH - 8.0;
        if end - x > 60.0 {
            let t = Rect::new(x, 6.0, end - x, 32.0);
            ui.text("Screenshot", &st.small_r, t, MUTED);
        }
    }

    fn draw_bar(&mut self, ui: &mut Ui<'_, '_>) {
        let (w, h) = ui.size();
        let st = ui.st;
        let y = h - BAR_H + 10.0;
        let mut x = 16.0;
        for (label, id, kind) in [
            ("Copy", COPY, Kind::Primary),
            ("Save", SAVE, Kind::Normal),
            ("Save as...", SAVE_AS, Kind::Normal),
            ("Open in Paint", PAINT, Kind::Normal),
            ("Copy the text", READ, Kind::Normal),
        ] {
            let bw = ui.button_w(label);
            ui.button(Rect::new(x, y, bw, 34.0), label, id, kind);
            x += bw + 8.0;
        }
        let p = self.step().part;
        let size = format!("{:.0} x {:.0}", p.w, p.h);
        let sw = ui.width(&size, &st.small) + 4.0;
        let r = Rect::new(w - 20.0 - sw, y, sw, 34.0);
        ui.text(&size, &st.small_r, r, FAINT);
        let r = Rect::new(x + 8.0, y, w - 44.0 - sw - x, 34.0);
        match (&self.note, self.hint) {
            (_, Some(h)) => ui.text(h, &st.small, r, MUTED),
            (Some((n, bad)), _) => {
                let color = if *bad { AMBER } else { MUTED };
                ui.text(n, &st.small, r, color);
            }
            _ => {}
        }
    }

    fn draw_crop(&self, ui: &mut Ui<'_, '_>, chosen: Rect, whole: Rect) {
        let r = self.view.rect(chosen);
        let dim = Color::rgba(0, 0, 0, 0.55);
        let c = &mut ui.c;
        c.fill_rect(Rect::new(whole.x, whole.y, whole.w, r.y - whole.y), dim);
        let below = whole.bottom() - r.bottom();
        c.fill_rect(Rect::new(whole.x, r.bottom(), whole.w, below), dim);
        c.fill_rect(Rect::new(whole.x, r.y, r.x - whole.x, r.h), dim);
        c.fill_rect(
            Rect::new(r.right(), r.y, whole.right() - r.right(), r.h),
            dim,
        );
        c.stroke_round_rect(r, 1.0, ACCENT, 2.0);
    }
}

/// On whole pixels.
fn whole_pixels(r: Rect) -> Rect {
    let (x, y) = (r.x.round(), r.y.round());
    Rect::new(x, y, r.right().round() - x, r.bottom().round() - y)
}

pub fn bgra(p: Pixels) -> Bgra {
    Bgra {
        width: p.width,
        height: p.height,
        data: p.data,
    }
}

impl App for Editor {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let (w, h) = ui.size();
        self.area = Rect::new(16.0, TITLE_H + 6.0, w - 32.0, h - TITLE_H - BAR_H - 10.0);
        let area = self.area;
        let p = self.step().part;
        // A pixel of the picture is one of the screen's, unless it is too large.
        let k = self.fit(self.dpi);
        self.view = match self.zoom {
            Some((k, x, y)) => View { x, y, k },
            None => View {
                x: (area.x + (area.w - p.w * k) / 2.0).round() - p.x * k,
                y: (area.y + (area.h - p.h * k) / 2.0).round() - p.y * k,
                k,
            },
        };
        let shown = self.view.rect(p);
        ui.c.fill_round_rect(area.inset(-6.0, -4.0), 10.0, Color::rgba(0, 0, 0, 0.22));
        let v = self.view;
        ui.clip(crow_ui::app::intersect(area, shown), |ui| {
            let r = ui.r;
            self.draw_step(ui.c, r, v);
            if let Some((m, _)) = &self.doing {
                m.draw(ui.c, r, v);
            }
            if let Some((at, text)) = &self.typing {
                let size = self.letters();
                let m = Mark::Words {
                    at: *at,
                    text: text.clone(),
                    color: COLORS[self.color],
                    size,
                };
                m.draw(ui.c, r, v);
                // The caret.
                if let Ok(style) = words(r, size * v.k) {
                    let last = text.rsplit('\n').next().unwrap_or_default();
                    let line = size * v.k * 1.35;
                    let n = text.matches('\n').count() as f32;
                    let (x, y) = v.out(*at);
                    let x = x + ui.width(last, &style) + 1.0;
                    let caret = Rect::new(x, y + n * line + line * 0.12, 1.5, line * 0.76);
                    ui.c.fill_rect(caret, COLORS[self.color]);
                }
            }
            if let Some((chosen, _)) = self.cropping {
                self.draw_crop(ui, chosen, shown);
            }
        });
        ui.hit(area.inset(-6.0, -4.0), PICTURE);
        if let Some((chosen, true)) = self.cropping {
            let r = self.view.rect(chosen);
            let x = (r.right() - 84.0).clamp(area.x, area.right() - 84.0);
            let y = (r.bottom() + 8.0).min(area.bottom() - 40.0);
            let plate = Rect::new(x - 4.0, y - 4.0, 92.0, 44.0);
            ui.c.fill_round_rect(plate, 10.0, Color::rgba(30, 30, 36, 0.95));
            let (a, b) = (
                Rect::new(x, y, 40.0, 36.0),
                Rect::new(x + 44.0, y, 40.0, 36.0),
            );
            ui.icon(a, '\u{E711}', CROP_NO, Kind::Normal);
            ui.icon(b, '\u{E73E}', CROP_OK, Kind::Primary);
        }
        self.draw_tools(ui);
        self.draw_bar(ui);
        if self.asked {
            ui.ask(
                "Keep what you drew?",
                "It is neither copied nor saved yet.",
                &[
                    ("Back", ASK_BACK, Kind::Normal),
                    ("Don't keep", ASK_DROP, Kind::Normal),
                    ("Save", ASK_KEEP, Kind::Primary),
                ],
            );
        }
    }

    fn cursor(&self, _x: f32, _y: f32, over: Option<Id>) -> Cursor {
        match over {
            Some(PICTURE) if self.panning.is_some() => Cursor::Move,
            Some(PICTURE) if self.tool == Tool::Text => Cursor::Text,
            Some(PICTURE) => Cursor::Cross,
            _ => Cursor::Arrow,
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        if let Some(w) = cx.win {
            self.dpi = w.dpi() as f32;
        }
        match ev {
            Ev::Down { .. } if self.asked => return false,
            Ev::Down {
                x,
                y,
                id: Some(PICTURE),
                button,
                ..
            } => {
                if button != Button::Left {
                    self.panning = Some((x, y));
                    return true;
                }
                let p = self.view.back((x, y));
                self.note = None;
                if self.typing.is_some() {
                    self.stop_typing();
                    return true;
                }
                match self.tool {
                    Tool::Crop => {
                        self.from = p;
                        self.cropping = Some((between(p, p), false));
                    }
                    Tool::Text => {
                        // The middle of the line is where one clicked.
                        let up = self.letters() * 0.67;
                        self.typing = Some(((p.0, p.1 - up), String::new()));
                    }
                    _ => self.doing = self.mark_at(p).map(|m| (m, p)),
                }
            }
            Ev::Move { x, y } => {
                if let Some((px, py)) = self.panning {
                    let View { k, x: vx, y: vy } = self.view;
                    self.zoom = Some((k, vx + x - px, vy + y - py));
                    self.panning = Some((x, y));
                    return true;
                }
                let p = self.view.back((x, y));
                if self.doing.is_some() {
                    self.drag_to(p, cx.mods.shift);
                } else if let Some((r, false)) = &mut self.cropping
                    && *r != self.steps[self.at].part
                {
                    *r = crow_ui::app::intersect(self.steps[self.at].part, between(self.from, p));
                } else {
                    return false;
                }
            }
            Ev::Up { .. } => {
                self.panning = None;
                self.drop_mark(cx.r);
                let part = self.step().part;
                if let Some((r, done)) = &mut self.cropping {
                    if r.w < 4.0 || r.h < 4.0 {
                        (*r, *done) = (part, false);
                    } else if *r != part {
                        *done = true;
                    }
                }
            }
            Ev::Leave => {
                self.panning = None;
                self.doing = None;
            }
            Ev::Wheel {
                x,
                y,
                notches,
                across,
            } => {
                if cx.mods.shift || across {
                    let View { k, x: vx, y: vy } = self.view;
                    self.zoom = Some((k, vx + notches * 60.0, vy));
                } else {
                    self.zoom_by(notches, (x, y));
                }
            }
            Ev::Click(ASK_BACK) => self.asked = false,
            Ev::Click(ASK_DROP) => {
                (self.asked, self.kept) = (false, self.at);
                cx.close();
            }
            Ev::Click(ASK_KEEP) => {
                self.asked = false;
                let path = self.new_name();
                if self.save_to(cx.r, &path) {
                    cx.close();
                }
            }
            Ev::Click(id) => match id {
                (TOOL, i) => self.choose(TOOLS[i].0),
                (COLOR, i) => self.color = i,
                (WIDTH, i) => self.width = i,
                UNDO => self.undo(),
                REDO => self.redo(),
                COPY => self.copy(cx),
                SAVE => {
                    let path = self.new_name();
                    self.save_to(cx.r, &path);
                }
                SAVE_AS => self.save_as(cx),
                PAINT => self.in_paint(cx),
                READ => self.read(cx),
                CROP_OK => self.end_crop(true),
                CROP_NO => self.end_crop(false),
                _ => return false,
            },
            Ev::Ready => {
                while let Ok(f) = self.channel.1.try_recv() {
                    self.found(f, cx);
                }
            }
            Ev::Char(c) => {
                let Some((_, t)) = &mut self.typing else {
                    return false;
                };
                if !c.is_control() {
                    t.push(c);
                }
            }
            Ev::Key(vk) => return self.key(vk, cx),
            Ev::Close => {
                self.stop_typing();
                if self.at != self.kept && !self.asked {
                    self.asked = true;
                    cx.redraw();
                    return true;
                }
                return false;
            }
            _ => return false,
        }
        true
    }
}

impl Editor {
    fn key(&mut self, vk: u16, cx: &mut Cx<'_>) -> bool {
        if self.asked {
            match vk {
                k if k == VK_ESCAPE.0 => self.asked = false,
                k if k == VK_RETURN.0 => return self.on(Ev::Click(ASK_KEEP), cx),
                _ => return false,
            }
            return true;
        }
        if cx.mods.ctrl {
            match vk {
                0x5A if cx.mods.shift => self.redo(),
                0x5A => self.undo(),
                0x59 => self.redo(),
                0x43 => self.copy(cx),
                0x53 if cx.mods.shift => self.save_as(cx),
                0x53 => {
                    let path = self.new_name();
                    self.save_to(cx.r, &path);
                }
                0x50 => self.print(cx),
                0x45 => self.in_paint(cx),
                0x56 if self.typing.is_some() => {
                    let t = cx.win.and_then(crow_win32::clipboard::get_text);
                    if let (Some((_, s)), Some(t)) = (&mut self.typing, t) {
                        s.push_str(&t.replace("\r\n", "\n").replace('\r', "\n"));
                    }
                }
                0x57 => cx.close(),
                0x30 => self.zoom = None,
                0xBB | 0x6B | 0xBD | 0x6D => {
                    let a = self.area;
                    let way = if matches!(vk, 0xBB | 0x6B) { 1.0 } else { -1.0 };
                    self.zoom_by(way, (a.x + a.w / 2.0, a.y + a.h / 2.0));
                }
                _ => return false,
            }
            return true;
        }
        if let Some((_, t)) = &mut self.typing {
            match vk {
                k if k == VK_RETURN.0 => t.push('\n'),
                k if k == VK_BACK.0 => {
                    t.pop();
                }
                k if k == VK_ESCAPE.0 => self.stop_typing(),
                _ => return false,
            }
            return true;
        }
        match vk {
            k if k == VK_ESCAPE.0 && self.cropping.is_some() => self.end_crop(false),
            k if k == VK_ESCAPE.0 && self.zoom.is_some() => self.zoom = None,
            k if k == VK_ESCAPE.0 => cx.close(),
            k if k == VK_RETURN.0 && self.cropping.is_some() => self.end_crop(true),
            _ if cx.mods.alt => return false,
            0x43 => self.choose(Tool::Crop),
            0x50 => self.choose(Tool::Pen),
            0x48 => self.choose(Tool::Marker),
            0x41 => self.choose(Tool::Arrow),
            0x42 => self.choose(Tool::Box),
            0x4F => self.choose(Tool::Round),
            0x54 => self.choose(Tool::Text),
            0x55 => self.choose(Tool::Hide),
            0x31..=0x37 => self.color = usize::from(vk - 0x31),
            _ => return false,
        }
        true
    }

    /// What a snapshot shows.
    pub fn demo(&mut self, r: &Renderer) {
        let p = self.step().part;
        let (w, h) = (p.w, p.h);
        self.add_mark(Mark::Arrow {
            from: (w * 0.55, h * 0.75),
            to: (w * 0.36, h * 0.5),
            color: COLORS[0],
            width: 6.0,
        });
        self.add_mark(Mark::Words {
            at: (w * 0.56, h * 0.7),
            text: "Here".into(),
            color: COLORS[0],
            size: 26.0,
        });
        self.add_mark(Mark::Shape {
            r: Rect::new(w * 0.1, h * 0.1, w * 0.3, h * 0.2),
            color: COLORS[4],
            width: 3.0,
            round: false,
        });
        self.add_mark(Mark::Line {
            points: vec![(w * 0.5, h * 0.3), (w * 0.8, h * 0.3)],
            color: COLORS[2],
            width: 24.0,
            marker: true,
        });
        self.tool = Tool::Hide;
        let at = Rect::new(w * 0.6, h * 0.4, w * 0.25, h * 0.15);
        let shape = Mark::Shape {
            r: at,
            color: TEXT,
            width: 2.0,
            round: false,
        };
        self.doing = Some((shape, (0.0, 0.0)));
        self.drop_mark(r);
        self.note = Some(("Copied".into(), false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Saved, taken back, and something else drawn: that is not saved.
    #[test]
    fn what_is_not_saved_is_asked_about() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let p = Pixels {
            width: 30,
            height: 20,
            data: vec![255; 2400],
        };
        let mut e = Editor::new(&r, Path::new("a.png"), p).unwrap();
        let mark = || Mark::Arrow {
            from: (1.0, 1.0),
            to: (20.0, 9.0),
            color: COLORS[0],
            width: 2.0,
        };
        assert_eq!(e.at, e.kept);
        e.add_mark(mark());
        e.kept = e.at;
        e.undo();
        e.add_mark(mark());
        assert_ne!(e.at, e.kept);
        // Very many of them.
        e.kept = e.at;
        for _ in 0..500 {
            e.add_mark(mark());
            assert_ne!(e.at, e.kept);
        }
        e.kept = e.at;
        e.undo();
        e.redo();
        assert_eq!(e.at, e.kept);
    }

    #[test]
    fn edits() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let data = [40u8, 80, 120, 255].repeat(60 * 40);
        let p = Pixels {
            width: 60,
            height: 40,
            data,
        };
        let mut e = Editor::new(&r, Path::new("C:\\nowhere\\a.png"), p).unwrap();
        e.add_mark(Mark::Shape {
            r: Rect::new(10.0, 10.0, 20.0, 10.0),
            color: COLORS[0],
            width: 4.0,
            round: false,
        });
        // A dot is no arrow.
        e.add_mark(Mark::Arrow {
            from: (1.0, 1.0),
            to: (1.0, 1.0),
            color: COLORS[0],
            width: 4.0,
        });
        assert_eq!(e.at, 1);
        let out = e.result(&r).unwrap();
        let at = |p: &Pixels, x: u32, y: u32| {
            let i = ((y * p.width + x) * 4) as usize;
            [p.data[i], p.data[i + 1], p.data[i + 2]]
        };
        assert_eq!(at(&out, 50, 35), [40, 80, 120]);
        assert_eq!(at(&out, 20, 10), [48, 59, 255]);
        e.cropping = Some((Rect::new(10.2, 9.0, 30.0, 60.0), true));
        e.end_crop(true);
        let out = e.result(&r).unwrap();
        assert_eq!((out.width, out.height), (30, 31));
        assert_eq!(at(&out, 10, 1), [48, 59, 255]);
        e.undo();
        e.undo();
        assert!(e.step().marks.is_empty());
        assert_eq!(e.result(&r).unwrap().width, 60);
        e.redo();
        assert_eq!(e.step().marks.len(), 1);
        assert_eq!(e.new_name(), Path::new("C:\\nowhere\\a (edited).png"));
    }
}
