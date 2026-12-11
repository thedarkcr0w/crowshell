//! The window while a picture is edited: the picture with the part that stays, and a panel of
//! what can be done to it. The [`crate::App`] passes the mouse and the keyboard on, and does
//! what [`Did`] says.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use crow_render::{Canvas, Color, Image, Pixels, Rect, Renderer, can_write};
use crow_theme::{ACCENT, FAINT, MUTED, TEXT, window as wt};
use crow_ui::field::{Field, Typed};
use crow_ui::kit::{self, Kind, Styles, button};
use crow_win32::Win;
use crow_win32::cursor::Cursor;
use crow_win32::msg::{VK_ESCAPE, VK_RETURN};

use crate::edit::{Crop, Edit};
use crate::model::{BAR_H, name_of};

pub const PANEL_W: f32 = 290.0;
const M: f32 = 10.0;
/// Between the stage's edge and the picture: room for the grips.
const ROOM: f32 = 28.0;
/// The copy one looks at while editing is no larger than this.
pub const SMALL: (u32, u32) = (1600, 1200);
/// No picture becomes wider or higher than this.
const MOST: u32 = 20_000;

const SHAPES: [(&str, f32); 6] = [
    ("Free", 0.0),
    ("Original", -1.0),
    ("1 : 1", 1.0),
    ("4 : 3", 4.0 / 3.0),
    ("3 : 2", 1.5),
    ("16 : 9", 16.0 / 9.0),
];

const STRAIGHTEN: usize = 0;
/// Name, and what it goes up to on either side.
const SLIDERS: [(&str, f32); 5] = [
    ("Straighten", 45.0),
    ("Brightness", 1.0),
    ("Contrast", 1.0),
    ("Color", 1.0),
    ("Warmth", 1.0),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Shape(usize),
    TurnLeft,
    TurnRight,
    Mirror,
    Flip,
    Slider(usize),
    Width,
    Height,
    Undo,
    Redo,
    Reset,
    Copy,
    Save,
    Cancel,
    Yes,
    No,
    /// Swallows clicks.
    Panel,
}

/// What the app has to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Did {
    Nothing,
    Redraw,
    Leave,
    /// Into the file itself, or a copy beside it.
    Save {
        over: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    Slider(usize),
    Grip(i8, i8),
    /// From where, as it was then.
    Move((f32, f32), Crop),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Question {
    Replace,
    Discard,
}

/// The picture as it is seen now, and what it was made with.
struct Seen {
    turned: Pixels,
    turns: (u8, bool),
    edit: Edit,
    image: Rc<Image>,
}

pub struct Editor {
    pub path: PathBuf,
    /// The original can be written over: not one of a kind that can't be written, nor one of
    /// several pages, of which only one would be left.
    over: bool,
    /// Size of the whole picture, upright.
    full: (u32, u32),
    base: Pixels,
    pub edit: Edit,
    first: Edit,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    shape: usize,
    seen: Option<Seen>,
    st: Styles,
    hits: Vec<(Rect, Id)>,
    hover: Option<Id>,
    drag: Option<Drag>,
    /// What it was when the drag began.
    before: Option<Edit>,
    fields: [Field; 2],
    typing: Option<usize>,
    asking: Option<Question>,
    pub busy: bool,
    scroll: f32,
    /// How high the panel's content is, and how much of it is seen.
    tall: (f32, f32),
}

fn value(e: &Edit, i: usize) -> f32 {
    match i {
        STRAIGHTEN => e.angle,
        1 => e.brightness,
        2 => e.contrast,
        3 => e.saturation,
        _ => e.warmth,
    }
}

fn value_mut(e: &mut Edit, i: usize) -> &mut f32 {
    match i {
        STRAIGHTEN => &mut e.angle,
        1 => &mut e.brightness,
        2 => &mut e.contrast,
        3 => &mut e.saturation,
        _ => &mut e.warmth,
    }
}

impl Editor {
    /// `small` is the picture upright, as large as [`SMALL`]; `turns` how it was turned for
    /// viewing.
    pub fn new(
        r: &Renderer,
        path: &Path,
        full: (u32, u32),
        small: Pixels,
        turns: u8,
    ) -> crow_render::Result<Self> {
        let edit = Edit {
            turns,
            ..Default::default()
        };
        Ok(Self {
            path: path.to_path_buf(),
            over: can_write(path) && r.pages(path) == 1,
            full,
            base: small,
            first: Edit::default(),
            edit,
            undo: Vec::new(),
            redo: Vec::new(),
            shape: 0,
            seen: None,
            st: Styles::new(r)?,
            hits: Vec::new(),
            hover: None,
            drag: None,
            before: None,
            fields: Default::default(),
            typing: None,
            asking: None,
            busy: false,
            scroll: 0.0,
            tall: (0.0, 0.0),
        })
    }

    fn changed(&self) -> bool {
        self.edit != self.first
    }

    /// The picture's pixels after turning.
    fn frame(&self) -> (u32, u32) {
        self.edit.turned_size(self.full)
    }

    fn stage(size: (f32, f32)) -> Rect {
        let w = size.0 - PANEL_W - 3.0 * M;
        Rect::new(M, BAR_H, w.max(1.0), (size.1 - BAR_H - M).max(1.0))
    }

    fn panel(size: (f32, f32)) -> Rect {
        let h = (size.1 - BAR_H - M).max(1.0);
        Rect::new(size.0 - PANEL_W - M, BAR_H, PANEL_W, h)
    }

    /// Where the whole picture is.
    fn picture(&self, size: (f32, f32)) -> Rect {
        let s = Self::stage(size).inset(ROOM, ROOM);
        let (w, h) = self.frame();
        let (w, h) = (w.max(1) as f32, h.max(1) as f32);
        let k = (s.w / w).min(s.h / h).max(1e-4);
        let (w, h) = (w * k, h * k);
        Rect::new(s.x + (s.w - w) / 2.0, s.y + (s.h - h) / 2.0, w, h)
    }

    /// Where the part is that stays.
    fn part(&self, size: (f32, f32)) -> Rect {
        let p = self.picture(size);
        let c = self.edit.crop;
        Rect::new(
            p.x + c.l * p.w,
            p.y + c.t * p.h,
            (c.r - c.l) * p.w,
            (c.b - c.t) * p.h,
        )
    }

    fn grip(&self, size: (f32, f32), at: (f32, f32)) -> Option<(i8, i8)> {
        let r = self.part(size);
        let near = |v: f32, a: f32, b: f32| {
            if (v - a).abs() < 14.0 {
                -1
            } else if (v - b).abs() < 14.0 {
                1
            } else {
                0
            }
        };
        if !r.inset(-14.0, -14.0).contains(at.0, at.1) {
            return None;
        }
        let g = (near(at.0, r.x, r.right()), near(at.1, r.y, r.bottom()));
        (g != (0, 0)).then_some(g)
    }

    /// The shape the part keeps, in pixels.
    fn ratio(&self) -> Option<f32> {
        let (w, h) = self.frame();
        match SHAPES[self.shape].1 {
            0.0 => None,
            r if r < 0.0 => Some(w as f32 / h.max(1) as f32),
            r if h > w && r != 1.0 => Some(1.0 / r),
            r => Some(r),
        }
    }

    /// Remembers what was, before something changes.
    fn note(&mut self) {
        if self.undo.last() != Some(&self.edit) {
            self.undo.push(self.edit.clone());
        }
        self.redo.clear();
    }

    fn with(&mut self, f: impl FnOnce(&mut Edit)) -> Did {
        self.note();
        f(&mut self.edit);
        Did::Redraw
    }

    fn step(&mut self, back: bool) -> Did {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        // What is the same as now says nothing.
        while let Some(e) = from.pop() {
            if e != self.edit {
                to.push(std::mem::replace(&mut self.edit, e));
                break;
            }
        }
        self.shape = 0;
        Did::Redraw
    }

    /// The picture as it is seen: made again when something about it changed.
    fn look(&mut self, r: &Renderer) -> Option<Rc<Image>> {
        let turns = (self.edit.turns, self.edit.mirror);
        // What shows in the picture itself.
        let plain = Edit {
            crop: Crop::ALL,
            width: None,
            ..self.edit.clone()
        };
        if let Some(s) = &self.seen
            && s.edit == plain
        {
            return Some(s.image.clone());
        }
        let turned = match self.seen.take() {
            Some(s) if s.turns == turns => s.turned,
            _ => self.edit.oriented(&self.base),
        };
        let mut p = plain.straightened(&turned, Crop::ALL);
        plain.tone(&mut p);
        let image = Rc::new(r.image_from_pixels(&p, 96.0).ok()?);
        self.seen = Some(Seen {
            turned,
            turns,
            edit: plain,
            image: image.clone(),
        });
        Some(image)
    }

    // --- Events -----------------------------------------------------------------------------

    fn slide(&mut self, i: usize, x: f32, size: (f32, f32)) {
        let p = Self::panel(size);
        let (x0, w) = (p.x + 20.0, p.w - 40.0);
        let most = SLIDERS[i].1;
        let part = ((x - x0) / w).clamp(0.0, 1.0) * 2.0 - 1.0;
        // The middle holds it a little.
        let part = if part.abs() < 0.03 { 0.0 } else { part };
        let v = part * most;
        *value_mut(&mut self.edit, i) = if i == STRAIGHTEN {
            (v * 2.0).round() / 2.0
        } else {
            (v * 100.0).round() / 100.0
        };
    }

    pub fn find(&self, x: f32, y: f32) -> Option<Id> {
        let hit = self.hits.iter().rev().find(|(r, _)| r.contains(x, y));
        hit.map(|(_, id)| *id)
    }

    fn cx<'a>(&'a self, r: &'a Renderer, at: (f32, f32), size: (f32, f32)) -> kit::Cx<'a> {
        kit::Cx {
            win: None,
            r,
            st: &self.st,
            at,
            size,
        }
    }

    /// A click on something.
    fn click(&mut self, id: Id) -> Did {
        match id {
            Id::Shape(i) => {
                self.shape = i;
                if let Some(r) = self.ratio() {
                    let frame = self.frame();
                    return self.with(|e| {
                        e.crop = Crop::ALL.shaped(r, frame);
                        e.width = None;
                    });
                }
                Did::Redraw
            }
            Id::TurnLeft => self.with(|e| e.turn(false)),
            Id::TurnRight => self.with(|e| e.turn(true)),
            Id::Mirror => self.with(Edit::mirror),
            Id::Flip => self.with(Edit::flip),
            Id::Undo => self.step(true),
            Id::Redo => self.step(false),
            Id::Reset => {
                self.shape = 0;
                let first = self.first.clone();
                self.with(|e| *e = first)
            }
            Id::Copy if !self.busy => Did::Save { over: false },
            Id::Save if !self.busy => {
                self.asking = Some(Question::Replace);
                Did::Redraw
            }
            Id::Cancel => self.leave(),
            Id::Yes => match self.asking.take() {
                Some(Question::Replace) => Did::Save { over: true },
                Some(Question::Discard) => Did::Leave,
                None => Did::Redraw,
            },
            Id::No => {
                self.asking = None;
                Did::Redraw
            }
            _ => Did::Redraw,
        }
    }

    /// Away from here, after asking when something would be lost.
    pub fn leave(&mut self) -> Did {
        if self.changed() && self.asking.is_none() && !self.busy {
            self.asking = Some(Question::Discard);
            return Did::Redraw;
        }
        Did::Leave
    }

    pub fn down(&mut self, r: &Renderer, at: (f32, f32), size: (f32, f32), twice: bool) -> Did {
        let id = self.find(at.0, at.1);
        let field = match id {
            Some(Id::Width) => Some(0),
            Some(Id::Height) => Some(1),
            _ => None,
        };
        if field.is_none() {
            self.typed();
        }
        if let Some(i) = field {
            if self.typing != Some(i) {
                self.typing = Some(i);
                self.fields[i].select_all();
            } else {
                let mut f = std::mem::take(&mut self.fields[i]);
                f.press(&self.cx(r, at, size), twice);
                self.fields[i] = f;
            }
            return Did::Redraw;
        }
        match id {
            Some(Id::Slider(i)) => {
                if twice {
                    return self.with(|e| *value_mut(e, i) = 0.0);
                }
                self.before = Some(self.edit.clone());
                self.drag = Some(Drag::Slider(i));
                self.slide(i, at.0, size);
                Did::Redraw
            }
            Some(id) => self.click(id),
            None => {
                let part = self.part(size);
                self.drag = match self.grip(size, at) {
                    Some((x, y)) => Some(Drag::Grip(x, y)),
                    None if part.contains(at.0, at.1) => Some(Drag::Move(at, self.edit.crop)),
                    None => return Did::Nothing,
                };
                self.before = Some(self.edit.clone());
                Did::Nothing
            }
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn moved(&mut self, at: (f32, f32), size: (f32, f32)) -> Did {
        let p = self.picture(size);
        match self.drag {
            Some(Drag::Slider(i)) => self.slide(i, at.0, size),
            Some(Drag::Grip(x, y)) => {
                let (w, h) = self.frame();
                let k = self.ratio().map(|r| r * h as f32 / w.max(1) as f32);
                let to = ((at.0 - p.x) / p.w, (at.1 - p.y) / p.h);
                self.edit.crop = self.edit.crop.dragged((x, y), to.0, to.1, k);
                self.edit.width = None;
            }
            Some(Drag::Move(from, was)) => {
                let by = ((at.0 - from.0) / p.w, (at.1 - from.1) / p.h);
                self.edit.crop = was.moved(by.0, by.1);
            }
            None => {
                let hover = self.find(at.0, at.1);
                if hover == self.hover {
                    return Did::Nothing;
                }
                self.hover = hover;
            }
        }
        Did::Redraw
    }

    pub fn up(&mut self) -> Did {
        self.drag = None;
        match self.before.take() {
            Some(was) if was != self.edit => {
                self.undo.push(was);
                self.redo.clear();
                Did::Redraw
            }
            _ => Did::Nothing,
        }
    }

    pub fn wheel(&mut self, notches: f32, at: (f32, f32), size: (f32, f32)) -> Did {
        if !Self::panel(size).contains(at.0, at.1) {
            return Did::Nothing;
        }
        self.scroll -= crow_win32::wheel::by(notches, 48.0, Self::panel(size).h);
        Did::Redraw
    }

    pub fn cursor(&self, at: (f32, f32), size: (f32, f32)) -> Cursor {
        match self.find(at.0, at.1) {
            Some(Id::Width | Id::Height) => return Cursor::Text,
            Some(_) => return Cursor::Arrow,
            None => {}
        }
        let grip = match self.drag {
            Some(Drag::Grip(x, y)) => Some((x, y)),
            _ => self.grip(size, at),
        };
        match grip {
            Some((0, _)) => Cursor::Vertical,
            Some((_, 0)) => Cursor::Horizontal,
            Some((x, y)) if x == y => Cursor::Falling,
            Some(_) => Cursor::Rising,
            None if self.part(size).contains(at.0, at.1) => Cursor::Move,
            None => Cursor::Arrow,
        }
    }

    /// What was typed for the size.
    fn typed(&mut self) {
        let Some(i) = self.typing.take() else { return };
        let Ok(n) = self.fields[i].text.trim().parse::<u32>() else {
            return;
        };
        let (w, h) = self.edit.cropped_size(self.full);
        let k = f64::from(w) / f64::from(h.max(1));
        let wide = if i == 0 {
            f64::from(n)
        } else {
            (f64::from(n) * k).round()
        };
        let most = f64::from(MOST) * k.min(1.0);
        let wide = wide.clamp(1.0, most.max(1.0)) as u32;
        if n > 0 && wide != self.edit.size(self.full).0 {
            self.with(|e| e.width = Some(wide).filter(|n| *n != w));
        }
    }

    /// Whether something is being typed: keys belong there.
    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool) -> Did {
        if self.asking.is_some() {
            return match vk {
                k if k == VK_ESCAPE.0 => self.click(Id::No),
                k if k == VK_RETURN.0 => self.click(Id::Yes),
                _ => Did::Nothing,
            };
        }
        if let Some(i) = self.typing {
            match vk {
                k if k == VK_RETURN.0 => self.typed(),
                k if k == VK_ESCAPE.0 => self.typing = None,
                0x09 => {
                    self.typed();
                    self.typing = Some(1 - i);
                    self.fields[1 - i].select_all();
                }
                _ if self.fields[i].key(vk, ctrl, shift) == Typed::No => return Did::Nothing,
                _ => {}
            }
            return Did::Redraw;
        }
        match vk {
            k if k == VK_ESCAPE.0 => self.leave(),
            0x5A if ctrl && shift => self.step(false),
            0x5A if ctrl => self.step(true),
            0x59 if ctrl => self.step(false),
            0x53 if ctrl && !shift && self.over => self.click(Id::Save),
            0x53 if ctrl => self.click(Id::Copy),
            0x52 if shift => self.click(Id::TurnLeft),
            0x52 => self.click(Id::TurnRight),
            _ => Did::Nothing,
        }
    }

    pub fn char(&mut self, c: char, win: Option<Win>) -> Did {
        let Some(i) = self.typing else {
            return Did::Nothing;
        };
        if c.is_ascii_digit() || c.is_control() {
            self.fields[i].char(c, win);
            return Did::Redraw;
        }
        Did::Nothing
    }

    // --- Drawing ----------------------------------------------------------------------------

    pub fn draw(&mut self, c: &mut Canvas<'_>, r: &Renderer, size: (f32, f32)) {
        let image = self.look(r);
        let picture = self.picture(size);
        let part = self.part(size);
        c.clip(Self::stage(size), |c| {
            if let Some(img) = &image {
                c.photo(img, picture, 1.0, false);
            }
            self.draw_part(c, picture, part);
        });
        // Fields of its own, taken out while they are drawn with the rest of it at hand.
        let mut fields = std::mem::take(&mut self.fields);
        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        let mut scroll = self.scroll;
        let mut tall = self.tall;
        {
            let mut ui = kit::Ui::new(c, r, &self.st, self.hover, &mut hits);
            self.draw_panel(&mut ui, size, &mut fields, &mut scroll, &mut tall);
            if let Some(q) = self.asking {
                self.draw_question(&mut ui, size, q);
            }
        }
        self.fields = fields;
        self.hits = hits;
        self.scroll = scroll;
        self.tall = tall;
    }

    /// What stays, and what goes.
    fn draw_part(&self, c: &mut Canvas<'_>, p: Rect, r: Rect) {
        let dark = Color::rgba(0, 0, 0, 0.6);
        c.fill_rect(Rect::new(p.x, p.y, p.w, r.y - p.y), dark);
        c.fill_rect(
            Rect::new(p.x, r.bottom(), p.w, p.bottom() - r.bottom()),
            dark,
        );
        c.fill_rect(Rect::new(p.x, r.y, r.x - p.x, r.h), dark);
        c.fill_rect(Rect::new(r.right(), r.y, p.right() - r.right(), r.h), dark);
        let white = |a| Color::rgba(255, 255, 255, a);
        // Thirds, or a finer grid while it is straightened.
        let n = match self.drag {
            Some(Drag::Slider(STRAIGHTEN)) => 9,
            Some(Drag::Grip(..) | Drag::Move(..)) => 3,
            _ => 0,
        };
        for i in 1..n {
            let (x, y) = (
                r.x + r.w * i as f32 / n as f32,
                r.y + r.h * i as f32 / n as f32,
            );
            c.line((x, r.y), (x, r.bottom()), white(0.35), 1.0);
            c.line((r.x, y), (r.right(), y), white(0.35), 1.0);
        }
        c.stroke_round_rect(r, 0.0, white(0.85), 1.0);
        let l = 20.0f32.min(r.w / 2.0).min(r.h / 2.0);
        for (x, dx) in [(r.x, 1.0), (r.right(), -1.0)] {
            for (y, dy) in [(r.y, 1.0), (r.bottom(), -1.0)] {
                let (x, y) = (x - dx * 1.5, y - dy * 1.5);
                let points = [(x + dx * l, y), (x, y), (x, y + dy * l)];
                c.polyline(&points, white(1.0), 4.0);
            }
        }
        let (mx, my) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        for (a, b) in [
            ((mx - l / 2.0, r.y - 1.5), (mx + l / 2.0, r.y - 1.5)),
            (
                (mx - l / 2.0, r.bottom() + 1.5),
                (mx + l / 2.0, r.bottom() + 1.5),
            ),
            ((r.x - 1.5, my - l / 2.0), (r.x - 1.5, my + l / 2.0)),
            (
                (r.right() + 1.5, my - l / 2.0),
                (r.right() + 1.5, my + l / 2.0),
            ),
        ] {
            c.line(a, b, white(1.0), 4.0);
        }
    }

    fn draw_panel(
        &self,
        ui: &mut kit::Ui<'_, '_, Id>,
        size: (f32, f32),
        fields: &mut [Field; 2],
        scroll: &mut f32,
        tall: &mut (f32, f32),
    ) {
        let p = Self::panel(size);
        ui.card(p);
        ui.hit(p, Id::Panel);
        let foot = 130.0;
        let top = Rect::new(p.x, p.y + 1.0, p.w, (p.h - foot - 2.0).max(0.0));
        *scroll = scroll.clamp(0.0, (tall.0 - top.h).max(0.0));
        let start = top.y + 14.0 - *scroll;
        let mut end = start;
        ui.clip(top, |ui| end = self.draw_tools(ui, p, start, fields));
        *tall = (end - start + 24.0, top.h);
        ui.scrollbar(top, *scroll, tall.0);
        self.draw_foot(ui, Rect::new(p.x, p.bottom() - foot, p.w, foot));
    }

    /// Returns where they end.
    fn draw_tools(
        &self,
        ui: &mut kit::Ui<'_, '_, Id>,
        p: Rect,
        mut y: f32,
        fields: &mut [Field; 2],
    ) -> f32 {
        let (x, w) = (p.x + 20.0, p.w - 40.0);
        let heading = |ui: &mut kit::Ui<'_, '_, Id>, y: &mut f32, text: &str| {
            ui.text(text, &ui.st.heading, Rect::new(x, *y, w, 22.0), TEXT);
            *y += 30.0;
        };
        heading(ui, &mut y, "Crop and turn");
        let gap = 6.0;
        let third = (w - 2.0 * gap) / 3.0;
        for (i, (name, _)) in SHAPES.iter().enumerate() {
            let at = Rect::new(
                x + (i % 3) as f32 * (third + gap),
                y + (i / 3) as f32 * 34.0,
                third,
                28.0,
            );
            let kind = if i == self.shape {
                Kind::On
            } else {
                Kind::Normal
            };
            ui.button(at, &button(None, *name, Id::Shape(i), kind));
        }
        y += 76.0;
        let half = (w - gap) / 2.0;
        let four = [
            ('\u{E7A7}', "Turn left", Id::TurnLeft),
            ('\u{E7A6}', "Turn right", Id::TurnRight),
            ('\u{E8AB}', "Mirror", Id::Mirror),
            ('\u{E8CB}', "Flip", Id::Flip),
        ];
        for (i, (g, name, id)) in four.into_iter().enumerate() {
            let at = Rect::new(
                x + (i % 2) as f32 * (half + gap),
                y + (i / 2) as f32 * 36.0,
                half,
                30.0,
            );
            ui.button(at, &button(Some(g), name, id, Kind::Normal));
        }
        y += 78.0;
        self.draw_slider(ui, x, w, y, STRAIGHTEN);
        y += 54.0;
        heading(ui, &mut y, "Light and color");
        for i in 1..SLIDERS.len() {
            self.draw_slider(ui, x, w, y, i);
            y += 44.0;
        }
        y += 8.0;
        heading(ui, &mut y, "Size");
        let now = self.edit.size(self.full);
        for (i, (id, n)) in [(Id::Width, now.0), (Id::Height, now.1)]
            .into_iter()
            .enumerate()
        {
            if self.typing != Some(i) {
                fields[i].set(&n.to_string());
            }
            let at = Rect::new(x + i as f32 * 108.0, y, 84.0, 30.0);
            let focused = self.typing == Some(i);
            fields[i].draw(ui, at, id, focused, None, "");
            if i == 0 {
                let at = Rect::new(x + 88.0, y, 16.0, 30.0);
                ui.text("\u{D7}", &ui.st.body_c, at, MUTED);
            }
        }
        let at = Rect::new(x + 200.0, y, 48.0, 30.0);
        ui.text("pixels", &ui.st.body, at, MUTED);
        y + 30.0
    }

    fn draw_slider(&self, ui: &mut kit::Ui<'_, '_, Id>, x: f32, w: f32, y: f32, i: usize) {
        let (name, most) = SLIDERS[i];
        let v = value(&self.edit, i);
        ui.text(name, &ui.st.body, Rect::new(x, y, w, 18.0), TEXT);
        let text = if i == STRAIGHTEN {
            format!("{v:.1}\u{B0}").replace(".0", "")
        } else {
            format!("{:.0}", v * 100.0)
        };
        let color = if v == 0.0 { FAINT } else { MUTED };
        ui.text(&text, &ui.st.small_r, Rect::new(x, y, w, 18.0), color);
        let ty = y + 28.0;
        let white = |a| Color::rgba(255, 255, 255, a);
        let track = Rect::new(x, ty - 1.5, w, 3.0);
        ui.c.fill_round_rect(track, 1.5, white(0.14));
        let mid = x + w / 2.0;
        let at = mid + v / most * w / 2.0;
        let on = Rect::new(mid.min(at), ty - 1.5, (at - mid).abs(), 3.0);
        ui.c.fill_round_rect(on, 1.5, ACCENT);
        ui.c.fill_rect(Rect::new(mid - 0.5, ty - 5.0, 1.0, 10.0), white(0.3));
        let hot = ui.hot(Id::Slider(i)) || self.drag == Some(Drag::Slider(i));
        let k = if hot { 8.0 } else { 7.0 };
        ui.c.fill_ellipse(at, ty, k, k, TEXT);
        ui.c.fill_ellipse(at, ty, k - 3.0, k - 3.0, ACCENT);
        ui.hit(Rect::new(x - 8.0, ty - 12.0, w + 16.0, 24.0), Id::Slider(i));
    }

    fn draw_foot(&self, ui: &mut kit::Ui<'_, '_, Id>, f: Rect) {
        let (x, w) = (f.x + 20.0, f.w - 40.0);
        let line = Rect::new(f.x + 1.0, f.y, f.w - 2.0, 1.0);
        ui.c.fill_rect(line, wt::BORDER);
        let on = |yes: bool, k: Kind| if yes { k } else { Kind::Off };
        let y = f.y + 12.0;
        let small = [
            button(
                Some('\u{E7A7}'),
                "Undo",
                Id::Undo,
                on(!self.undo.is_empty(), Kind::Quiet),
            ),
            button(
                Some('\u{E7A6}'),
                "Redo",
                Id::Redo,
                on(!self.redo.is_empty(), Kind::Quiet),
            ),
            button(None, "Reset", Id::Reset, on(self.changed(), Kind::Quiet)),
        ];
        ui.buttons_left(x - 12.0, y, 28.0, &small);
        let changed = self.changed() && !self.busy;
        let y = y + 36.0;
        let label = if self.busy {
            "Saving…"
        } else {
            "Save a copy"
        };
        let copy = button(None, label, Id::Copy, on(changed, Kind::Primary));
        ui.button(Rect::new(x, y, w, 32.0), &copy);
        let y = y + 38.0;
        let half = (w - 8.0) / 2.0;
        let over = changed && self.over;
        let save = button(None, "Save", Id::Save, on(over, Kind::Normal));
        ui.button(Rect::new(x, y, half, 32.0), &save);
        let cancel = button(None, "Cancel", Id::Cancel, Kind::Normal);
        ui.button(Rect::new(x + half + 8.0, y, half, 32.0), &cancel);
    }

    fn draw_question(&self, ui: &mut kit::Ui<'_, '_, Id>, size: (f32, f32), q: Question) {
        let (w, h) = size;
        let all = Rect::new(0.0, BAR_H, w, h - BAR_H);
        ui.c.fill_rect(all, Color::rgba(0, 0, 0, 0.5));
        ui.hit(all, Id::Panel);
        let (title, text, yes, no) = match q {
            Question::Replace => (
                "Replace the original?",
                format!(
                    "{} becomes what you see here; as it was it is gone then.",
                    name_of(&self.path)
                ),
                "Replace",
                "Don't",
            ),
            Question::Discard => (
                "Leave without saving?",
                "What you changed is lost then.".to_string(),
                "Leave",
                "Go on editing",
            ),
        };
        let cw = 400.0f32.min(w - 40.0);
        let r = Rect::new((w - cw) / 2.0, (h - 160.0) / 2.0, cw, 160.0);
        ui.c.shadow(r, 14.0, 10.0, 32.0, Color::rgba(0, 0, 0, 0.5));
        ui.c.fill_round_rect(r, 14.0, Color::rgba(38, 38, 44, 1.0));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 13.5, wt::BORDER, 1.0);
        let at = Rect::new(r.x + 24.0, r.y + 20.0, cw - 48.0, 24.0);
        ui.text(title, &ui.st.heading, at, TEXT);
        let at = Rect::new(r.x + 24.0, r.y + 52.0, cw - 48.0, 44.0);
        ui.wrapped(&text, &ui.st.wrap, at, MUTED);
        let two = [
            button(None, yes, Id::Yes, Kind::Danger),
            button(None, no, Id::No, Kind::Normal),
        ];
        ui.buttons_right(r.right() - 20.0, r.bottom() - 50.0, 32.0, &two);
    }
}

/// `Photo (edited).jpg`, beside the picture, with a number when there is one already. What
/// can't be written becomes a JPEG, or a PNG when one can see through it.
pub fn copy_name(path: &Path, see_through: bool) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = match path.extension() {
        Some(e) if can_write(path) => e.to_string_lossy().into_owned(),
        _ if see_through => "png".into(),
        _ => "jpg".into(),
    };
    let stem = stem.trim_end_matches(" (edited)");
    (1..)
        .map(|n| match n {
            1 => format!("{stem} (edited).{ext}"),
            n => format!("{stem} (edited {n}).{ext}"),
        })
        .map(|n| path.with_file_name(n))
        .find(|p| !p.exists())
        .unwrap_or_default()
}

/// Does what was wished to the whole picture and writes it. Takes a while: worker threads
/// only.
pub fn save(path: &Path, edit: &Edit, over: bool) -> Result<PathBuf, String> {
    let words = |e: crow_win32::Error| e.message().trim().to_string();
    let r = Renderer::new().map_err(words)?;
    let all = (u32::MAX, u32::MAX);
    let p = r
        .decode_photo(&path.to_string_lossy(), all, 0)
        .map_err(words)?;
    let mut out = edit.apply(&p.pixels);
    let (w, h) = edit.size(p.full);
    drop(p);
    if (w, h) != (out.width, out.height) {
        out = r.resized(&out, w, h, true).map_err(words)?;
    }
    let see_through = out.data.as_chunks::<4>().0.iter().any(|c| c[3] < 255);
    let to = match over && r.pages(path) == 1 {
        true => path.to_path_buf(),
        false => copy_name(path, see_through),
    };
    r.save_edited(path, &to, &out).map_err(words)?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_have_names_of_their_own() {
        let dir = std::env::temp_dir().join(format!("crow-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.JPG");
        assert_eq!(copy_name(&p, false), dir.join("a (edited).JPG"));
        std::fs::write(dir.join("a (edited).JPG"), b"x").unwrap();
        assert_eq!(copy_name(&p, false), dir.join("a (edited 2).JPG"));
        assert_eq!(
            copy_name(&dir.join("b.webp"), true).extension().unwrap(),
            "png"
        );
        assert_eq!(
            copy_name(&dir.join("b.heic"), false).extension().unwrap(),
            "jpg"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_what_is_seen() {
        let _com = crow_win32::com::init_mta();
        let dir = std::env::temp_dir().join(format!("crow-saved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.png");
        let r = Renderer::new().unwrap();
        let px = Pixels {
            width: 40,
            height: 20,
            data: [10, 20, 30, 255].repeat(800),
        };
        r.save(&px, &p.to_string_lossy()).unwrap();
        let mut e = Edit {
            width: Some(30),
            ..Default::default()
        };
        e.crop.r = 0.5;
        let to = save(&p, &e, false).unwrap();
        assert_eq!(r.file_image_size(&to.to_string_lossy()), Ok((30, 30)));
        assert_eq!(r.file_image_size(&p.to_string_lossy()), Ok((40, 20)));
        save(&p, &e, true).unwrap();
        assert_eq!(r.file_image_size(&p.to_string_lossy()), Ok((30, 30)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file with pages of two by two gray pixels.
    fn fax(pages: usize) -> Vec<u8> {
        let mut b = b"II*\0\x08\0\0\0".to_vec();
        for n in 0..pages {
            let at = b.len() as u32;
            let pixels = at + 102;
            let next = if n + 1 < pages { at + 106 } else { 0 };
            b.extend(8u16.to_le_bytes());
            // Width, height, bits, not compressed, black is zero, where, rows, bytes.
            for (tag, v) in [
                (256u16, 2u32),
                (257, 2),
                (258, 8),
                (259, 1),
                (262, 1),
                (273, pixels),
                (278, 2),
                (279, 4),
            ] {
                b.extend(tag.to_le_bytes());
                b.extend(4u16.to_le_bytes());
                b.extend(1u32.to_le_bytes());
                b.extend(v.to_le_bytes());
            }
            b.extend(next.to_le_bytes());
            b.extend([n as u8, 60, 120, 240]);
        }
        b
    }

    #[test]
    fn no_page_is_lost() {
        let _com = crow_win32::com::init_mta();
        let dir = std::env::temp_dir().join(format!("crow-pages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("fax.tif");
        std::fs::write(&p, fax(3)).unwrap();
        let r = Renderer::new().unwrap();
        assert_eq!(r.pages(&p), 3);
        let mut edit = Edit::default();
        edit.mirror();
        let to = save(&p, &edit, true).unwrap();
        assert_eq!(to, dir.join("fax (edited).tif"));
        assert_eq!((r.pages(&to), r.pages(&p)), (1, 3));
        assert_eq!(std::fs::read(&p).unwrap(), fax(3));
        let px = || Pixels {
            width: 2,
            height: 2,
            data: vec![255; 16],
        };
        assert!(r.save_edited(&to, &p, &px()).is_err());
        // Nor is it offered.
        let mut e = Editor::new(&r, &p, (2, 2), px(), 0).unwrap();
        e.click(Id::Mirror);
        assert!(!e.over);
        assert_eq!(e.key(b'S'.into(), true, false), Did::Save { over: false });
        // With one page, it can be.
        std::fs::write(&p, fax(1)).unwrap();
        assert!(Editor::new(&r, &p, (2, 2), px(), 0).unwrap().over);
        assert_eq!(save(&p, &edit, true).unwrap(), p);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_and_redo() {
        let r = Renderer::new().unwrap();
        let px = Pixels {
            width: 4,
            height: 2,
            data: vec![255; 32],
        };
        let mut e = Editor::new(&r, Path::new("a.jpg"), (400, 200), px, 0).unwrap();
        e.click(Id::TurnRight);
        e.click(Id::Shape(2));
        assert_eq!(e.edit.cropped_size(e.full), (200, 200));
        e.step(true);
        assert_eq!(e.edit.cropped_size(e.full), (200, 400));
        e.step(false);
        assert_eq!(e.edit.cropped_size(e.full), (200, 200));
        e.step(true);
        e.step(true);
        assert!(!e.changed());
        assert_eq!(e.leave(), Did::Leave);
        e.click(Id::Mirror);
        assert_eq!(e.leave(), Did::Redraw); // asks
        assert_eq!(e.click(Id::No), Did::Redraw);
        assert_eq!(e.click(Id::Save), Did::Redraw); // asks
        assert_eq!(e.click(Id::Yes), Did::Save { over: true });
    }
}
