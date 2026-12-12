//! CrowShell Paint: what Windows 7's Paint did, done smoothly. Pencil, brushes, marker, spray,
//! filling, text, shapes; selecting, moving, resizing, cropping, turning; pasting and saving
//! as PNG, JPEG or BMP.
//!
//! What was just drawn as a shape, typed as text or pasted can still be moved and resized
//! until one clicks elsewhere (or presses Enter; Esc takes it back).
//!
//! Keys: P pencil, B brush, I pen, M marker, Y spray, F fill, T text, E eraser, K pick a color,
//! S select (rectangular or free-form: the arrow on its button), L line, R rectangle,
//! O ellipse; [ and ] the size, X swaps the colors; Ctrl+Z/Y, X/C/V/A, N/O/S, Shift+S; Ctrl+wheel, Ctrl+plus and minus (or Page Up and Down) zoom, Ctrl+1
//! 100 %, Ctrl+0 all of it; Space or the middle button and the mouse move the picture about;
//! Ctrl+R turns it, Ctrl+W resizes, Ctrl+Shift+X crops, Ctrl+Shift+I inverts the colors.
//! A curve is a line that is then pulled at twice; a polygon has a corner for each click, until
//! one clicks on the first or twice. Shift while drawing: straight lines, squares and circles. Ctrl while a selection is dragged
//! leaves a copy where it was. A free-form selection is what its outline goes round (the
//! nonzero rule: a place gone round twice is in); copied or cropped, it is its rectangle with
//! the second color around the shape, as in Windows' Paint.
//!
//! ```text
//! crowshell-paint [picture]
//! crowshell-paint --snapshot out.png [picture]    # CROWSHELL_SNAPSHOT_DEMO=1 draws something
//!                                                 # (=freeform, freeform-moved, inverted, ...)
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod lasso;
mod pixels;
mod shapes;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{
    Align, Backend, Color, Image, Pen, Pixels, Raster, Rect, Renderer, TextStyle, WEIGHT_BOLD,
    WEIGHT_NORMAL,
};
use crow_theme::window::BORDER;
use crow_theme::{ACCENT, AMBER, FAINT, MUTED, TEXT};
use crow_ui::app::field::{Field, to_byte, to_unit, word_after, word_before};
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, SCRIM, Ui, utf16};
use crow_ui::draft::Draft;
use crow_ui::menu::Entry;
use crow_win32::cursor::Cursor;
use crow_win32::msg::*;
use crow_win32::{PxRect, console, dpi};

use lasso::Lasso;
use pixels::{Turn, ink};
use shapes::{Look, Path as Drawn, Shape};

const CLASS: &str = "CrowShell.Paint";
const SIZE: (f32, f32) = (1180.0, 780.0);
const NEW: (u32, u32) = (1000, 600);
const TITLE_H: f32 = 42.0;
const RIBBON_H: f32 = 98.0;
/// How wide the ribbon is.
const RIBBON_W: f32 = 1118.0;
const STATUS_H: f32 = 30.0;
const ZOOMS: std::ops::RangeInclusive<f32> = 0.05..=32.0;
/// What can be taken back is kept up to this many bytes.
const MAX_UNDO: usize = 384 << 20;
/// The largest side of a picture.
const MAX_SIDE: u32 = 16384;

const FILE: Id = (1, 0);
const DO: u16 = 2;
const TOOL: u16 = 3;
const SHAPE: u16 = 4;
const SHEET: Id = (5, 0);
const SIZER: Id = (6, 0);
const COLOR: u16 = 7;
const PALETTE: u16 = 8;
const EDIT: Id = (9, 0);
const GRIP: u16 = 10;
const ZOOM: Id = (11, 0);
const ZOOM_BTN: u16 = 12;
const SV: Id = (13, 0);
const HUE: Id = (14, 0);
const HEX: Id = (15, 0);
const ASK: u16 = 16;
const RESIZE: u16 = 17;
const FIELD: u16 = 18;
const CARD: Id = (19, 0);
const LOOK: u16 = 20;
const FONT: u16 = 21;
/// To the rest of the ribbon, where there is no room for all of it.
const RIBBON: u16 = 22;
/// The arrow on the Select tool: rectangular or free-form, and what is done to a selection.
const SELECT_AS: Id = (23, 0);

// Commands: buttons and menu entries.
const C_NEW: usize = 1;
const C_OPEN: usize = 2;
const C_SAVE: usize = 3;
const C_SAVE_AS: usize = 4;
const C_WALLPAPER: usize = 5;
const C_EXIT: usize = 6;
const C_PRINT: usize = 7;
const C_UNDO: usize = 10;
const C_REDO: usize = 11;
const C_CUT: usize = 12;
const C_COPY: usize = 13;
const C_PASTE: usize = 14;
const C_DELETE: usize = 15;
const C_ALL: usize = 16;
const C_CROP: usize = 20;
const C_RESIZE: usize = 21;
const C_ROTATE: usize = 22;
const C_INVERT: usize = 23;
const C_SEE: usize = 24;
const C_REPLACE: usize = 25;
const C_NOTHING: usize = 26;
/// All but what is selected, as Windows 7's Paint's "Invert selection".
const C_INVERT_SEL: usize = 27;
/// The Select tool's shapes, as Windows' Paint has them.
const C_RECT_SEL: usize = 28;
const C_FREE_SEL: usize = 29;
const C_TURN: usize = 30;
const C_FONT: usize = 50;
const C_RECENT: usize = 100;
/// So many pictures of late are listed.
const RECENT: usize = 10;

const T_SPRAY: usize = 1;
const T_NOTE: usize = 2;
/// Keeping what is not saved, a while after it changed.
const T_KEEP: usize = 3;
const KEEP_MS: u32 = 15_000;

const FONTS: [&str; 10] = [
    "Segoe UI",
    "Arial",
    "Calibri",
    "Cascadia Mono",
    "Comic Sans MS",
    "Georgia",
    "Impact",
    "Segoe Print",
    "Times New Roman",
    "Verdana",
];

const COLORS: [(u8, u8, u8); 20] = [
    (0, 0, 0),
    (127, 127, 127),
    (136, 0, 21),
    (237, 28, 36),
    (255, 127, 39),
    (255, 242, 0),
    (34, 177, 76),
    (0, 162, 232),
    (63, 72, 204),
    (163, 73, 164),
    (255, 255, 255),
    (195, 195, 195),
    (185, 122, 87),
    (255, 174, 201),
    (255, 201, 14),
    (239, 228, 176),
    (181, 230, 29),
    (153, 217, 234),
    (112, 146, 190),
    (200, 191, 231),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Select,
    Pencil,
    Brush,
    Pen,
    Marker,
    Spray,
    Fill,
    Text,
    Eraser,
    Pick,
    Shape,
}

impl Tool {
    /// The ones with a button: picture, name, key.
    const ALL: [(Self, char, &'static str, char); 10] = [
        (Self::Select, '\u{EF20}', "Select", 'S'),
        (Self::Pencil, '\u{E70F}', "Pencil", 'P'),
        (Self::Brush, '\u{E771}', "Brush", 'B'),
        (Self::Pen, '\u{EDFB}', "Pen", 'I'),
        (Self::Marker, '\u{E7E6}', "Marker", 'M'),
        (Self::Spray, ' ', "Spray", 'Y'),
        (Self::Fill, '\u{E88F}', "Fill", 'F'),
        (Self::Text, '\u{E8D2}', "Text", 'T'),
        (Self::Eraser, '\u{E75C}', "Eraser", 'E'),
        (Self::Pick, '\u{EF3C}', "Pick a color", 'K'),
    ];

    /// Draws as the mouse moves.
    fn strokes(self) -> bool {
        matches!(
            self,
            Self::Pencil | Self::Brush | Self::Pen | Self::Marker | Self::Spray | Self::Eraser
        )
    }

    /// Which of the sizes is its own.
    fn size_slot(self) -> usize {
        match self {
            Self::Pencil => 0,
            Self::Brush => 1,
            Self::Pen => 2,
            Self::Marker => 3,
            Self::Spray => 4,
            Self::Eraser => 5,
            _ => 6,
        }
    }
}

/// Pixels that are kept to go back to, compressed when that is worth it and quick: pictures
/// that are drawn become a tenth or less.
struct Held {
    packed: bool,
    data: Vec<u8>,
    /// How many bytes it was.
    len: usize,
}

impl Held {
    /// Three milliseconds for the largest that is compressed.
    const QUICK: std::ops::Range<usize> = 16 << 10..4 << 20;

    fn new(data: Vec<u8>) -> Self {
        let len = data.len();
        let packed = Some(&data).filter(|d| Self::QUICK.contains(&d.len()));
        match packed.and_then(|d| crow_win32::compress::pack(d)) {
            Some(p) => Self {
                packed: true,
                data: p,
                len,
            },
            None => Self {
                packed: false,
                data,
                len,
            },
        }
    }

    fn whole(self) -> Option<Vec<u8>> {
        match self.packed {
            true => crow_win32::compress::unpack(&self.data, self.len),
            false => Some(self.data),
        }
    }
}

/// What takes a step back (or forward again).
enum Step {
    /// What was there before.
    Patch(PxRect, Held),
    /// The whole picture, which had another size: its width and height.
    Whole((u32, u32), Held),
}

impl Step {
    fn patch(at: PxRect, data: Vec<u8>) -> Self {
        Step::Patch(at, Held::new(data))
    }

    fn all(p: Pixels) -> Self {
        Step::Whole((p.width, p.height), Held::new(p.data))
    }
}

struct Undo {
    step: Step,
    /// It goes together with the one before it.
    joined: bool,
}

impl Undo {
    fn bytes(&self) -> usize {
        match &self.step {
            Step::Patch(_, d) | Step::Whole(_, d) => d.data.len(),
        }
    }
}

/// A stroke being drawn.
struct Stroke {
    tool: Tool,
    color: Color,
    size: f32,
    points: Vec<(f32, f32)>,
    /// The picture before it.
    before: Pixels,
    touched: Option<PxRect>,
}

/// Something that is over the picture and not yet part of it.
struct Float {
    /// Two opposite corners, in pixels of the picture.
    a: (f32, f32),
    b: (f32, f32),
    kind: What,
}

enum What {
    /// Something cut out or pasted, and whether there is a hole where it was.
    Pixels {
        raster: Raster,
        cut: bool,
        /// As it was before the second color was made see-through in it.
        solid: Option<Pixels>,
        /// A free-form selection's outline, in parts of the rectangle's width and height;
        /// outside it the pixels are see-through.
        outline: Option<Vec<(f32, f32)>>,
    },
    Shape(Shape, Look),
    /// A curve or a polygon.
    Drawn(Drawn, Look),
    Text(TextBox),
}

#[derive(Default)]
struct TextBox {
    text: String,
    caret: usize,
    /// The selection's other end.
    anchor: usize,
    /// What the text was, for Ctrl+Z.
    past: Vec<(String, usize)>,
    /// The last change was typing.
    typing: bool,
    raster: Option<Raster>,
    style: Option<TextStyle>,
}

impl TextBox {
    fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    fn go(&mut self, to: usize, select: bool) {
        self.caret = to;
        if !select {
            self.anchor = to;
        }
        self.typing = false;
    }

    /// Types something in place of what is selected.
    fn insert(&mut self, s: &str) {
        let (a, b) = self.selection();
        if a == b && s.is_empty() {
            return;
        }
        // What is typed in one go is taken back in one go.
        let typing = a == b && s.chars().count() == 1 && s != "\n";
        if !(typing && self.typing) {
            self.past.push((self.text.clone(), self.caret));
        }
        self.typing = typing;
        self.text.replace_range(a..b, s);
        self.caret = a + s.len();
        self.anchor = self.caret;
    }

    /// Takes the last change of the text back; whether there was one.
    fn undo(&mut self) -> bool {
        let Some((text, caret)) = self.past.pop() else {
            return false;
        };
        self.text = text;
        self.go(caret, false);
        true
    }

    fn before(&self) -> usize {
        let before = self.text[..self.caret].char_indices().next_back();
        before.map_or(0, |(i, _)| i)
    }

    fn after(&self) -> usize {
        let c = self.text[self.caret..].chars().next();
        c.map_or(self.caret, |c| self.caret + c.len_utf8())
    }
}

/// Two points no farther apart than that.
fn near(a: (f32, f32), b: (f32, f32), far: f32) -> bool {
    (a.0 - b.0).hypot(a.1 - b.1) <= far
}

impl Float {
    fn rect(&self) -> Rect {
        let ((ax, ay), (bx, by)) = (self.a, self.b);
        Rect::new(ax.min(bx), ay.min(by), (ax - bx).abs(), (ay - by).abs())
    }

    /// There is more to come of a curve or a polygon.
    fn unfinished(&self) -> bool {
        matches!(&self.kind, What::Drawn(d, _) if d.open)
    }

    /// The points of a curve or polygon.
    fn points(&self) -> Vec<(f32, f32)> {
        match &self.kind {
            What::Drawn(d, _) => d.points(self.a, self.b),
            _ => Vec::new(),
        }
    }

    fn set_points(&mut self, points: &[(f32, f32)]) {
        if let What::Drawn(d, _) = &mut self.kind {
            (self.a, self.b) = d.set(points);
        }
    }

    fn close(&mut self) {
        if let What::Drawn(d, _) = &mut self.kind {
            d.open = false;
        }
    }

    /// Where it is held to resize it: the place, and which side each corner's x and y are
    /// moved by (0: `a`, 1: `b`, 2: none).
    fn grips(&self) -> Vec<((f32, f32), (u8, u8))> {
        if self.unfinished() {
            return Vec::new();
        }
        let ((ax, ay), (bx, by)) = (self.a, self.b);
        let (mx, my) = ((ax + bx) / 2.0, (ay + by) / 2.0);
        match self.kind {
            What::Shape(Shape::Line, _) => vec![((ax, ay), (0, 0)), ((bx, by), (1, 1))],
            What::Text(_) => vec![
                ((ax, my), (0, 2)),
                ((bx, my), (1, 2)),
                ((bx, by), (1, 1)),
                ((ax, by), (0, 1)),
            ],
            _ => vec![
                ((ax, ay), (0, 0)),
                ((mx, ay), (2, 0)),
                ((bx, ay), (1, 0)),
                ((bx, my), (1, 2)),
                ((bx, by), (1, 1)),
                ((mx, by), (2, 1)),
                ((ax, by), (0, 1)),
                ((ax, my), (0, 2)),
            ],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    None,
    Stroke,
    /// Drawing a new shape or text box from a corner.
    Make(Shape),
    /// Pulling at the last point of a curve or polygon.
    Bend,
    Select((f32, f32)),
    /// A free-form selection's outline is drawn ([`Paint::drawing`]).
    Lasso,
    Move {
        from: (f32, f32),
        a: (f32, f32),
        b: (f32, f32),
    },
    Grip((u8, u8)),
    /// From where, and how the view was.
    Pan((f32, f32), (f32, f32)),
    /// The edge of the sheet: which way.
    Sheet(bool, bool),
    Sizer,
    Zoom,
    Sv,
    Hue,
    Field,
    Caret,
}

/// Where Tab goes on the resize card: width, height, the slants, its two check boxes, and
/// whether the sizes are in percent or pixels ([`RESIZE_BY`]).
const RESIZE_STOPS: usize = 7;
/// The stop of "By: Percentage / Pixels".
const RESIZE_BY: usize = 6;
/// The order of the stops as they are on the card, top to bottom.
const RESIZE_ORDER: [usize; RESIZE_STOPS] = [RESIZE_BY, 0, 1, 2, 3, 4, 5];

/// A card over the window.
#[allow(clippy::large_enum_variant)] // there is one
enum Over {
    None,
    /// The color being mixed: hue, saturation, value.
    Colors(f32, f32, f32, Field),
    Resize {
        w: Field,
        h: Field,
        /// Degrees it is slanted by, across and down.
        slant: [Field; 2],
        keep: bool,
        smooth: bool,
        /// The width and height are in percent of what it is now (Windows' "By: Percentage").
        percent: bool,
    },
}

impl Over {
    /// The fields of the resize card: width, height, slant across and down.
    fn resize_field(&mut self, i: usize) -> Option<&mut Field> {
        let Over::Resize { w, h, slant, .. } = self else {
            return None;
        };
        match i {
            0 => Some(w),
            1 => Some(h),
            i => slant.get_mut(i - 2),
        }
    }
}

/// What is done once unsaved changes are dealt with.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Then {
    Close,
    New,
    Open(PathBuf),
    Choose,
}

enum Done {
    /// And whether it was made smaller.
    Opened(PathBuf, Result<Pixels, String>, bool),
    Chosen(PathBuf),
    SaveTo(Option<PathBuf>),
    Saved(PathBuf, usize, Result<(), String>),
    Note(String, bool),
}

struct Paint {
    img: Raster,
    path: Option<PathBuf>,
    undo: Vec<Undo>,
    redo: Vec<Undo>,
    /// How many steps there were when it was saved; none when there is no way back to that.
    saved: Option<usize>,
    /// Steps let go of, at the far end.
    forgotten: usize,
    tool: Tool,
    /// What the color picker goes back to.
    last: Tool,
    shape: Shape,
    outline: bool,
    filled: bool,
    sizes: [f32; 7],
    /// Left and right button.
    colors: [Color; 2],
    /// What is moved or pasted is see-through where it is of the second color.
    see_through: bool,
    /// Which of them the palette sets.
    color_on: usize,
    stroke: Option<Stroke>,
    float: Option<Float>,
    sel: Option<PxRect>,
    /// The selection was turned inside out: all of the picture but this part of it is
    /// selected, as long as it is still [`Paint::sel`] ([`Paint::hole`]).
    inverted: Option<PxRect>,
    /// The Select tool selects what is drawn round, not a rectangle.
    free: bool,
    /// The free-form selection, as long as [`Paint::sel`] is its rectangle ([`Paint::lasso`]).
    lasso: Option<Lasso>,
    /// The outline of a free-form selection being drawn, in pixels of the picture.
    drawing: Vec<(f32, f32)>,
    /// The arrow on the Select tool.
    chevron: Rect,
    drag: Drag,
    over: Over,
    focus: usize,
    font: usize,
    font_size: f32,
    bold: bool,
    /// DIPs a pixel of the screen is.
    dip: f32,
    /// Pixels of the screen a pixel of the picture is.
    zoom: f32,
    /// All of it is to be seen.
    fit: bool,
    pan: (f32, f32),
    area: Rect,
    pointer: Option<(f32, f32)>,
    space: bool,
    /// The new size while the sheet's edge is dragged.
    sheet: Option<(u32, u32)>,
    ask: Option<Then>,
    then: Option<Then>,
    busy: Option<&'static str>,
    note: Option<(String, bool)>,
    done: (Sender<Done>, Receiver<Done>),
    opening: Option<PathBuf>,
    /// The file is of a picture so large that only a smaller one is here.
    shrunk: bool,
    /// It was not saved the last time.
    recovered: bool,
    /// What was saved here last.
    written: Option<PathBuf>,
    /// Where what is not saved is kept, how often it was, what of it ([`Raster::changes`]),
    /// and whether it will be soon.
    dir: Option<PathBuf>,
    /// The pictures of late, as the menu lists them.
    recent: Vec<PathBuf>,
    draft: Option<Draft>,
    drafts: u64,
    drafted: Option<u64>,
    drafting: bool,
    chance: u32,
    /// The picture as small as it is seen: of which state, and how large.
    small: Option<((u64, u32, u32), Image)>,
    /// How far the ribbon is scrolled, where there is no room for all of it.
    ribbon: f32,
    sizer: Rect,
    zoomer: Rect,
    sv: Rect,
    hue: Rect,
    title: String,
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> PxRect {
    PxRect {
        left: l.floor() as i32,
        top: t.floor() as i32,
        right: r.ceil() as i32,
        bottom: b.ceil() as i32,
    }
}

fn join(a: Option<PxRect>, b: PxRect) -> PxRect {
    a.map_or(b, |a| PxRect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    })
}

/// A part of a picture's pixels.
fn part(p: &Pixels, r: PxRect) -> Vec<u8> {
    let row = p.width as usize * 4;
    let (l, w) = (r.left as usize * 4, r.width() as usize * 4);
    (r.top as usize..r.bottom as usize)
        .flat_map(|y| &p.data[y * row + l..y * row + l + w])
        .copied()
        .collect()
}

fn item(id: usize, glyph: char, label: &str) -> Entry {
    Entry::Item {
        id,
        glyph,
        label: label.into(),
        danger: false,
    }
}

/// A side of a picture, as it was typed.
fn side(f: &Field) -> Option<u32> {
    let v = f.text.trim().parse().ok();
    v.filter(|v| (1..=MAX_SIDE).contains(v))
}

/// How large it becomes, in pixels, by what was typed: pixels, or percent of `now`.
fn resized_to(w: &Field, h: &Field, percent: bool, now: (u32, u32)) -> Option<(u32, u32)> {
    if !percent {
        return side(w).zip(side(h));
    }
    let of = |f: &Field, full: u32| {
        let p: u32 = f.text.trim().parse().ok().filter(|p| *p >= 1)?;
        let v = (full as f64 * p as f64 / 100.0).round().max(1.0);
        (v <= MAX_SIDE as f64).then_some(v as u32)
    };
    of(w, now.0).zip(of(h, now.1))
}

/// The number in a size field when it changes from pixels to percent of `full`, or back.
fn rewritten(f: &Field, full: u32, to_percent: bool) -> Option<String> {
    let v: f64 = f.text.trim().parse::<u32>().ok()?.into();
    let full = f64::from(full.max(1));
    let v = if to_percent {
        v * 100.0 / full
    } else {
        v * full / 100.0
    };
    Some((v.round().max(1.0) as u64).to_string())
}

/// How much it is slanted, as it was typed.
fn degrees(f: &Field) -> Option<f32> {
    let t = f.text.trim().replace('−', "-").replace(',', ".");
    if t.is_empty() {
        return Some(0.0);
    }
    t.parse().ok().filter(|v: &f32| v.abs() <= 80.0)
}

fn is_writable(p: &Path) -> bool {
    let e = p.extension().unwrap_or_default().to_string_lossy();
    ["png", "jpg", "jpeg", "jpe", "jfif", "bmp", "dib"]
        .iter()
        .any(|w| e.eq_ignore_ascii_case(w))
}

/// What Paint can write, though not without a thought: a GIF has few colors, and what there
/// was may have moved, or had more pages.
fn is_other(p: &Path) -> bool {
    let e = p.extension().unwrap_or_default().to_string_lossy();
    ["gif", "tif", "tiff"]
        .iter()
        .any(|w| e.eq_ignore_ascii_case(w))
}

impl Paint {
    fn new(r: &Renderer, opening: Option<PathBuf>) -> crow_win32::Result<Self> {
        let mut img = r.raster(NEW.0, NEW.1)?;
        let all = img.area();
        img.draw(all, |c| c.clear(Color::rgba(255, 255, 255, 1.0)));
        Ok(Self {
            img,
            path: None,
            undo: Vec::new(),
            redo: Vec::new(),
            saved: Some(0),
            forgotten: 0,
            tool: Tool::Brush,
            last: Tool::Brush,
            shape: Shape::Rectangle,
            outline: true,
            filled: false,
            sizes: [1.0, 6.0, 8.0, 18.0, 24.0, 16.0, 3.0],
            colors: [Color::rgba(0, 0, 0, 1.0), Color::rgba(255, 255, 255, 1.0)],
            see_through: false,
            color_on: 0,
            stroke: None,
            float: None,
            sel: None,
            inverted: None,
            free: false,
            lasso: None,
            drawing: Vec::new(),
            chevron: Rect::default(),
            drag: Drag::None,
            over: Over::None,
            focus: 0,
            font: 0,
            font_size: 28.0,
            bold: false,
            dip: 1.0,
            zoom: 1.0,
            fit: false,
            pan: (0.0, 0.0),
            area: Rect::new(0.0, TITLE_H + RIBBON_H, 800.0, 500.0),
            pointer: None,
            space: false,
            sheet: None,
            ask: None,
            then: None,
            busy: None,
            note: None,
            done: channel(),
            opening,
            shrunk: false,
            recovered: false,
            written: None,
            dir: None,
            recent: Vec::new(),
            draft: None,
            drafts: 0,
            drafted: None,
            drafting: false,
            chance: 0x9E37_79B9,
            small: None,
            ribbon: 0.0,
            sizer: Rect::default(),
            zoomer: Rect::default(),
            sv: Rect::default(),
            hue: Rect::default(),
            title: String::new(),
        })
    }

    // --- Where things are ---

    /// DIPs a pixel of the picture is.
    fn scale(&self) -> f32 {
        self.zoom * self.dip
    }

    /// Where the picture's top left is, on a pixel of the screen.
    fn origin(&self) -> (f32, f32) {
        let (w, h) = self.img.size();
        let k = self.scale();
        let one = |size: u32, start: f32, room: f32, pan: f32| {
            let s = size as f32 * k;
            let v = if s <= room - 32.0 {
                start + (room - s) / 2.0
            } else {
                start + 16.0 - pan
            };
            (v / self.dip).round() * self.dip
        };
        (
            one(w, self.area.x, self.area.w, self.pan.0),
            one(h, self.area.y, self.area.h, self.pan.1),
        )
    }

    fn keep_pan(&mut self) {
        let (w, h) = self.img.size();
        let k = self.scale();
        let most = |size: u32, room: f32| (size as f32 * k + 32.0 - room).max(0.0);
        self.pan.0 = self.pan.0.clamp(0.0, most(w, self.area.w));
        self.pan.1 = self.pan.1.clamp(0.0, most(h, self.area.h));
    }

    fn to_picture(&self, x: f32, y: f32) -> (f32, f32) {
        let (ox, oy) = self.origin();
        let k = self.scale();
        ((x - ox) / k, (y - oy) / k)
    }

    fn to_window(&self, p: (f32, f32)) -> (f32, f32) {
        let (ox, oy) = self.origin();
        let k = self.scale();
        (ox + p.0 * k, oy + p.1 * k)
    }

    fn window_rect(&self, r: Rect) -> Rect {
        let (x, y) = self.to_window((r.x, r.y));
        let k = self.scale();
        Rect::new(x, y, r.w * k, r.h * k)
    }

    /// Zooms so that what is at a point of the window stays there.
    fn zoom_to(&mut self, zoom: f32, at: Option<(f32, f32)>) {
        let a = self.area;
        let (x, y) = at.unwrap_or((a.x + a.w / 2.0, a.y + a.h / 2.0));
        let (px, py) = self.to_picture(x, y);
        self.zoom = zoom.clamp(*ZOOMS.start(), *ZOOMS.end());
        self.fit = false;
        let k = self.scale();
        self.pan = (a.x + 16.0 - (x - px * k), a.y + 16.0 - (y - py * k));
        self.keep_pan();
    }

    fn zoom_step(&mut self, up: bool, at: Option<(f32, f32)>) {
        const STOPS: [f32; 15] = [
            0.125, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 16.0, 32.0,
        ];
        let z = self.zoom;
        let to = if up {
            STOPS.iter().find(|s| **s > z * 1.01)
        } else {
            STOPS.iter().rev().find(|s| **s < z * 0.99)
        };
        if let Some(to) = to {
            self.zoom_to(*to, at);
        }
    }

    /// All of it in the window, at most as large as it is.
    fn zoom_fit(&mut self) {
        let (w, h) = self.img.size();
        let room = (self.area.w - 32.0, self.area.h - 32.0);
        let z = (room.0 / (w as f32 * self.dip)).min(room.1 / (h as f32 * self.dip));
        self.zoom = z.min(1.0).clamp(*ZOOMS.start(), *ZOOMS.end());
        self.pan = (0.0, 0.0);
        self.fit = true;
    }

    fn size(&self) -> f32 {
        self.sizes[self.tool.size_slot()]
    }

    // --- Undo ---

    fn dirty(&self) -> bool {
        self.saved != Some(self.forgotten + self.undo.len()) || self.float.is_some()
    }

    fn push(&mut self, step: Step, joined: bool) {
        self.redo.clear();
        let now = self.forgotten + self.undo.len();
        if self.saved.is_some_and(|s| s > now) {
            self.saved = None;
        }
        self.undo.push(Undo { step, joined });
        let mut all: usize = self.undo.iter().map(Undo::bytes).sum();
        while all > MAX_UNDO && self.undo.len() > 1 {
            all -= self.undo.remove(0).bytes();
            self.forgotten += 1;
        }
    }

    /// Remembers what was in a part, from a copy made before it changed.
    fn push_patch(&mut self, r: PxRect, before: &Pixels, joined: bool) {
        let r = self.img.within(r);
        if r.width() > 0 && r.height() > 0 {
            self.push(Step::patch(r, part(before, r)), joined);
        }
    }

    /// Does a step; what takes it back again is returned.
    fn swap(&mut self, r: &Renderer, u: Undo) -> Undo {
        let step = match u.step {
            Step::Patch(at, data) => {
                let now = self.img.read(at).data;
                if let Some(data) = data.whole() {
                    self.img.write(at, &data);
                }
                Step::patch(at, now)
            }
            Step::Whole((width, height), data) => {
                let now = self.img.read(self.img.area());
                let p = data.whole().map(|data| Pixels {
                    width,
                    height,
                    data,
                });
                if let Some(i) = p.and_then(|p| r.raster_from(&p).ok()) {
                    self.img = i;
                    self.small = None;
                }
                Step::all(now)
            }
        };
        Undo {
            step,
            joined: u.joined,
        }
    }

    fn undo(&mut self, r: &Renderer) {
        if self.float.is_some() {
            return self.drop_float(r);
        }
        self.sel = None;
        while let Some(u) = self.undo.pop() {
            let more = u.joined;
            let back = self.swap(r, u);
            self.redo.push(back);
            if !more {
                break;
            }
        }
        self.keep_pan();
    }

    fn redo(&mut self, r: &Renderer) {
        if self.float.is_some() {
            return;
        }
        self.sel = None;
        while let Some(u) = self.redo.pop() {
            let back = self.swap(r, u);
            self.undo.push(back);
            if !self.redo.last().is_some_and(|n| n.joined) {
                break;
            }
        }
        self.keep_pan();
    }

    /// Puts another picture in place of this one.
    fn become_(&mut self, r: &Renderer, p: &Pixels) {
        let before = self.img.read(self.img.area());
        match r.raster_from(p) {
            Ok(i) => {
                self.img = i;
                self.small = None;
                self.push(Step::all(before), false);
            }
            Err(e) => self.note = Some((e.message(), true)),
        }
        self.sel = None;
        self.keep_pan();
    }

    // --- Floating ---

    /// Makes what floats part of the picture.
    fn settle(&mut self, r: &Renderer) {
        let Some(mut f) = self.float.take() else {
            return;
        };
        let box_ = f.rect();
        // A box nothing was typed into, or a shape of no size, leaves no trace.
        match &f.kind {
            What::Text(t) if t.text.trim().is_empty() => return,
            What::Shape(..) | What::Drawn(..) if box_.w < 1.0 && box_.h < 1.0 => return,
            _ => {}
        }
        f.close();
        let joined = matches!(f.kind, What::Pixels { cut: true, .. });
        let pad = match &f.kind {
            What::Shape(_, l) | What::Drawn(_, l) => l.width + 2.0,
            _ => 1.0,
        };
        let touched = rect(
            box_.x - pad,
            box_.y - pad,
            box_.right() + pad,
            box_.bottom() + pad,
        );
        // Pasted over the edge: the sheet grows.
        let (w, h) = self.img.size();
        let (right, bottom) = (box_.right().ceil() as u32, box_.bottom().ceil() as u32);
        let grows = matches!(f.kind, What::Pixels { cut: false, .. })
            && (right > w || bottom > h)
            && right.max(bottom) <= MAX_SIDE;
        if grows {
            let before = self.img.read(self.img.area());
            let p = pixels::sheet(&before, w.max(right), h.max(bottom), ink(self.colors[1]));
            if let Ok(i) = r.raster_from(&p) {
                self.img = i;
                self.small = None;
                self.push(Step::all(before), false);
            }
        }
        let before = self.img.read(self.img.area());
        if let What::Text(t) = &mut f.kind {
            render_text(
                r,
                t,
                box_,
                self.colors[0],
                self.font,
                self.font_size,
                self.bold,
            );
        }
        self.img.draw(touched, |c| match &f.kind {
            What::Pixels { raster, .. } => {
                let at = Rect::new(
                    box_.x.round(),
                    box_.y.round(),
                    box_.w.round().max(1.0),
                    box_.h.round().max(1.0),
                );
                let same = (at.w as u32, at.h as u32) == raster.size();
                c.raster(raster, at, same);
            }
            What::Shape(s, look) => shapes::draw(c, *s, f.a, f.b, *look, 1.0),
            What::Drawn(d, look) => d.draw(c, &f.points(), *look, 1.0),
            What::Text(t) => {
                if let Some(i) = &t.raster {
                    let (w, h) = i.size();
                    let at = Rect::new(box_.x.round(), box_.y.round(), w as f32, h as f32);
                    c.raster(i, at, true);
                }
            }
        });
        self.push_patch(touched, &before, joined || grows);
    }

    /// Takes back what floats, and where it came from is whole again.
    fn drop_float(&mut self, r: &Renderer) {
        if let Some(f) = self.float.take()
            && matches!(f.kind, What::Pixels { cut: true, .. })
            && let Some(u) = self.undo.pop()
        {
            self.swap(r, u);
        }
    }

    /// Cuts the selection out of the picture, to be moved about.
    fn lift(&mut self, r: &Renderer) {
        let Some(s) = self.sel.take() else { return };
        // Free-form: only what is inside, and around it nothing.
        let lasso = self.lasso.take().filter(|l| l.at == s);
        let s = self.img.within(s);
        let mut p = self.img.read(s);
        if let Some(l) = &lasso {
            l.outside_to(&mut p, [0; 4]);
        }
        let Ok(raster) = r.raster_from(&p) else {
            return;
        };
        match &lasso {
            Some(l) => {
                let px = ink(self.colors[1]);
                self.each_inside(l, |p| *p = px, true);
            }
            None => self.clear_part(s),
        }
        self.float = Some(Float {
            a: (s.left as f32, s.top as f32),
            b: (s.right as f32, s.bottom as f32),
            kind: What::Pixels {
                raster,
                cut: true,
                solid: None,
                outline: lasso.map(|l| l.unit()),
            },
        });
        self.look_through(r);
    }

    /// The free-form selection, while it is what is selected.
    fn lasso(&self) -> Option<&Lasso> {
        self.lasso
            .as_ref()
            .filter(|l| self.sel == Some(l.at) && self.float.is_none())
    }

    /// What floats was a free-form selection.
    fn free_float(&self) -> bool {
        matches!(
            &self.float,
            Some(Float {
                kind: What::Pixels {
                    outline: Some(_),
                    ..
                },
                ..
            })
        )
    }

    /// Changes the pixels inside a free-form selection, as one step that can be taken back
    /// (`always`: also when nothing changed, as lifting it needs).
    fn each_inside(&mut self, l: &Lasso, mut f: impl FnMut(&mut [u8; 4]), always: bool) {
        let s = l.at;
        let before = self.img.read(s);
        let w = s.width() as usize;
        self.img.rows(s, |y, row| {
            let inside = l.inside.get(y * w..(y + 1) * w).unwrap_or_default();
            for (p, i) in row.as_chunks_mut::<4>().0.iter_mut().zip(inside) {
                if *i {
                    f(p);
                }
            }
        });
        if always || self.img.read(s).data != before.data {
            self.push(Step::patch(s, before.data), false);
        }
    }

    /// Does something to the free-form selection, if there is one.
    fn with_lasso(&mut self, f: impl FnOnce(&mut Self, &Lasso)) -> bool {
        let l = self.lasso.take();
        let held = l
            .as_ref()
            .filter(|l| self.sel == Some(l.at) && self.float.is_none());
        let done = held.map(|l| f(self, l)).is_some();
        if self.lasso.is_none() {
            self.lasso = l;
        }
        done
    }

    /// What floats is see-through where it is of the second color, or all of it solid again.
    fn look_through(&mut self, r: &Renderer) {
        let Some(Float {
            kind: What::Pixels { raster, solid, .. },
            ..
        }) = &mut self.float
        else {
            return;
        };
        let mut p = match solid.take() {
            Some(p) => p,
            None if self.see_through => raster.read(raster.area()),
            None => return,
        };
        let before = self.see_through.then(|| p.data.clone());
        if self.see_through {
            pixels::replace(&mut p.data, ink(self.colors[1]), None);
        }
        let Ok(i) = r.raster_from(&p) else { return };
        *raster = i;
        *solid = before.map(|data| Pixels {
            width: p.width,
            height: p.height,
            data,
        });
    }

    /// The first color becomes the second one, or the second one nothing.
    fn replace(&mut self, r: &Renderer, with_nothing: bool) {
        if self.float.is_some() {
            self.settle(r);
        }
        let (a, b) = (ink(self.colors[0]), ink(self.colors[1]));
        if let Some(hole) = self.hole() {
            let to = (!with_nothing).then_some(b);
            let from = if with_nothing { b } else { a };
            return self.outside(hole, |p| pixels::replace(&mut p[..], from, to));
        }
        let free = |me: &mut Self, l: &Lasso| match with_nothing {
            true => me.each_inside(l, |p| pixels::replace(&mut p[..], b, None), false),
            false => me.each_inside(l, |p| pixels::replace(&mut p[..], a, Some(b)), false),
        };
        if self.with_lasso(free) {
            return;
        }
        let s = self.img.within(self.sel.unwrap_or(self.img.area()));
        let before = self.img.read(s);
        self.img.rows(s, |_, row| {
            if with_nothing {
                pixels::replace(row, b, None);
            } else {
                pixels::replace(row, a, Some(b));
            }
        });
        if self.img.read(s).data != before.data {
            self.push(Step::patch(s, before.data), false);
        }
    }

    /// Fills a part with the second color.
    fn clear_part(&mut self, s: PxRect) {
        let before = self.img.read(s);
        let px = ink(self.colors[1]);
        self.img.rows(s, |_, row| {
            for p in row.as_chunks_mut::<4>().0 {
                *p = px;
            }
        });
        self.push(Step::patch(self.img.within(s), before.data), false);
    }

    /// Puts pixels over the picture, where one is looking.
    fn paste(&mut self, r: &Renderer, p: &Pixels) {
        self.settle(r);
        self.sel = None;
        let Ok(raster) = r.raster_from(p) else { return };
        let (x, y) = self.to_picture(self.area.x + 16.0, self.area.y + 16.0);
        let (x, y) = (x.max(0.0).round(), y.max(0.0).round());
        self.float = Some(Float {
            a: (x, y),
            b: (x + p.width as f32, y + p.height as f32),
            kind: What::Pixels {
                raster,
                cut: false,
                solid: None,
                outline: None,
            },
        });
        self.look_through(r);
        self.tool = Tool::Select;
    }

    /// The pixels that are selected, or all of them.
    fn chosen(&self) -> Pixels {
        match (&self.float, self.sel) {
            (
                Some(Float {
                    kind: What::Pixels { raster, .. },
                    ..
                }),
                _,
            ) => raster.read(raster.area()),
            (_, Some(s)) => {
                let mut p = self.img.read(s);
                // Around a free-form selection, the second color.
                if let Some(l) = self.lasso() {
                    l.outside_to(&mut p, ink(self.colors[1]));
                }
                p
            }
            _ => self.img.read(self.img.area()),
        }
    }

    fn copy(&mut self, cx: &Cx<'_>) -> bool {
        let Some(win) = cx.win else { return false };
        let mut p = self.chosen();
        let second = ink(self.colors[1]);
        if let Some(h) = self.hole() {
            // All of it, with the second color where the hole is.
            p = self.img.read(self.img.area());
            match self.lasso() {
                Some(l) => l.inside_to(&mut p, second),
                None => pixels::fill_rect(&mut p, h, second),
            }
        } else if self.free_float() {
            // As Windows' Paint: the rectangle, with the second color around the shape.
            pixels::over(&mut p.data, second);
        }
        // A picture on the clipboard cannot be seen through.
        for q in p.data.as_chunks_mut::<4>().0 {
            let rest = 255 - q[3];
            for c in q.iter_mut().take(3) {
                *c = c.saturating_add(rest);
            }
            q[3] = 255;
        }
        let dib = crow_win32::capture::to_dib(&crow_win32::shell::Bgra {
            width: p.width,
            height: p.height,
            data: p.data,
        });
        match crow_win32::clipboard::set_dib(win, &dib) {
            Ok(()) => true,
            Err(e) => {
                self.say(cx, format!("Not copied: {}", e.message()), true);
                false
            }
        }
    }

    fn delete(&mut self, r: &Renderer) {
        if let Some(hole) = self.hole() {
            let px = ink(self.colors[1]);
            self.outside(hole, |p| *p = px);
            (self.sel, self.inverted) = (None, None);
        } else if let Some(f) = self.float.take() {
            drop(f); // where it was cut from stays empty
        } else if self.with_lasso(|me, l| {
            let px = ink(me.colors[1]);
            me.each_inside(l, |p| *p = px, false);
        }) {
            (self.sel, self.lasso) = (None, None);
        } else if let Some(s) = self.sel.take() {
            self.clear_part(self.img.within(s));
        }
        let _ = r;
    }

    fn turn(&mut self, r: &Renderer, t: Turn) {
        if let Some(Float {
            a,
            b,
            kind:
                What::Pixels {
                    raster,
                    solid,
                    outline,
                    ..
                },
        }) = &mut self.float
        {
            *solid = None;
            if let Some(o) = outline {
                *o = lasso::turned(o, t);
            }
            let p = pixels::turned(&raster.read(raster.area()), t);
            if let Ok(i) = r.raster_from(&p) {
                let (w, h) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
                let (x, y) = (a.0.min(b.0), a.1.min(b.1));
                let (w, h) = match t {
                    Turn::Left | Turn::Right => (h, w),
                    _ => (w, h),
                };
                (*a, *b) = ((x, y), (x + w, y + h));
                *raster = i;
            }
            return;
        }
        if self.sel.is_some() {
            self.lift(r);
            return self.turn(r, t);
        }
        self.settle(r);
        let p = pixels::turned(&self.img.read(self.img.area()), t);
        self.become_(r, &p);
    }

    fn crop(&mut self, r: &Renderer) {
        if matches!(
            &self.float,
            Some(Float {
                kind: What::Pixels { .. },
                ..
            })
        ) {
            let mut p = self.chosen();
            if self.free_float() {
                pixels::over(&mut p.data, ink(self.colors[1]));
            }
            self.settle(r);
            return self.become_(r, &p);
        }
        if self.sel.is_some() {
            // A free-form selection's rectangle, with the second color around it.
            let p = self.chosen();
            self.sel = None;
            if p.width > 0 && p.height > 0 {
                self.become_(r, &p);
            }
        }
    }

    /// Every color becomes its opposite.
    fn invert(&mut self) {
        let opposite = |p: &mut [u8; 4]| {
            for i in 0..3 {
                p[i] = p[3] - p[i];
            }
        };
        if let Some(hole) = self.hole() {
            return self.outside(hole, opposite);
        }
        if self.with_lasso(|me, l| me.each_inside(l, opposite, false)) {
            return;
        }
        let s = self.sel.unwrap_or(self.img.area());
        let s = self.img.within(s);
        let before = self.img.read(s);
        self.img.rows(s, |_, row| {
            for p in row.as_chunks_mut::<4>().0 {
                opposite(p);
            }
        });
        self.push(Step::patch(s, before.data), false);
    }

    /// Where a selection turned inside out has its hole ([`C_INVERT_SEL`]): what is selected
    /// is all of the picture but that.
    fn hole(&self) -> Option<PxRect> {
        self.inverted
            .filter(|h| self.sel == Some(*h) && self.float.is_none())
    }

    /// Turns the selection inside out, or back. What floats is put down first, and its place
    /// is the hole.
    fn invert_selection(&mut self, cx: &Cx<'_>) {
        if self.hole().is_some() {
            self.inverted = None;
            return;
        }
        if let Some(f) = &self.float {
            let b = f.rect();
            let outline = match &f.kind {
                What::Pixels {
                    outline: Some(o), ..
                } => Some(o.clone()),
                _ => None,
            };
            let at = self.img.within(rect(b.x, b.y, b.right(), b.bottom()));
            self.settle(cx.r);
            self.sel = (at.width() > 0 && at.height() > 0).then_some(at);
            // A free-form one where it was put down.
            self.lasso = outline.and_then(|o| Lasso::placed(&o, b, self.img.size()));
            if let Some(l) = &self.lasso {
                self.sel = Some(l.at);
            }
        }
        match self.sel {
            Some(s) => {
                self.inverted = Some(s);
                self.tool = Tool::Select;
            }
            None => self.say(cx, "Select a part first", false),
        }
    }

    /// Changes every pixel but those in `hole`, as one step that can be taken back.
    fn outside(&mut self, hole: PxRect, mut f: impl FnMut(&mut [u8; 4])) {
        let all = self.img.area();
        let before = self.img.read(all);
        // A free-form hole is its shape.
        let lasso = self.lasso.take();
        let shape = lasso.as_ref().filter(|l| l.at == hole);
        self.img.rows(all, |y, row| {
            let y = y as i32 + all.top;
            let inside = (hole.top..hole.bottom).contains(&y);
            for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = x as i32 + all.left;
                let held = inside
                    && (hole.left..hole.right).contains(&x)
                    && shape.is_none_or(|l| l.contains(x, y));
                if !held {
                    f(p);
                }
            }
        });
        self.lasso = lasso;
        if self.img.read(all).data != before.data {
            self.push(Step::patch(all, before.data), false);
        }
    }

    // --- Strokes ---

    fn begin(&mut self, cx: &Cx<'_>, p: (f32, f32), right: bool) {
        let erase = self.tool == Tool::Eraser;
        let color = self.colors[usize::from(right || erase)];
        self.stroke = Some(Stroke {
            tool: self.tool,
            color,
            size: self.size(),
            points: vec![p],
            before: self.img.read(self.img.area()),
            touched: None,
        });
        self.drag = Drag::Stroke;
        self.ink(None);
        if self.tool == Tool::Spray {
            cx.timer(T_SPRAY, 24);
        }
    }

    fn go_on(&mut self, p: (f32, f32), straight: bool) {
        let Some(s) = &mut self.stroke else { return };
        let mut p = p;
        if straight {
            // Along the nearest of eight directions, from where it began.
            let o = s.points[0];
            let (dx, dy) = (p.0 - o.0, p.1 - o.1);
            let step = std::f32::consts::FRAC_PI_4;
            let a = (dy.atan2(dx) / step).round() * step;
            let d = dx * a.cos() + dy * a.sin();
            p = (o.0 + d * a.cos(), o.1 + d * a.sin());
            let t = s.touched.take();
            if let Some(t) = t {
                let t = self.img.within(t);
                self.img.write(t, &part(&s.before, t));
            }
            s.points.truncate(1);
            s.touched = t;
            s.points.push(p);
            return self.ink(Some(0));
        }
        let last = s.points[s.points.len() - 1];
        if (p.0 - last.0).abs() + (p.1 - last.1).abs() < 0.4 {
            return;
        }
        s.points.push(p);
        self.ink(Some(s_len(&self.stroke) - 2));
    }

    /// Draws the stroke's points from one on (none: the first, as a dot).
    fn ink(&mut self, from: Option<usize>) {
        let Some(s) = &mut self.stroke else { return };
        let half = s.size / 2.0;
        let bounds = |v: &[(f32, f32)], by: f32| {
            let f = |g: fn(f32, f32) -> f32, i: fn(&(f32, f32)) -> f32, z: f32| {
                v.iter().map(i).fold(z, g)
            };
            rect(
                f(f32::min, |p| p.0, f32::MAX) - by,
                f(f32::min, |p| p.1, f32::MAX) - by,
                f(f32::max, |p| p.0, f32::MIN) + by,
                f(f32::max, |p| p.1, f32::MIN) + by,
            )
        };
        let i = from.unwrap_or(0);
        let dot = from.is_none();
        let n = s.points.len();
        let color = s.color;
        let size = s.size;
        let pen = Pen {
            width: size,
            round: true,
            ..Pen::default()
        };
        let touched = match s.tool {
            Tool::Pencil => {
                // Whole pixels, drawn through their middles.
                let m = |p: (f32, f32)| (p.0.floor() + 0.5, p.1.floor() + 0.5);
                let v: Vec<(f32, f32)> = s.points[i..].iter().map(|p| m(*p)).collect();
                let b = bounds(&v, half + 2.0);
                self.img.draw(b, |c| {
                    c.jagged(true);
                    if dot || size <= 1.0 {
                        let k = size.max(1.0);
                        let (x, y) = v[v.len() - 1];
                        let at = Rect::new(x - k / 2.0, y - k / 2.0, k, k);
                        if size <= 1.0 {
                            c.fill_rect(at, color);
                        } else {
                            c.fill_ellipse(x, y, k / 2.0, k / 2.0, color);
                        }
                    }
                    if !dot {
                        c.stroke(&v, color, pen);
                    }
                    c.jagged(false);
                });
                b
            }
            Tool::Eraser => {
                let m = |p: (f32, f32)| (p.0.round(), p.1.round());
                let v: Vec<(f32, f32)> = s.points[i..].iter().map(|p| m(*p)).collect();
                let b = bounds(&v, half + 2.0);
                let px = ink(color);
                let square = |p: (f32, f32)| rect(p.0 - half, p.1 - half, p.0 + half, p.1 + half);
                let mut squares = vec![square(v[0])];
                for w in v.windows(2) {
                    let d = (w[1].0 - w[0].0).abs().max((w[1].1 - w[0].1).abs());
                    let steps = (d / (half / 2.0).max(1.0)).ceil().max(1.0);
                    for k in 1..=steps as usize {
                        let t = k as f32 / steps;
                        squares.push(square((
                            w[0].0 + (w[1].0 - w[0].0) * t,
                            w[0].1 + (w[1].1 - w[0].1) * t,
                        )));
                    }
                }
                for q in squares {
                    self.img.rows(q, |_, row| {
                        for p in row.as_chunks_mut::<4>().0 {
                            *p = px;
                        }
                    });
                }
                b
            }
            Tool::Marker => {
                // Seen through, and not twice where it crosses itself: all of it, anew.
                let b = bounds(&s.points, half + 2.0);
                let all = join(s.touched, b);
                let at = self.img.within(all);
                self.img.write(at, &part(&s.before, at));
                let v = smooth(&s.points);
                self.img.draw(all, |c| {
                    let color = color.with_alpha(0.38);
                    if v.len() < 2 {
                        let (x, y) = v[0];
                        c.fill_ellipse(x, y, half, half, color);
                    } else {
                        c.stroke(&v, color, pen);
                    }
                });
                b
            }
            Tool::Pen => {
                // A broad nib held at a slant.
                let o = (half * 0.72, -half * 0.72);
                let v = &s.points[i..];
                let b = bounds(v, half + 3.0);
                self.img.draw(b, |c| {
                    let line = Pen {
                        width: (size * 0.18).max(1.0),
                        round: true,
                        ..Pen::default()
                    };
                    for w in v.windows(2) {
                        let (p, q) = (w[0], w[1]);
                        let quad = [
                            (p.0 - o.0, p.1 - o.1),
                            (p.0 + o.0, p.1 + o.1),
                            (q.0 + o.0, q.1 + o.1),
                            (q.0 - o.0, q.1 - o.1),
                        ];
                        c.fill_polygon(&quad, color);
                    }
                    for p in v {
                        let nib = [(p.0 - o.0, p.1 - o.1), (p.0 + o.0, p.1 + o.1)];
                        c.stroke(&nib, color, line);
                    }
                });
                b
            }
            Tool::Spray => {
                let (x, y) = s.points[n - 1];
                let radius = half.max(3.0);
                let b = bounds(&[(x, y)], radius + 2.0);
                let count = (radius * 1.2).clamp(8.0, 90.0) as usize;
                let chance = &mut self.chance;
                let mut next = || {
                    *chance ^= *chance << 13;
                    *chance ^= *chance >> 17;
                    *chance ^= *chance << 5;
                    (*chance >> 8) as f32 / 16_777_216.0
                };
                let dots: Vec<(f32, f32)> = (0..count)
                    .map(|_| {
                        let (a, d) = (next() * std::f32::consts::TAU, next().sqrt() * radius);
                        (x + a.cos() * d, y + a.sin() * d)
                    })
                    .collect();
                self.img.draw(b, |c| {
                    for (x, y) in dots {
                        let at = Rect::new(x.floor(), y.floor(), 1.0, 1.0);
                        c.fill_rect(at, color);
                    }
                });
                b
            }
            _ if dot => {
                let (x, y) = s.points[0];
                let b = bounds(&[(x, y)], half + 2.0);
                self.img
                    .draw(b, |c| c.fill_ellipse(x, y, half, half, color));
                b
            }
            _ => {
                // A curve from the middle of the last piece to the middle of this one.
                let a = s.points[n.saturating_sub(3)];
                let m = s.points[n - 2];
                let z = s.points[n - 1];
                let mid = |p: (f32, f32), q: (f32, f32)| ((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
                let start = if n < 3 { m } else { mid(a, m) };
                let mut v = vec![start];
                curve(&mut v, start, m, mid(m, z));
                v.push(z);
                let b = bounds(&v, half + 2.0);
                self.img.draw(b, |c| c.stroke(&v, color, pen));
                b
            }
        };
        s.touched = Some(join(s.touched, touched));
    }

    fn finish(&mut self, cx: &Cx<'_>) {
        cx.stop(T_SPRAY);
        if let Some(s) = self.stroke.take()
            && let Some(t) = s.touched
        {
            self.push_patch(t, &s.before, false);
        }
    }

    // --- Files ---

    fn say(&mut self, cx: &Cx<'_>, text: impl Into<String>, bad: bool) {
        self.note = Some((text.into(), bad));
        cx.timer(T_NOTE, if bad { 9000 } else { 3000 });
    }

    fn name(&self) -> String {
        match self.path.as_deref().and_then(Path::file_name) {
            Some(n) => n.to_string_lossy().into_owned(),
            None => "Untitled".into(),
        }
    }

    fn retitle(&mut self, cx: &Cx<'_>) {
        let mark = if self.dirty() { "• " } else { "" };
        let t = format!("{mark}{} - Paint", self.name());
        if t != self.title {
            cx.title(&t);
            self.title = t;
        }
        if !self.dirty() || self.blank() {
            self.forget();
        } else if !self.drafting && self.drafted != Some(self.img.changes()) {
            self.drafting = true;
            cx.timer(T_KEEP, KEEP_MS);
        }
    }

    // --- What is kept ---

    /// Keeps what is not saved, on a worker or (`now`) at once.
    fn keep_draft(&mut self, cx: &Cx<'_>, now: bool) {
        cx.stop(T_KEEP);
        self.drafting = false;
        if !self.dirty() || self.blank() {
            return;
        }
        let Some(d) = self.draft.clone() else { return };
        self.drafts += 1;
        self.drafted = Some(self.img.changes());
        let (n, p) = (self.drafts, self.img.read(self.img.area()));
        let keep = move |r: &Renderer| {
            d.keep_with(n, |to| {
                if let Err(e) = r.save_picture(to, &p) {
                    eprintln!("not kept: {e}");
                }
            });
        };
        if now {
            keep(cx.r);
        } else {
            cx.work(&self.done.0, move || {
                keep(&Renderer::new().ok()?);
                None
            });
        }
    }

    /// Nothing is unsaved any more.
    fn forget(&mut self) {
        if self.drafted.take().is_none() {
            return;
        }
        if let Some(d) = &self.draft {
            d.clear(self.drafts);
        }
        self.drafts += 1;
    }

    /// Does something that loses the picture, once it is saved or not wanted.
    fn first_save(&mut self, cx: &mut Cx<'_>, then: Then) {
        if self.dirty() {
            self.ask = Some(then);
        } else {
            self.do_then(cx, then);
        }
    }

    fn do_then(&mut self, cx: &mut Cx<'_>, then: Then) {
        match then {
            Then::Close => {
                self.saved = Some(self.forgotten + self.undo.len());
                self.float = None;
                cx.close();
            }
            Then::New => {
                if let Ok(mut i) = cx.r.raster(NEW.0, NEW.1) {
                    let all = i.area();
                    i.draw(all, |c| c.clear(Color::rgba(255, 255, 255, 1.0)));
                    self.fresh(i, None);
                }
            }
            Then::Open(p) => self.open(cx, p),
            Then::Choose => self.ask_open(cx),
        }
    }

    /// Another picture to work on.
    fn fresh(&mut self, img: Raster, path: Option<PathBuf>) {
        self.img = img;
        self.small = None;
        self.path = path;
        (self.shrunk, self.recovered, self.written) = (false, false, None);
        (self.undo, self.redo) = (Vec::new(), Vec::new());
        (self.saved, self.forgotten) = (Some(0), 0);
        (self.float, self.sel, self.stroke) = (None, None, None);
        self.zoom = 1.0;
        self.zoom_fit();
    }

    fn open(&mut self, cx: &mut Cx<'_>, path: PathBuf) {
        self.busy = Some("Opening…");
        cx.work(&self.done.0, move || {
            let r = Renderer::new()
                .and_then(|r| r.decode_photo(&path.to_string_lossy(), (MAX_SIDE, MAX_SIDE), 0))
                .map_err(|e| match e.code().0 as u32 {
                    // WINCODEC_ERR_COMPONENTNOTFOUND, _UNKNOWNIMAGEFORMAT, _BADIMAGE: words
                    // such as "The component cannot be found" say nothing to anyone.
                    0x8898_2F50 | 0x8898_2F07 | 0x8898_2F60 => {
                        "it is damaged, or of a kind Windows can't read".to_string()
                    }
                    _ => e.message(),
                });
            let shrunk = r.as_ref().is_ok_and(|p| p.full.0.max(p.full.1) > MAX_SIDE);
            Some(Done::Opened(path, r.map(|p| p.pixels), shrunk))
        });
        if cx.win.is_none() {
            self.ready(cx);
        }
    }

    /// The pictures opened and saved of late, the last one first; every window of Paint adds
    /// to them.
    fn of_late(&self) -> Vec<PathBuf> {
        let file = self.dir.as_ref().map(|d| d.join("recent"));
        let text = file.and_then(|f| std::fs::read_to_string(f).ok());
        let all = text.unwrap_or_default();
        all.lines().take(RECENT).map(PathBuf::from).collect()
    }

    fn remember(&self, p: &Path) {
        let Some(dir) = &self.dir else { return };
        let mut all = self.of_late();
        all.retain(|o| !o.as_os_str().eq_ignore_ascii_case(p));
        all.insert(0, p.to_path_buf());
        all.truncate(RECENT);
        let text: String = all.iter().map(|p| format!("{}\n", p.display())).collect();
        let kept = std::fs::create_dir_all(dir)
            .and_then(|()| crow_win32::saving::whole_with(&dir.join("recent"), text.as_bytes()));
        if let Err(e) = kept {
            eprintln!("recent pictures: {e}");
        }
    }

    fn ask_open(&self, cx: &Cx<'_>) {
        let owner = cx.win.map(|w| w.hwnd());
        let folder = self.folder();
        cx.work(&self.done.0, move || {
            let kinds = [
                (
                    "Pictures",
                    "*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.tif;*.tiff;*.heic;*.ico;*.dib",
                ),
                ("All files", "*.*"),
            ];
            let mut v = crow_win32::pick::open(owner, &kinds, folder.as_deref(), false);
            v.pop().map(Done::Chosen)
        });
    }

    fn folder(&self) -> Option<PathBuf> {
        match &self.path {
            Some(p) => p.parent().map(Path::to_path_buf),
            None => crow_win32::files::known_folder(crow_win32::files::Known::Pictures)
                .map(PathBuf::from),
        }
    }

    fn save(&mut self, cx: &mut Cx<'_>) {
        let fits = !self.shrunk;
        let ours = |p: &PathBuf| is_writable(p) || self.written.as_ref() == Some(p);
        match self.path.clone().filter(|p| fits && ours(p)) {
            Some(p) => self.save_to(cx, p),
            None => self.ask_where(cx),
        }
    }

    fn ask_where(&self, cx: &Cx<'_>) {
        let owner = cx.win.map(|w| w.hwnd());
        let folder = self.folder();
        let stem = self.path.as_deref().and_then(Path::file_stem);
        let name = match (stem, &self.path) {
            (Some(s), Some(p)) if is_writable(p) => {
                let e = p.extension().unwrap_or_default().to_string_lossy();
                format!("{}.{e}", s.to_string_lossy())
            }
            (Some(s), _) => format!("{}.png", s.to_string_lossy()),
            _ => "Untitled.png".into(),
        };
        cx.work(&self.done.0, move || {
            let kinds = [
                ("PNG", "*.png"),
                ("JPEG", "*.jpg;*.jpeg"),
                ("Bitmap", "*.bmp"),
                ("GIF (256 colors)", "*.gif"),
                ("TIFF", "*.tif;*.tiff"),
            ];
            let p = crow_win32::pick::save(owner, &kinds, folder.as_deref(), &name, "png");
            Some(Done::SaveTo(p))
        });
    }

    fn save_to(&mut self, cx: &mut Cx<'_>, path: PathBuf) {
        self.settle(cx.r);
        let p = self.img.read(self.img.area());
        let step = self.forgotten + self.undo.len();
        self.busy = Some("Saving…");
        let doing = crow_ui::doing::Doing::begin();
        cx.work(&self.done.0, move || {
            let _doing = doing;
            let r = Renderer::new()
                .and_then(|r| r.save_picture(&path, &p))
                .map_err(|e| e.message());
            Some(Done::Saved(path, step, r))
        });
        if cx.win.is_none() {
            self.ready(cx);
        }
    }

    fn ready(&mut self, cx: &mut Cx<'_>) {
        while let Ok(d) = self.done.1.try_recv() {
            match d {
                Done::Opened(path, r, shrunk) => {
                    self.busy = None;
                    match r.and_then(|p| cx.r.raster_from(&p).map_err(|e| e.message())) {
                        Ok(i) => {
                            self.remember(&path);
                            self.fresh(i, Some(path));
                            self.shrunk = shrunk;
                            if shrunk {
                                let text = format!(
                                    "The picture is larger than {MAX_SIDE} pixels: it was made smaller"
                                );
                                self.say(cx, text, true);
                            }
                        }
                        Err(e) => {
                            let n = path.file_name().unwrap_or_default().to_string_lossy();
                            self.say(cx, format!("Can't open {n}: {e}"), true);
                        }
                    }
                }
                Done::Chosen(p) => self.open(cx, p),
                Done::SaveTo(Some(p)) => {
                    if is_writable(&p) || is_other(&p) {
                        self.save_to(cx, p);
                    } else {
                        self.then = None;
                        self.say(cx, "Paint saves as PNG, JPEG, BMP, GIF or TIFF", true);
                    }
                }
                Done::SaveTo(None) => self.then = None,
                Done::Saved(path, step, r) => {
                    self.busy = None;
                    match r {
                        Ok(()) => {
                            self.remember(&path);
                            self.written = Some(path.clone());
                            self.path = Some(path);
                            self.saved = Some(step);
                            (self.shrunk, self.recovered) = (false, false);
                            self.say(cx, "Saved", false);
                            // Not when more was drawn meanwhile.
                            let done = !self.dirty();
                            if let Some(t) = self.then.take().filter(|_| done) {
                                self.do_then(cx, t);
                            }
                        }
                        Err(e) => {
                            self.then = None;
                            self.say(cx, format!("Not saved: {e}"), true);
                        }
                    }
                }
                Done::Note(t, bad) => self.say(cx, t, bad),
            }
        }
        self.retitle(cx);
    }

    // --- Commands ---

    fn command(&mut self, cx: &mut Cx<'_>, c: usize) {
        // What would act on the hole acts on all of the picture.
        let whole = matches!(c, C_CROP | C_RESIZE | C_ROTATE) || (C_TURN..C_TURN + 5).contains(&c);
        if whole && self.hole().is_some() {
            (self.sel, self.inverted) = (None, None);
        }
        match c {
            C_NEW => self.first_save(cx, Then::New),
            C_OPEN => self.first_save(cx, Then::Choose),
            C_SAVE => self.save(cx),
            C_SAVE_AS => self.ask_where(cx),
            C_WALLPAPER => {
                if let Some(p) = self.path.clone()
                    && !self.dirty()
                {
                    cx.work(&self.done.0, move || {
                        Some(match crow_win32::wallpaper::set_all(&p.to_string_lossy()) {
                            Ok(()) => Done::Note("Wallpaper set".into(), false),
                            Err(e) => Done::Note(format!("Can't set it: {}", e.message()), true),
                        })
                    });
                } else {
                    self.say(cx, "Save the picture first", true);
                }
            }
            C_PRINT => {
                self.settle(cx.r);
                let p = self.img.read(self.img.area());
                if let Err(e) = crow_ui::print::picture(cx.r, &p, &self.name()) {
                    self.say(cx, format!("Can't print: {}", e.message()), true);
                }
            }
            C_EXIT => cx.close(),
            C_UNDO => self.undo(cx.r),
            C_REDO => self.redo(cx.r),
            C_COPY => {
                self.copy(cx);
            }
            C_CUT => {
                if self.copy(cx) {
                    self.delete(cx.r);
                }
            }
            C_PASTE => self.paste_clipboard(cx),
            C_DELETE => self.delete(cx.r),
            C_ALL => {
                self.settle(cx.r);
                self.tool = Tool::Select;
                self.sel = Some(self.img.area());
                (self.inverted, self.lasso) = (None, None);
            }
            C_CROP => {
                if self.sel.is_none() && self.float.is_none() {
                    self.tool = Tool::Select;
                    self.say(cx, "Select what to keep first", false);
                }
                self.crop(cx.r);
                if self.fit {
                    self.zoom_fit();
                }
            }
            C_RESIZE => {
                // What is selected, or else all of it.
                self.lift(cx.r);
                if !self.floats() {
                    self.settle(cx.r);
                }
                let (w, h) = self.resized();
                self.over = Over::Resize {
                    w: Field::with(&w.to_string()),
                    h: Field::with(&h.to_string()),
                    slant: [Field::with("0"), Field::with("0")],
                    keep: true,
                    smooth: true,
                    percent: false,
                };
                self.focus = 0;
            }
            C_ROTATE => self.turn(cx.r, Turn::Right),
            C_INVERT => self.invert(),
            C_INVERT_SEL => self.invert_selection(cx),
            C_RECT_SEL | C_FREE_SEL => {
                self.set_tool(cx.r, Tool::Select);
                self.free = c == C_FREE_SEL;
            }
            C_REPLACE => self.replace(cx.r, false),
            C_NOTHING => self.replace(cx.r, true),
            C_SEE => {
                self.see_through = !self.see_through;
                self.look_through(cx.r);
            }
            c if (C_TURN..C_TURN + 5).contains(&c) => {
                let t = [
                    Turn::Right,
                    Turn::Left,
                    Turn::Half,
                    Turn::Mirror,
                    Turn::Flip,
                ][c - C_TURN];
                self.turn(cx.r, t);
                if self.fit {
                    self.zoom_fit();
                }
            }
            c if (C_RECENT..C_RECENT + RECENT).contains(&c) => {
                if let Some(p) = self.recent.get(c - C_RECENT).cloned() {
                    self.first_save(cx, Then::Open(p));
                }
            }
            c if (C_FONT..C_FONT + FONTS.len()).contains(&c) => {
                self.font = c - C_FONT;
                self.new_text(cx.r);
            }
            _ => {}
        }
        self.retitle(cx);
    }

    fn paste_clipboard(&mut self, cx: &mut Cx<'_>) {
        let Some(win) = cx.win else { return };
        if let Some((files, _)) = crow_win32::clipboard::get_files(win)
            && let Some(f) = files.first()
        {
            match cx
                .r
                .decode_photo(&f.to_string_lossy(), (MAX_SIDE, MAX_SIDE), 0)
            {
                Ok(p) => self.paste(cx.r, &p.pixels),
                Err(_) => self.say(cx, "What was copied is not a picture", true),
            }
            return;
        }
        let text = || crow_win32::clipboard::get_text(win).filter(|t| !t.trim().is_empty());
        if self.text_box().is_some()
            && let Some(t) = text()
        {
            return self.type_text(cx, &t.replace("\r\n", "\n").replace('\r', "\n"));
        }
        // A table is on the clipboard as a text and as a picture: here it is the picture. No
        // larger than a picture here can be; one that only says it is huge is refused.
        let picture = |d: Vec<u8>| cx.r.decode_dib_within(&d, MAX_SIDE);
        match crow_win32::clipboard::get_dib(win).map(picture) {
            Some(Ok(p)) => self.paste(cx.r, &p),
            Some(Err(e)) => self.say(cx, format!("Can't paste it: {}", e.message()), true),
            None if text().is_some() => {
                self.say(cx, "To paste a text, begin one with the text tool", false);
            }
            None => self.say(cx, "There is no picture on the clipboard", false),
        }
    }

    fn set_tool(&mut self, r: &Renderer, t: Tool) {
        self.settle(r);
        (self.sel, self.lasso) = (None, None);
        if t == Tool::Pick && self.tool != Tool::Pick {
            self.last = self.tool;
        }
        self.tool = t;
    }

    fn set_color(&mut self, r: &Renderer, i: usize, c: Color) {
        self.colors[i] = c;
        if let Over::Colors(h, s, v, f) = &mut self.over {
            (*h, *s, *v) = pixels::to_hsv(c);
            f.set(&pixels::hex(c));
        }
        self.relook();
        self.new_text(r);
    }

    /// The shape that floats looks as is chosen now.
    fn relook(&mut self) {
        let look = self.look(false);
        if let Some(Float {
            kind: What::Shape(_, l) | What::Drawn(_, l),
            ..
        }) = &mut self.float
        {
            *l = look;
        }
    }

    fn look(&self, right: bool) -> Look {
        let (a, b) = if right { (1, 0) } else { (0, 1) };
        Look {
            outline: (self.outline || !self.filled).then_some(self.colors[a]),
            fill: self
                .filled
                .then_some(self.colors[if self.outline { b } else { a }]),
            width: self.sizes[6],
        }
    }

    // --- Text ---

    /// Draws the text box's text again, and makes the box as tall as it.
    fn new_text(&mut self, r: &Renderer) {
        let (color, font, size, bold) = (self.colors[0], self.font, self.font_size, self.bold);
        if let Some(f) = &mut self.float {
            let at = f.rect();
            if let What::Text(t) = &mut f.kind {
                let h = render_text(r, t, at, color, font, size, bold);
                (f.a, f.b) = ((at.x, at.y), (at.right(), at.y + h));
            }
        }
    }

    fn text_box(&mut self) -> Option<&mut TextBox> {
        match &mut self.float {
            Some(Float {
                kind: What::Text(t),
                ..
            }) => Some(t),
            _ => None,
        }
    }

    /// A key in the text box; whether it was wanted.
    fn text_key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        let width = self.float.as_ref().map_or(0.0, |f| f.rect().w);
        let (ctrl, shift) = (cx.mods.ctrl, cx.mods.shift);
        let Some(t) = self.text_box() else {
            return false;
        };
        let (a, b) = t.selection();
        match vk {
            k if k == VK_LEFT.0 && ctrl => t.go(word_before(&t.text, t.caret), shift),
            k if k == VK_RIGHT.0 && ctrl => t.go(word_after(&t.text, t.caret), shift),
            k if k == VK_LEFT.0 && a != b && !shift => t.go(a, false),
            k if k == VK_RIGHT.0 && a != b && !shift => t.go(b, false),
            k if k == VK_LEFT.0 => t.go(t.before(), shift),
            k if k == VK_RIGHT.0 => t.go(t.after(), shift),
            k if k == VK_HOME.0 && ctrl => t.go(0, shift),
            k if k == VK_END.0 && ctrl => t.go(t.text.len(), shift),
            k if k == VK_UP.0 || k == VK_DOWN.0 || k == VK_HOME.0 || k == VK_END.0 => {
                let Some(style) = &t.style else { return true };
                let Ok(l) = cx.r.layout(&utf16(&t.text), style, Some(width)) else {
                    return true;
                };
                let c = l.caret(to_unit(&t.text, t.caret));
                let (x, y) = match k {
                    k if k == VK_UP.0 => (c.x, c.y - c.h / 2.0),
                    k if k == VK_DOWN.0 => (c.x, c.y + c.h * 1.5),
                    k if k == VK_HOME.0 => (-1.0, c.y + c.h / 2.0),
                    _ => (1.0e6, c.y + c.h / 2.0),
                };
                if y >= 0.0 {
                    t.go(to_byte(&t.text, l.at(x, y)), shift);
                }
            }
            k if k == VK_BACK.0 || k == VK_DELETE.0 => {
                if a == b {
                    t.anchor = match (k == VK_BACK.0, ctrl) {
                        (true, true) => word_before(&t.text, t.caret),
                        (true, false) => t.before(),
                        (false, true) => word_after(&t.text, t.caret),
                        (false, false) => t.after(),
                    };
                }
                t.insert("");
            }
            k if k == VK_RETURN.0 && !ctrl => t.insert("\n"),
            0x41 if ctrl => (t.anchor, t.caret) = (0, t.text.len()),
            0x43 | 0x58 if ctrl => {
                if a != b && cx.copy(&t.text[a..b]) && vk == 0x58 {
                    t.insert("");
                }
            }
            0x5A if ctrl && !shift => {
                if !t.undo() {
                    return false;
                }
            }
            0x42 if ctrl => self.bold = !self.bold,
            _ => return false,
        }
        self.new_text(cx.r);
        true
    }

    /// Puts a text into the text box.
    fn type_text(&mut self, cx: &Cx<'_>, s: &str) {
        if let Some(t) = self.text_box() {
            t.insert(s);
            self.new_text(cx.r);
        }
    }

    /// What floats stays where it is as a part of the picture, and another of it floats.
    fn stamp(&mut self, r: &Renderer) {
        let Some(Float {
            a,
            b,
            kind: What::Pixels {
                raster, outline, ..
            },
        }) = &self.float
        else {
            return;
        };
        let (a, b, outline) = (*a, *b, outline.clone());
        let Ok(raster) = r.raster_from(&raster.read(raster.area())) else {
            return;
        };
        self.settle(r);
        self.float = Some(Float {
            a,
            b,
            kind: What::Pixels {
                raster,
                cut: false,
                solid: None,
                outline,
            },
        });
    }

    // --- Mouse ---

    fn press(&mut self, cx: &mut Cx<'_>, x: f32, y: f32, button: Button, clicks: u32) {
        let right = button == Button::Right;
        if button == Button::Middle || self.space {
            self.drag = Drag::Pan((x, y), self.pan);
            return;
        }
        let p = self.to_picture(x, y);
        if self.float.as_ref().is_some_and(Float::unfinished) {
            return self.draw_on(p, right || clicks == 2);
        }
        if let Some(f) = &self.float {
            let at = self.window_rect(f.rect());
            let inside = at.inset(-5.0, -5.0).contains(x, y);
            if inside && !right {
                if matches!(f.kind, What::Text(_)) && at.inset(5.0, 5.0).contains(x, y) {
                    self.drag = Drag::Caret;
                    self.place_caret(cx, x, y, cx.mods.shift);
                    if clicks == 2
                        && let Some(t) = self.text_box()
                    {
                        t.caret = word_after(&t.text, t.caret);
                        t.anchor = word_before(&t.text, t.caret);
                    }
                    return;
                }
                if cx.mods.ctrl {
                    self.stamp(cx.r);
                }
                let Some(f) = &self.float else { return };
                self.drag = Drag::Move {
                    from: p,
                    a: f.a,
                    b: f.b,
                };
                return;
            }
            let text = matches!(f.kind, What::Text(_));
            self.settle(cx.r);
            self.retitle(cx);
            // The click that ends a text box does not begin another.
            if text && self.tool == Tool::Text {
                return;
            }
        }
        match self.tool {
            Tool::Select => {
                if right {
                    return self.context_menu(cx, x, y);
                }
                // Inside out, a press begins a new one.
                let inside = self.hole().is_none()
                    && self.sel.is_some_and(|s| {
                        let (px, py) = (p.0 as i32, p.1 as i32);
                        (s.left..s.right).contains(&px) && (s.top..s.bottom).contains(&py)
                    });
                if inside && clicks == 1 {
                    let s = self.sel;
                    self.lift(cx.r);
                    if cx.mods.ctrl && s.is_some() {
                        self.stamp(cx.r);
                    }
                    if let Some(f) = &self.float {
                        self.drag = Drag::Move {
                            from: p,
                            a: f.a,
                            b: f.b,
                        };
                    }
                } else if self.free {
                    self.sel = None;
                    self.drawing = vec![self.on_sheet(p)];
                    self.drag = Drag::Lasso;
                } else {
                    self.sel = None;
                    self.drag = Drag::Select(p);
                }
            }
            Tool::Fill => {
                let mut px = self.img.read(self.img.area());
                let with = ink(self.colors[usize::from(right)]);
                if let Some(r) = pixels::fill(&mut px, p.0.floor() as i32, p.1.floor() as i32, with)
                {
                    let before = self.img.read(r);
                    self.img.write(r, &part(&px, r));
                    self.push(Step::patch(r, before.data), false);
                }
            }
            Tool::Pick => {
                let at = rect(
                    p.0.floor(),
                    p.1.floor(),
                    p.0.floor() + 1.0,
                    p.1.floor() + 1.0,
                );
                let px = self.img.read(at);
                if let Some(c) = pixels::at(&px, 0, 0) {
                    let c = pixels::color(c);
                    if c.a > 0.0 {
                        self.set_color(cx.r, usize::from(right), Color { a: 1.0, ..c });
                    }
                    self.tool = self.last;
                }
            }
            Tool::Text => {
                self.float = Some(Float {
                    a: p,
                    b: (p.0 + 1.0, p.1 + 1.0),
                    kind: What::Text(TextBox::default()),
                });
                self.drag = Drag::Grip((1, 1));
            }
            Tool::Shape => {
                self.float = Some(Float {
                    a: p,
                    b: p,
                    kind: match self.shape {
                        s @ (Shape::Curve | Shape::Polygon) => {
                            What::Drawn(Drawn::new(s == Shape::Polygon), self.look(right))
                        }
                        s => What::Shape(s, self.look(right)),
                    },
                });
                self.drag = Drag::Make(self.shape);
            }
            _ => self.begin(cx, p, right),
        }
    }

    /// The next point of a curve or polygon, or (`ends`) no more of them.
    fn draw_on(&mut self, p: (f32, f32), ends: bool) {
        let k = self.scale();
        let Some(f) = &mut self.float else { return };
        let mut points = f.points();
        let polygon = matches!(&f.kind, What::Drawn(d, _) if d.polygon);
        // On its first corner it is closed.
        if ends || polygon && points.len() > 2 && near(points[0], p, 8.0 / k) {
            return f.close();
        }
        points.push(p);
        f.set_points(&points);
        self.drag = Drag::Bend;
    }

    /// The last point was let go.
    fn drawn_on(&mut self) {
        let k = self.scale();
        let Some(f) = &mut self.float else { return };
        let mut points = f.points();
        match &f.kind {
            What::Drawn(d, _) if d.polygon => {
                if points.len() > 3 && near(points[0], points[points.len() - 1], 8.0 / k) {
                    points.pop();
                    f.set_points(&points);
                    f.close();
                }
            }
            // It is bent twice.
            _ if points.len() >= 4 => f.close(),
            _ => {}
        }
    }

    /// A point of the picture, or the nearest on its edge: a free-form selection's outline goes
    /// along the edges where the mouse went past them.
    fn on_sheet(&self, p: (f32, f32)) -> (f32, f32) {
        let (w, h) = self.img.size();
        (p.0.clamp(0.0, w as f32), p.1.clamp(0.0, h as f32))
    }

    /// The outline of a free-form selection was let go: what it holds is selected. A click,
    /// or an outline that holds no pixel, selects nothing.
    fn lassoed(&mut self) {
        let points = std::mem::take(&mut self.drawing);
        let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for p in &points {
            (lo, hi) = (
                (lo.0.min(p.0), lo.1.min(p.1)),
                (hi.0.max(p.0), hi.1.max(p.1)),
            );
        }
        let span = (hi.0 - lo.0).max(hi.1 - lo.1) * self.scale();
        let l = (span > 3.0)
            .then(|| Lasso::new(&points, self.img.size()))
            .flatten();
        self.sel = l.as_ref().map(|l| l.at);
        (self.lasso, self.inverted) = (l, None);
    }

    fn place_caret(&mut self, cx: &Cx<'_>, x: f32, y: f32, select: bool) {
        let p = self.to_picture(x, y);
        let Some(f) = &mut self.float else { return };
        let at = f.rect();
        if let What::Text(t) = &mut f.kind
            && let Some(style) = &t.style
            && let Ok(l) = cx.r.layout(&utf16(&t.text), style, Some(at.w))
        {
            t.go(to_byte(&t.text, l.at(p.0 - at.x, p.1 - at.y)), select);
        }
    }

    fn moved(&mut self, cx: &mut Cx<'_>, x: f32, y: f32) -> bool {
        let p = self.to_picture(x, y);
        let was = self.pointer;
        self.pointer = self.area.contains(x, y).then_some((x, y));
        let shift = cx.mods.shift;
        match self.drag {
            Drag::None => return self.pointer.is_some() || was.is_some(),
            Drag::Stroke => self.go_on(p, shift && self.tool != Tool::Spray),
            Drag::Make(s) => {
                if let Some(f) = &mut self.float {
                    f.b = p;
                    if shift {
                        let (dx, dy) = (p.0 - f.a.0, p.1 - f.a.1);
                        if matches!(s, Shape::Line | Shape::Curve | Shape::Polygon) {
                            let step = std::f32::consts::FRAC_PI_4;
                            let a = (dy.atan2(dx) / step).round() * step;
                            let d = dx * a.cos() + dy * a.sin();
                            f.b = (f.a.0 + d * a.cos(), f.a.1 + d * a.sin());
                        } else {
                            let d = dx.abs().max(dy.abs());
                            f.b = (f.a.0 + d * dx.signum(), f.a.1 + d * dy.signum());
                        }
                    }
                }
            }
            Drag::Bend => {
                if let Some(f) = &mut self.float {
                    let mut points = f.points();
                    if let Some(last) = points.last_mut() {
                        *last = p;
                    }
                    f.set_points(&points);
                }
            }
            Drag::Select(from) => {
                let mut to = p;
                if shift {
                    let (dx, dy) = (p.0 - from.0, p.1 - from.1);
                    let d = dx.abs().max(dy.abs());
                    to = (from.0 + d * dx.signum(), from.1 + d * dy.signum());
                }
                let s = rect(
                    from.0.min(to.0),
                    from.1.min(to.1),
                    from.0.max(to.0),
                    from.1.max(to.1),
                );
                let s = self.img.within(s);
                let some = s.width() > 0
                    && s.height() > 0
                    && (p.0 - from.0).abs().max((p.1 - from.1).abs()) * self.scale() > 3.0;
                self.sel = some.then_some(s);
                (self.inverted, self.lasso) = (None, None);
            }
            Drag::Lasso => {
                // A point for each pixel of the screen it went; nothing else until it is let go.
                let (p, k) = (self.on_sheet(p), self.scale());
                let far = |l: &(f32, f32)| (p.0 - l.0).abs().max((p.1 - l.1).abs()) * k >= 1.0;
                if self.drawing.last().is_none_or(far) {
                    self.drawing.push(p);
                }
            }
            Drag::Move { from, a, b } => {
                if let Some(f) = &mut self.float {
                    let mut d = (p.0 - from.0, p.1 - from.1);
                    if !matches!(f.kind, What::Shape(..) | What::Drawn(..)) {
                        d = (d.0.round(), d.1.round());
                    }
                    f.a = (a.0 + d.0, a.1 + d.1);
                    f.b = (b.0 + d.0, b.1 + d.1);
                }
            }
            Drag::Grip((gx, gy)) => {
                if let Some(f) = &mut self.float {
                    let whole = !matches!(f.kind, What::Shape(..) | What::Drawn(..));
                    let mut p = if whole { (p.0.round(), p.1.round()) } else { p };
                    // A picture keeps its proportions with Shift.
                    if shift
                        && gx < 2
                        && gy < 2
                        && let What::Pixels { raster, .. } = &f.kind
                    {
                        let (w, h) = raster.size();
                        let fixed = (
                            if gx == 0 { f.b.0 } else { f.a.0 },
                            if gy == 0 { f.b.1 } else { f.a.1 },
                        );
                        let (dx, dy) = (p.0 - fixed.0, p.1 - fixed.1);
                        let k = (dx.abs() / w as f32).max(dy.abs() / h as f32);
                        p = (
                            fixed.0 + (k * w as f32 * dx.signum()).round(),
                            fixed.1 + (k * h as f32 * dy.signum()).round(),
                        );
                    }
                    match gx {
                        0 => f.a.0 = p.0,
                        1 => f.b.0 = p.0,
                        _ => {}
                    }
                    match gy {
                        0 => f.a.1 = p.1,
                        1 => f.b.1 = p.1,
                        _ => {}
                    }
                    if matches!(f.kind, What::Text(_)) {
                        let at = f.rect();
                        (f.a, f.b) = ((at.x, at.y), (at.x + at.w.max(24.0), at.bottom()));
                        self.new_text(cx.r);
                    }
                }
            }
            Drag::Pan(from, pan) => {
                self.pan = (pan.0 - (x - from.0), pan.1 - (y - from.1));
                self.keep_pan();
            }
            Drag::Sheet(across, down) => {
                let (w, h) = self.img.size();
                let one = |v: f32| (v.round().max(1.0) as u32).min(MAX_SIDE);
                self.sheet = Some((
                    if across { one(p.0) } else { w },
                    if down { one(p.1) } else { h },
                ));
            }
            Drag::Sizer => {
                let t = ((x - self.sizer.x) / self.sizer.w).clamp(0.0, 1.0);
                // Fine at the small end.
                let v = (1.0 + t * t * 99.0).round();
                self.sizes[self.tool.size_slot()] = v;
                self.relook();
            }
            Drag::Zoom => {
                let t = ((x - self.zoomer.x) / self.zoomer.w).clamp(0.0, 1.0);
                let z = 2.0f32.powf(t * 8.0 - 3.0); // 12.5 % to 3200 %
                let z = if (z - 1.0).abs() < 0.07 { 1.0 } else { z };
                self.zoom_to(z, None);
            }
            Drag::Sv | Drag::Hue => self.mix(x, y, cx.r),
            Drag::Field => {
                let f = match (&mut self.over, self.focus) {
                    (Over::Colors(.., f), _) => f,
                    (o, i) => match o.resize_field(i) {
                        Some(f) => f,
                        None => return false,
                    },
                };
                return f.moved(x, cx);
            }
            Drag::Caret => self.place_caret(cx, x, y, true),
        }
        true
    }

    fn release(&mut self, cx: &mut Cx<'_>) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Stroke => self.finish(cx),
            Drag::Grip(_) => {
                // A text box that was only clicked, not dragged out.
                if let Some(f) = &mut self.float {
                    let at = f.rect();
                    if matches!(&f.kind, What::Text(t) if t.style.is_none() || at.w < 40.0) {
                        f.b.0 = f.a.0 + at.w.max(260.0);
                    }
                    self.new_text(cx.r);
                }
            }
            Drag::Bend => self.drawn_on(),
            Drag::Lasso => self.lassoed(),
            Drag::Make(_) => {
                if let Some(f) = &self.float {
                    let at = f.rect();
                    if at.w < 1.5 && at.h < 1.5 {
                        self.float = None;
                    }
                }
            }
            Drag::Sheet(..) => {
                if let Some((w, h)) = self.sheet.take()
                    && (w, h) != self.img.size()
                {
                    self.settle(cx.r);
                    let p = self.img.read(self.img.area());
                    let p = pixels::sheet(&p, w, h, ink(self.colors[1]));
                    self.become_(cx.r, &p);
                }
            }
            Drag::Field => {
                if let Over::Colors(.., f) = &mut self.over {
                    f.release();
                }
                for i in 0..4 {
                    if let Some(f) = self.over.resize_field(i) {
                        f.release();
                    }
                }
            }
            _ => {}
        }
        self.retitle(cx);
    }

    fn context_menu(&mut self, cx: &mut Cx<'_>, x: f32, y: f32) {
        let some = self.sel.is_some()
            || matches!(
                &self.float,
                Some(Float {
                    kind: What::Pixels { .. },
                    ..
                })
            );
        let inverted = self.hole().is_some();
        let maybe = |id, glyph, label: &str, enabled| Entry::Rich {
            id,
            glyph,
            picture: None,
            label: label.into(),
            checked: false,
            enabled,
        };
        cx.menu(
            vec![
                maybe(C_CUT, '\u{E8C6}', "Cut\tCtrl+X", some),
                item(C_COPY, '\u{E8C8}', "Copy\tCtrl+C"),
                item(C_PASTE, '\u{E77F}', "Paste\tCtrl+V"),
                maybe(C_DELETE, '\u{E74D}', "Delete\tDel", some),
                Entry::Separator,
                item(C_ALL, '\u{E8B3}', "Select all\tCtrl+A"),
                Entry::Rich {
                    id: C_INVERT_SEL,
                    glyph: '\u{E8B2}',
                    picture: None,
                    label: "Invert selection".into(),
                    checked: inverted,
                    enabled: some || inverted,
                },
                maybe(C_CROP, '\u{E7A8}', "Crop to this", some && !inverted),
                item(C_RESIZE, '\u{E744}', "Resize and slant"),
                item(C_INVERT, '\u{E7A1}', "Invert colors"),
                Entry::Rich {
                    id: C_SEE,
                    glyph: ' ',
                    picture: None,
                    label: "See-through where it is of the second color".into(),
                    checked: self.see_through,
                    enabled: true,
                },
                item(
                    C_REPLACE,
                    '\u{E8AB}',
                    "Replace the first color by the second",
                ),
                item(C_NOTHING, '\u{E75C}', "Make the second color see-through"),
            ],
            (x, y),
        );
    }

    /// The color under the mouse in the color card.
    fn mix(&mut self, x: f32, y: f32, r: &Renderer) {
        let (sv, hue, drag) = (self.sv, self.hue, self.drag);
        let Over::Colors(h, s, v, f) = &mut self.over else {
            return;
        };
        if drag == Drag::Hue {
            *h = ((x - hue.x) / hue.w).clamp(0.0, 0.999) * 360.0;
        } else {
            *s = ((x - sv.x) / sv.w).clamp(0.0, 1.0);
            *v = 1.0 - ((y - sv.y) / sv.h).clamp(0.0, 1.0);
        }
        let c = pixels::from_hsv(*h, *s, *v);
        f.set(&pixels::hex(c));
        self.colors[self.color_on] = c;
        self.relook();
        self.new_text(r);
    }

    /// Something that was cut out or pasted floats.
    fn floats(&self) -> bool {
        matches!(
            &self.float,
            Some(Float {
                kind: What::Pixels { .. },
                ..
            })
        )
    }

    /// The size of what the resize card is about.
    fn resized(&self) -> (u32, u32) {
        match &self.float {
            Some(f) => {
                let r = f.rect();
                ((r.w.round() as u32).max(1), (r.h.round() as u32).max(1))
            }
            None => self.img.size(),
        }
    }

    fn do_resize(&mut self, r: &Renderer) {
        let now = self.resized();
        let Over::Resize {
            w,
            h,
            smooth,
            slant,
            percent,
            ..
        } = &self.over
        else {
            return;
        };
        let Some((w, h)) = resized_to(w, h, *percent, now) else {
            return;
        };
        let [Some(across), Some(down)] = [degrees(&slant[0]), degrees(&slant[1])] else {
            return;
        };
        // How large it gets by slanting.
        let wide = pixels::slanted_width(w, h, across);
        let high = pixels::slanted_width(h, wide, down);
        if wide > MAX_SIDE || high > MAX_SIDE {
            self.note = Some(("That would be too large".into(), true));
            return;
        }
        let smooth = *smooth;
        self.over = Over::None;
        if (w, h) == now && across == 0.0 && down == 0.0 {
            return;
        }
        let floats = self.floats();
        let p = self.chosen();
        let corners = if floats { [0; 4] } else { ink(self.colors[1]) };
        let done = r.resized(&p, w, h, smooth).map(|mut p| {
            if across != 0.0 {
                p = pixels::slanted(&p, across, corners);
            }
            if down != 0.0 {
                p = pixels::slanted_down(&p, down, corners);
            }
            p
        });
        match done {
            Ok(p) if floats => {
                if let (
                    Some(Float {
                        a,
                        b,
                        kind:
                            What::Pixels {
                                raster,
                                solid,
                                outline,
                                ..
                            },
                    }),
                    Ok(i),
                ) = (&mut self.float, r.raster_from(&p))
                {
                    if let Some(o) = outline.as_mut().filter(|_| across != 0.0 || down != 0.0) {
                        *o = lasso::slanted(o, (w, h), across, down);
                    }
                    let (x, y) = (a.0.min(b.0), a.1.min(b.1));
                    *a = (x, y);
                    *b = (x + p.width as f32, y + p.height as f32);
                    *raster = i;
                    *solid = None;
                }
            }
            Ok(p) => {
                self.become_(r, &p);
                if self.fit {
                    self.zoom_fit();
                }
            }
            Err(e) => self.note = Some((e.message(), true)),
        }
    }

    /// One of the size fields changed: the other follows.
    fn proportion(&mut self) {
        let (iw, ih) = self.resized();
        if let Over::Resize {
            w,
            h,
            keep,
            percent,
            ..
        } = &mut self.over
            && *keep
            && self.focus < 2
        {
            let (from, to, k) = if self.focus == 0 {
                (w, h, ih as f32 / iw as f32)
            } else {
                (h, w, iw as f32 / ih as f32)
            };
            // In percent both are the same.
            let k = if *percent { 1.0 } else { k };
            if let Ok(v) = from.text.trim().parse::<u32>() {
                to.set(&((v as f32 * k).round().max(1.0) as u32).to_string());
            }
        }
    }

    /// The resize card's sizes are in percent, or in pixels: what is typed is turned into
    /// the other.
    fn resize_by(&mut self, to_percent: bool) {
        let (iw, ih) = self.resized();
        let Over::Resize { w, h, percent, .. } = &mut self.over else {
            return;
        };
        if *percent == to_percent {
            return;
        }
        *percent = to_percent;
        for (f, full) in [(w, iw), (h, ih)] {
            if let Some(t) = rewritten(f, full, to_percent) {
                f.set(&t);
            }
        }
    }

    // --- Drawing ---

    fn draw_title(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let file = Rect::new(8.0, 6.0, 66.0, 30.0);
        let c = ui.plate(file, 7.0, FILE, Kind::Flat(false));
        ui.glyph(
            '\u{E700}',
            &st.glyph,
            Rect::new(file.x + 8.0, file.y, 18.0, file.h),
            c,
        );
        let t = Rect::new(file.x + 32.0, file.y, 30.0, file.h);
        ui.text("File", &st.body, t, c);
        let mut x = 80.0;
        for (id, glyph, on) in [
            (C_SAVE, '\u{E74E}', true),
            (
                C_UNDO,
                '\u{E7A7}',
                !self.undo.is_empty() || self.float.is_some(),
            ),
            (C_REDO, '\u{E7A6}', !self.redo.is_empty()),
        ] {
            let r = Rect::new(x, 6.0, 32.0, 30.0);
            if on {
                ui.icon(r, glyph, (DO, id), Kind::Flat(false));
            } else {
                ui.glyph(glyph, &st.glyph, r, FAINT);
            }
            x += 34.0;
        }
        let name = if self.dirty() {
            format!("• {}", self.name())
        } else {
            self.name()
        };
        let w = ui.size().0 - crow_ui::caption::WIDTH - x - 20.0;
        let t = Rect::new(x + 10.0, 6.0, w.max(0.0), 30.0);
        ui.text(&name, &st.body, t, MUTED);
    }

    /// A group of the ribbon: a label below, a line after it. Returns where the next begins.
    fn group(&self, ui: &mut Ui<'_, '_>, x: f32, w: f32, label: &str) -> f32 {
        let st = ui.st;
        let y = TITLE_H;
        let l = Rect::new(x, y + 72.0, w, 18.0);
        ui.text(label, &st.small_c, l, FAINT);
        let line = x + w + 10.0;
        ui.c.line(
            (line, y + 6.0),
            (line, y + RIBBON_H - 14.0),
            Color::rgba(255, 255, 255, 0.08),
            1.0,
        );
        x + w + 21.0
    }

    /// The ribbon, or as much of it as there is room for.
    fn draw_ribbon(&mut self, ui: &mut Ui<'_, '_>) {
        let w = ui.size().0;
        let over = (RIBBON_W - w).max(0.0);
        self.ribbon = self.ribbon.clamp(0.0, over);
        let mut part = Rect::new(0.0, TITLE_H, w, RIBBON_H);
        let button = |x: f32| Rect::new(x, TITLE_H + 2.0, 24.0, RIBBON_H - 18.0);
        if self.ribbon > 0.0 {
            ui.icon(button(2.0), '\u{E76B}', (RIBBON, 0), Kind::Flat(false));
            (part.x, part.w) = (28.0, part.w - 28.0);
        }
        if self.ribbon < over {
            ui.icon(button(w - 26.0), '\u{E76C}', (RIBBON, 1), Kind::Flat(false));
            part.w -= 28.0;
        }
        part.w = part.w.max(0.0);
        let from = 12.0 - self.ribbon;
        ui.clip(part, |ui| self.draw_groups(ui, from));
    }

    fn draw_groups(&mut self, ui: &mut Ui<'_, '_>, mut x: f32) {
        let st = ui.st;
        let top = TITLE_H + 2.0;
        // The picture as a whole.
        for (i, (id, glyph)) in [
            (C_CROP, '\u{E7A8}'),
            (C_RESIZE, '\u{E744}'),
            (C_ROTATE, '\u{E7AD}'),
            (C_TURN, '\u{E70D}'),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::new(
                x + (i % 2) as f32 * 35.0,
                top + (i / 2) as f32 * 35.0,
                33.0,
                33.0,
            );
            ui.icon(r, glyph, (DO, id), Kind::Flat(false));
        }
        x = self.group(ui, x, 68.0, "Picture");

        for (i, (t, glyph, ..)) in Tool::ALL.into_iter().enumerate() {
            let r = Rect::new(
                x + (i % 5) as f32 * 35.0,
                top + (i / 5) as f32 * 35.0,
                33.0,
                33.0,
            );
            let on = self.tool == t;
            let free = t == Tool::Select && self.free;
            ui.icon(r, if free { ' ' } else { glyph }, (TOOL, i), Kind::Flat(on));
            if free {
                // A dotted loop: free-form selection.
                let (cx, cy) = (r.x + r.w / 2.0 - 1.5, r.y + r.h / 2.0 - 1.0);
                let v: Vec<_> = (0..28)
                    .map(|k| {
                        let a = k as f32 / 28.0 * std::f32::consts::TAU;
                        let d = 1.0 + 0.18 * (2.0 * a).sin() + 0.08 * (3.0 * a).cos();
                        (cx + a.cos() * 8.5 * d, cy + a.sin() * 6.5 * d)
                    })
                    .collect();
                let pen = Pen {
                    width: 1.3,
                    closed: true,
                    dash: Some((2.6, 2.0)),
                    ..Pen::default()
                };
                ui.c.stroke(&v, TEXT, pen);
            }
            if t == Tool::Select {
                // The arrow to the shapes and what is done to a selection, as in Windows' Paint.
                let c = Rect::new(r.right() - 11.0, r.bottom() - 13.0, 11.0, 13.0);
                self.chevron = c;
                let hot = ui.hot(SELECT_AS);
                if hot {
                    ui.c.fill_round_rect(c, 3.0, Color::rgba(255, 255, 255, 0.14));
                }
                let (mx, my) = (c.x + c.w / 2.0, c.y + c.h / 2.0);
                let v = [(mx - 3.0, my - 1.5), (mx, my + 1.5), (mx + 3.0, my - 1.5)];
                let pen = Pen {
                    width: 1.2,
                    ..Pen::default()
                };
                ui.c.stroke(&v, if hot { TEXT } else { MUTED }, pen);
                ui.hit(c, SELECT_AS);
            }
            if t == Tool::Spray {
                let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                for k in 0..13 {
                    let a = k as f32 * 2.399;
                    let d = (k as f32).sqrt() * 2.2;
                    ui.c.fill_ellipse(cx + a.cos() * d, cy + a.sin() * d, 1.0, 1.0, TEXT);
                }
            }
            if on {
                mark(ui, r);
            }
        }
        x = self.group(ui, x, 173.0, "Tools");

        for (i, s) in Shape::ALL.into_iter().enumerate() {
            let r = Rect::new(
                x + (i % 9) as f32 * 27.0,
                top + (i / 9) as f32 * 35.0,
                26.0,
                33.0,
            );
            let on = self.tool == Tool::Shape && self.shape == s;
            ui.plate(r, 7.0, (SHAPE, i), Kind::Flat(on));
            let b = Rect::new(r.x + 5.0, r.y + 8.5, 16.0, 16.0);
            let look = Look {
                outline: Some(TEXT),
                fill: None,
                width: 1.3,
            };
            shapes::draw(ui.c, s, (b.x, b.y), (b.right(), b.bottom()), look, 1.0);
            if on {
                mark(ui, r);
            }
        }
        x += 246.0;
        for (i, (label, on)) in [("Outline", self.outline), ("Fill", self.filled)]
            .into_iter()
            .enumerate()
        {
            let r = Rect::new(x, top + i as f32 * 35.0, 62.0, 33.0);
            let c = ui.plate(r, 7.0, (LOOK, i), Kind::Flat(on));
            let c = if on { c } else { MUTED };
            ui.text(label, &st.small_c, r, c);
        }
        x = self.group(ui, x - 246.0, 308.0, "Shapes");

        // How wide.
        let v = self.size();
        let r = Rect::new(x, top, 96.0, 33.0);
        let d = v.min(30.0);
        ui.c.fill_ellipse(
            r.x + r.w / 2.0,
            r.y + r.h / 2.0,
            (d / 2.0).max(0.7),
            (d / 2.0).max(0.7),
            TEXT,
        );
        self.sizer = Rect::new(x + 4.0, top + 35.0, 88.0, 24.0);
        let s = self.sizer;
        let t = ((v - 1.0) / 99.0).max(0.0).sqrt();
        slider(ui, s, t, SIZER);
        let l = Rect::new(x, top + 52.0, 96.0, 18.0);
        ui.text(&format!("{v:.0} px"), &st.small_c, l, MUTED);
        x = self.group(ui, x, 96.0, "Size");

        for i in [1, 0] {
            let o = i as f32 * 17.0;
            let r = Rect::new(x + o, top + o * 0.9, 38.0, 38.0);
            ui.c.fill_round_rect(r, 8.0, Color::rgba(40, 40, 46, 1.0));
            let edge = if self.color_on == i {
                ACCENT
            } else {
                Color::rgba(255, 255, 255, 0.35)
            };
            ui.c.fill_round_rect(r.inset(3.0, 3.0), 6.0, self.colors[i]);
            ui.c.stroke_round_rect(r.inset(0.75, 0.75), 7.5, edge, 1.5);
            ui.hit(r, (COLOR, i));
        }
        let px = x + 70.0;
        for (i, (r, g, b)) in COLORS.into_iter().enumerate() {
            let at = Rect::new(
                px + (i % 10) as f32 * 25.0,
                top + (i / 10) as f32 * 27.0 + 4.0,
                22.0,
                22.0,
            );
            ui.c.fill_round_rect(at, 5.0, Color::rgba(r, g, b, 1.0));
            let hot = ui.hot((PALETTE, i));
            let edge = Color::rgba(255, 255, 255, if hot { 0.9 } else { 0.16 });
            ui.c.stroke_round_rect(at.inset(0.5, 0.5), 4.5, edge, 1.0);
            ui.hit(at.inset(-1.5, -2.5), (PALETTE, i));
        }
        let e = Rect::new(px + 254.0, top + 6.0, 44.0, 44.0);
        ui.icon(
            e,
            '\u{E790}',
            EDIT,
            Kind::Flat(matches!(self.over, Over::Colors(..))),
        );
        let l = Rect::new(x, TITLE_H + 72.0, 368.0, 18.0);
        ui.text("Colors", &st.small_c, l, FAINT);
    }

    fn draw_sheet(&mut self, ui: &mut Ui<'_, '_>) {
        let area = self.area;
        ui.c.fill_round_rect_on_base(area, 0.0, Color::rgba(0, 0, 0, 0.22));
        ui.hit(area, SHEET);
        let (ox, oy) = self.origin();
        let k = self.scale();
        let (w, h) = self.img.size();
        let sheet = Rect::new(ox, oy, w as f32 * k, h as f32 * k);
        ui.clip(area, |ui| {
            // What can be seen through shows a light gray.
            ui.c.fill_rect(sheet, Color::rgba(214, 214, 220, 1.0));
            if !self.draw_small(ui, sheet) {
                ui.c.raster(&self.img, sheet, self.zoom >= 1.0);
            }
            if self.zoom >= 8.0 {
                self.draw_grid(ui, sheet, k);
            }
            let edge = sheet.inset(-0.5, -0.5);
            ui.c.stroke_round_rect(edge, 0.0, Color::rgba(0, 0, 0, 0.35), 1.0);
            // The edges the sheet is made larger by.
            for (i, (x, y)) in [
                (sheet.right(), sheet.y + sheet.h / 2.0),
                (sheet.x + sheet.w / 2.0, sheet.bottom()),
                (sheet.right(), sheet.bottom()),
            ]
            .into_iter()
            .enumerate()
            {
                let r = Rect::new(x + 2.0, y - 3.5, 7.0, 7.0);
                let r = match i {
                    1 => Rect::new(x - 3.5, y + 2.0, 7.0, 7.0),
                    2 => Rect::new(x + 1.0, y + 1.0, 7.0, 7.0),
                    _ => r,
                };
                ui.c.fill_round_rect(r, 2.0, Color::rgba(255, 255, 255, 0.85));
                ui.hit(r.inset(-4.0, -4.0), (GRIP, 100 + i));
            }
            if let Some((w, h)) = self.sheet {
                let r = Rect::new(ox, oy, w as f32 * k, h as f32 * k);
                ants(ui, r);
            }
            if let Some(s) = self.sel {
                let r = Rect::new(
                    s.left as f32,
                    s.top as f32,
                    s.width() as f32,
                    s.height() as f32,
                );
                let r = self.window_rect(r);
                match self.lasso() {
                    Some(l) => {
                        frame(ui, r);
                        let v: Vec<_> = l.points.iter().map(|p| self.to_window(*p)).collect();
                        ants_along(ui, &v, true);
                    }
                    None => ants(ui, r),
                }
                // Inside out: around all of it too, and nothing to pull at.
                let grips = match self.hole() {
                    Some(_) => {
                        let (w, h) = self.img.size();
                        let all = Rect::new(0.0, 0.0, w as f32, h as f32);
                        ants(ui, self.window_rect(all));
                        Vec::new()
                    }
                    None => eight(r).to_vec(),
                };
                for (i, (x, y)) in grips.into_iter().enumerate() {
                    grip(ui, x, y, (GRIP, 200 + i));
                }
            }
            if self.drag == Drag::Lasso {
                let v: Vec<_> = self.drawing.iter().map(|p| self.to_window(*p)).collect();
                ants_along(ui, &v, false);
            }
            self.draw_float(ui);
            self.draw_pointer(ui);
        });
    }

    /// Draws a picture that is seen smaller than it is well, unless it is being changed.
    fn draw_small(&mut self, ui: &mut Ui<'_, '_>, at: Rect) -> bool {
        if self.zoom > 0.8 || self.stroke.is_some() {
            return false;
        }
        let (w, h) = self.img.size();
        let px = |v: u32| ((v as f32 * self.zoom).round() as u32).max(1);
        let key = (self.img.changes(), px(w), px(h));
        if self.small.as_ref().is_none_or(|s| s.0 != key) {
            let i = self.img.smaller(ui.r, key.1, key.2, 96.0 / self.dip);
            self.small = i.ok().map(|i| (key, i));
        }
        match &self.small {
            Some((_, i)) => ui.c.image(i, at, 1.0),
            None => return false,
        }
        true
    }

    fn draw_grid(&self, ui: &mut Ui<'_, '_>, sheet: Rect, k: f32) {
        let color = Color::rgba(128, 128, 128, 0.35);
        let a = app::intersect(sheet, self.area);
        let mut i = ((a.x - sheet.x) / k).floor();
        while sheet.x + i * k < a.right() {
            let x = sheet.x + i * k;
            ui.c.line((x, a.y), (x, a.bottom()), color, self.dip);
            i += 1.0;
        }
        let mut i = ((a.y - sheet.y) / k).floor();
        while sheet.y + i * k < a.bottom() {
            let y = sheet.y + i * k;
            ui.c.line((a.x, y), (a.right(), y), color, self.dip);
            i += 1.0;
        }
    }

    fn draw_float(&self, ui: &mut Ui<'_, '_>) {
        let Some(f) = &self.float else { return };
        let k = self.scale();
        let at = self.window_rect(f.rect());
        match &f.kind {
            What::Pixels { raster, .. } => {
                let (w, _) = raster.size();
                ui.c.raster(raster, at, at.w >= w as f32 * self.dip);
            }
            What::Shape(s, look) => {
                let (a, b) = (self.to_window(f.a), self.to_window(f.b));
                shapes::draw(ui.c, *s, a, b, *look, k);
            }
            What::Drawn(d, look) => {
                let points = f.points().into_iter().map(|p| self.to_window(p));
                d.draw(ui.c, &points.collect::<Vec<_>>(), *look, k);
            }
            What::Text(t) => {
                if let Some(i) = &t.raster {
                    let (w, h) = i.size();
                    let r = Rect::new(at.x, at.y, w as f32 * k, h as f32 * k);
                    ui.c.raster(i, r, self.zoom >= 1.0);
                }
                if let Some(style) = &t.style
                    && let Ok(l) = ui.r.layout(&utf16(&t.text), style, Some(f.rect().w))
                {
                    let (a, b) = t.selection();
                    for s in l.range(to_unit(&t.text, a), to_unit(&t.text, b)) {
                        let (x, y) = (at.x + s.x * k, at.y + s.y * k);
                        let s = Rect::new(x, y, s.w * k, s.h * k);
                        ui.c.fill_rect(s, ACCENT.with_alpha(0.4));
                    }
                    let c = l.caret(to_unit(&t.text, t.caret));
                    let (x, y) = (at.x + c.x * k, at.y + c.y * k);
                    let r = Rect::new(x, y, 1.5, c.h * k);
                    ui.c.fill_rect(r, ACCENT);
                }
            }
        }
        if matches!(self.drag, Drag::Make(_)) || f.unfinished() {
            return;
        }
        match &f.kind {
            What::Shape(Shape::Line, _) => {}
            What::Pixels {
                outline: Some(o), ..
            } => {
                // The shape, where it is now, and the rectangle it is resized by.
                frame(ui, at);
                let v: Vec<_> = o
                    .iter()
                    .map(|(u, v)| (at.x + u * at.w, at.y + v * at.h))
                    .collect();
                ui.clip(at.inset(-1.0, -1.0), |ui| ants_along(ui, &v, true));
            }
            _ => ants(ui, at),
        }
        for (i, (p, _)) in f.grips().into_iter().enumerate() {
            let (x, y) = self.to_window(p);
            grip(ui, x, y, (GRIP, i));
        }
        if matches!(f.kind, What::Text(_)) {
            self.draw_font(ui, at);
        }
    }

    /// The bar over a text box.
    fn draw_font(&self, ui: &mut Ui<'_, '_>, at: Rect) {
        let st = ui.st;
        let y = (at.y - 46.0).max(self.area.y + 4.0);
        let x = at.x.clamp(
            self.area.x + 4.0,
            (self.area.right() - 290.0).max(self.area.x + 4.0),
        );
        let r = Rect::new(x, y, 284.0, 38.0);
        ui.c.fill_round_rect(r, 9.0, Color::rgba(40, 40, 46, 0.97));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 8.5, BORDER, 1.0);
        ui.hit(r, CARD);
        let b = Rect::new(r.x + 4.0, r.y + 4.0, 142.0, 30.0);
        let c = ui.plate(b, 6.0, (FONT, 0), Kind::Flat(false));
        let t = Rect::new(b.x + 10.0, b.y, b.w - 30.0, b.h);
        ui.text(FONTS[self.font], &st.body, t, c);
        let g = Rect::new(b.right() - 24.0, b.y, 20.0, b.h);
        ui.glyph('\u{E70D}', &st.glyph_small, g, MUTED);
        let minus = Rect::new(r.x + 150.0, r.y + 4.0, 28.0, 30.0);
        ui.icon(minus, '\u{E738}', (FONT, 1), Kind::Flat(false));
        let n = Rect::new(r.x + 178.0, r.y + 4.0, 36.0, 30.0);
        ui.text(&format!("{:.0}", self.font_size), &st.body_c, n, TEXT);
        let plus = Rect::new(r.x + 214.0, r.y + 4.0, 28.0, 30.0);
        ui.icon(plus, '\u{E710}', (FONT, 2), Kind::Flat(false));
        let bold = Rect::new(r.x + 246.0, r.y + 4.0, 32.0, 30.0);
        ui.icon(bold, '\u{E8DD}', (FONT, 3), Kind::Flat(self.bold));
    }

    /// How wide the brush is, where the mouse is.
    fn draw_pointer(&self, ui: &mut Ui<'_, '_>) {
        let Some((x, y)) = self.pointer else { return };
        if !self.tool.strokes() || self.over_something(ui) {
            return;
        }
        let r = self.size() * self.scale() / 2.0;
        if r < 3.0 {
            return;
        }
        let (dark, light) = (Color::rgba(0, 0, 0, 0.6), Color::rgba(255, 255, 255, 0.8));
        if self.tool == Tool::Eraser {
            let b = Rect::new(x - r, y - r, 2.0 * r, 2.0 * r);
            ui.c.stroke_round_rect(b, 0.0, dark, 1.0);
            ui.c.stroke_round_rect(b.inset(1.0, 1.0), 0.0, light, 1.0);
        } else {
            ui.c.stroke_ellipse(x, y, r, r, dark, 1.0);
            ui.c.stroke_ellipse(x, y, r - 1.0, r - 1.0, light, 1.0);
        }
    }

    fn over_something(&self, ui: &Ui<'_, '_>) -> bool {
        ui.hover.is_some_and(|h| h != SHEET) || self.ask.is_some()
    }

    fn draw_status(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let y = h - STATUS_H;
        ui.c.fill_rect(Rect::new(0.0, y, w, STATUS_H), Color::rgba(0, 0, 0, 0.16));
        let mut x = 14.0;
        let (iw, ih) = self.sheet.unwrap_or(self.img.size());
        let mut parts = vec![format!("{iw} × {ih} px")];
        let chosen = match (&self.float, self.sel) {
            (Some(f), _) => Some((f.rect().w, f.rect().h)),
            (_, Some(s)) => Some((s.width() as f32, s.height() as f32)),
            _ => None,
        };
        if let Some((a, b)) = chosen {
            let but = if self.hole().is_some() {
                "all but "
            } else {
                ""
            };
            parts.push(format!("{but}{a:.0} × {b:.0} selected"));
        }
        if let Some((px, py)) = self.pointer {
            let (a, b) = self.to_picture(px, py);
            if a >= 0.0 && b >= 0.0 && a < iw as f32 && b < ih as f32 {
                parts.push(format!("{}, {}", a as i32, b as i32));
            }
        }
        let color = match (&self.note, self.busy) {
            (Some((n, bad)), _) => {
                parts = vec![n.clone()];
                if *bad { AMBER } else { TEXT }
            }
            (_, Some(b)) => {
                parts = vec![b.to_string()];
                TEXT
            }
            _ => MUTED,
        };
        for p in parts {
            let tw = ui.width(&p, &st.small) + 4.0;
            let r = Rect::new(x, y, tw.min(w - 320.0), STATUS_H);
            ui.text(&p, &st.small, r, color);
            x += tw + 22.0;
        }
        let r = Rect::new(w - 62.0, y + 3.0, 54.0, STATUS_H - 6.0);
        let c = ui.plate(r, 5.0, (ZOOM_BTN, 2), Kind::Flat(false));
        ui.text(&format!("{:.0}%", self.zoom * 100.0), &st.small_c, r, c);
        for (i, gx, g) in [(0, w - 254.0, '\u{E738}'), (1, w - 92.0, '\u{E710}')] {
            let r = Rect::new(gx, y + 3.0, 26.0, STATUS_H - 6.0);
            let c = ui.plate(r, 5.0, (ZOOM_BTN, i), Kind::Flat(false));
            ui.glyph(g, &st.glyph_small, r, c);
        }
        self.zoomer = Rect::new(w - 222.0, y + 3.0, 124.0, STATUS_H - 6.0);
        let t = (self.zoom.log2() + 3.0) / 8.0;
        slider(ui, self.zoomer, t, ZOOM);
    }

    fn draw_over(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let w = ui.size().0;
        let card = |ui: &mut Ui<'_, '_>, r: Rect| {
            ui.c.shadow(r, 12.0, 6.0, 24.0, Color::rgba(0, 0, 0, 0.5));
            ui.c.fill_round_rect(r, 12.0, Color::rgba(38, 38, 44, 0.99));
            ui.c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0);
            ui.hit(r, CARD);
        };
        let img = self.resized();
        let floats = self.floats();
        match &mut self.over {
            Over::None => {}
            Over::Colors(h, s, v, f) => {
                let r = Rect::new(
                    (w - 296.0).min(850.0),
                    TITLE_H + RIBBON_H + 4.0,
                    264.0,
                    296.0,
                );
                card(ui, r);
                self.sv = Rect::new(r.x + 16.0, r.y + 16.0, r.w - 32.0, 180.0);
                let sv = self.sv;
                let pure = pixels::from_hsv(*h, 1.0, 1.0);
                let white = Color::rgba(255, 255, 255, 1.0);
                ui.c.fill_round_rects_linear(
                    &[sv],
                    6.0,
                    (sv.x, sv.y),
                    (sv.right(), sv.y),
                    white,
                    pure,
                );
                let black = Color::rgba(0, 0, 0, 1.0);
                ui.c.fill_round_rect_vgradient(sv, 6.0, black.with_alpha(0.0), black);
                ui.hit(sv, SV);
                let (x, y) = (sv.x + *s * sv.w, sv.y + (1.0 - *v) * sv.h);
                let now = pixels::from_hsv(*h, *s, *v);
                ui.c.fill_ellipse(x, y, 8.0, 8.0, white);
                ui.c.fill_ellipse(x, y, 6.5, 6.5, now);
                self.hue = Rect::new(sv.x, sv.bottom() + 14.0, sv.w, 16.0);
                let hue = self.hue;
                for i in 0..6 {
                    let a = pixels::from_hsv(i as f32 * 60.0, 1.0, 1.0);
                    let b = pixels::from_hsv((i + 1) as f32 * 60.0, 1.0, 1.0);
                    let x = hue.x + hue.w / 6.0 * i as f32;
                    let p = Rect::new(x, hue.y, hue.w / 6.0 + 0.5, hue.h);
                    ui.c.fill_round_rects_linear(
                        &[p],
                        0.0,
                        (p.x, p.y),
                        (x + hue.w / 6.0, p.y),
                        a,
                        b,
                    );
                }
                ui.hit(hue.inset(0.0, -4.0), HUE);
                let x = hue.x + *h / 360.0 * hue.w;
                let y = hue.y + hue.h / 2.0;
                ui.c.fill_ellipse(x, y, 10.0, 10.0, white);
                ui.c.fill_ellipse(x, y, 8.0, 8.0, pure);
                let y = hue.bottom() + 16.0;
                ui.c.fill_round_rect(Rect::new(sv.x, y, 60.0, 32.0), 7.0, now);
                let field = Rect::new(sv.x + 70.0, y, sv.w - 70.0, 32.0);
                f.draw(ui, field, HEX, self.focus == 1, "#RRGGBB");
            }
            Over::Resize {
                w: fw,
                h: fh,
                slant,
                keep,
                smooth,
                percent,
            } => {
                let (ww, wh) = ui.size();
                ui.c.fill_rect(Rect::new(0.0, 0.0, ww, wh), Color::rgba(0, 0, 0, 0.4));
                ui.hit(Rect::new(0.0, 0.0, ww, wh), SCRIM);
                let r = Rect::new((ww - 360.0) / 2.0, (wh - 372.0) * 0.42, 360.0, 372.0);
                card(ui, r);
                let x = r.x + 24.0;
                let t = Rect::new(x, r.y + 16.0, 300.0, 28.0);
                let title = if floats {
                    "Resize what is selected"
                } else {
                    "Resize the picture"
                };
                ui.text(title, &st.heading, t, TEXT);
                let to = resized_to(fw, fh, *percent, img);
                let ok = to.is_some() && slant.iter().all(|f| degrees(f).is_some());
                // By: Percentage or Pixels, as in Windows' Paint.
                let by = Rect::new(x, r.y + 52.0, 30.0, 30.0);
                ui.text("By", &st.body, by, MUTED);
                let mut bx = by.right() + 6.0;
                for (i, label) in ["Percentage", "Pixels"].into_iter().enumerate() {
                    let on = *percent == (i == 0);
                    let at = Rect::new(bx, by.y, 28.0 + ui.width(label, &st.body) + 6.0, 30.0);
                    radio(ui, at, label, on, (RESIZE, 4 + i));
                    if on && self.focus == RESIZE_BY {
                        crow_ui::stops::draw(ui.c, Rect::new(at.x - 4.0, at.y, at.w, at.h));
                    }
                    bx = at.right() + 14.0;
                }
                let half = (r.w - 60.0) / 2.0;
                let [across, down] = slant;
                // In percent, what that is in pixels.
                let (wl, hl) = match (*percent, to) {
                    (false, _) => ("Width".to_string(), "Height".to_string()),
                    (true, Some((w, h))) => (
                        format!("Width, %  ·  {w} px"),
                        format!("Height, %  ·  {h} px"),
                    ),
                    (true, None) => ("Width, %".to_string(), "Height, %".to_string()),
                };
                for (i, (f, label)) in [
                    (fw, wl.as_str()),
                    (fh, hl.as_str()),
                    (across, "Slant across (degrees)"),
                    (down, "Slant down (degrees)"),
                ]
                .into_iter()
                .enumerate()
                {
                    let fx = x + (i % 2) as f32 * (half + 12.0);
                    let fy = r.y + 88.0 + (i / 2) as f32 * 64.0;
                    let l = Rect::new(fx, fy, half, 20.0);
                    ui.text(label, &st.small, l, MUTED);
                    let at = Rect::new(fx, fy + 22.0, half, 34.0);
                    f.draw(ui, at, (FIELD, i), self.focus == i, "");
                }
                for (i, (label, on)) in [
                    ("Keep its proportions", *keep),
                    ("Blend pixels (off: keep them square)", *smooth),
                ]
                .into_iter()
                .enumerate()
                {
                    let at = Rect::new(x, r.y + 222.0 + i as f32 * 34.0, r.w - 48.0, 30.0);
                    check(ui, at, label, on, (RESIZE, 2 + i));
                    if self.focus == 4 + i {
                        // Where Tab is: around the box and its words.
                        let words = ui.width(label, &st.body);
                        let w = (28.0 + words + 6.0).min(at.w);
                        crow_ui::stops::draw(ui.c, Rect::new(at.x - 4.0, at.y, w, at.h));
                    }
                }
                let note = format!("Now {} × {}", img.0, img.1);
                let n = Rect::new(x, r.bottom() - 50.0, 140.0, 34.0);
                ui.text(&note, &st.small, n, FAINT);
                let b = Rect::new(r.right() - 112.0, r.bottom() - 52.0, 90.0, 34.0);
                let kind = if ok { Kind::Primary } else { Kind::Off };
                ui.button(b, "Resize", (RESIZE, 0), kind);
                let b = Rect::new(r.right() - 208.0, r.bottom() - 52.0, 90.0, 34.0);
                ui.button(b, "Cancel", (RESIZE, 1), Kind::Normal);
            }
        }
    }

    fn click(&mut self, cx: &mut Cx<'_>, id: Id) {
        match id {
            (DO, c) => {
                if c == C_TURN {
                    let v = vec![
                        item(C_TURN, '\u{E7AD}', "Turn right\tCtrl+R"),
                        item(C_TURN + 1, '\u{E7A7}', "Turn left"),
                        item(C_TURN + 2, '\u{E777}', "Upside down"),
                        item(C_TURN + 3, '\u{E7EA}', "Mirror left to right"),
                        item(C_TURN + 4, '\u{E7EB}', "Mirror top to bottom"),
                        item(C_INVERT, '\u{E7A1}', "Invert colors"),
                        item(
                            C_REPLACE,
                            '\u{E8AB}',
                            "Replace the first color by the second",
                        ),
                        item(C_NOTHING, '\u{E75C}', "Make the second color see-through"),
                    ];
                    return cx.menu(v, (46.0, TITLE_H + 70.0));
                }
                self.command(cx, c);
            }
            (TOOL, i) => self.set_tool(cx.r, Tool::ALL[i].0),
            SELECT_AS => {
                let rich = |id, glyph, label: &str, checked, enabled| Entry::Rich {
                    id,
                    glyph,
                    picture: None,
                    label: label.into(),
                    checked,
                    enabled,
                };
                let some = self.sel.is_some() || self.floats();
                let inverted = self.hole().is_some();
                let v = vec![
                    rich(C_RECT_SEL, ' ', "Rectangular selection", !self.free, true),
                    rich(C_FREE_SEL, ' ', "Free-form selection", self.free, true),
                    Entry::Separator,
                    item(C_ALL, '\u{E8B3}', "Select all\tCtrl+A"),
                    rich(
                        C_INVERT_SEL,
                        '\u{E8B2}',
                        "Invert selection",
                        inverted,
                        some || inverted,
                    ),
                    rich(C_DELETE, '\u{E74D}', "Delete\tDel", false, some),
                    rich(
                        C_SEE,
                        ' ',
                        "See-through where it is of the second color",
                        self.see_through,
                        true,
                    ),
                ];
                let at = self.chevron;
                return cx.menu(v, (at.right() - 33.0, at.bottom() + 2.0));
            }
            (SHAPE, i) => {
                self.set_tool(cx.r, Tool::Shape);
                self.shape = Shape::ALL[i];
            }
            (LOOK, i) => {
                if i == 0 {
                    self.outline = !self.outline;
                } else {
                    self.filled = !self.filled;
                }
                if !self.outline && !self.filled {
                    // Something has to be there.
                    self.outline = i == 1;
                    self.filled = i == 0;
                }
                self.relook();
            }
            (COLOR, i) => self.color_on = i,
            (RIBBON, i) => self.ribbon += if i == 0 { -320.0 } else { 320.0 },
            EDIT => {
                self.over = match self.over {
                    Over::Colors(..) => Over::None,
                    _ => {
                        let c = self.colors[self.color_on];
                        let (h, s, v) = pixels::to_hsv(c);
                        Over::Colors(h, s, v, Field::with(&pixels::hex(c)))
                    }
                };
                self.focus = 0;
            }
            (ZOOM_BTN, 0) => self.zoom_step(false, None),
            (ZOOM_BTN, 1) => self.zoom_step(true, None),
            (ZOOM_BTN, _) => self.zoom_to(1.0, None),
            (RESIZE, 0) => self.do_resize(cx.r),
            (RESIZE, 1) => self.over = Over::None,
            (RESIZE, i @ (4 | 5)) => {
                self.resize_by(i == 4);
                self.focus = RESIZE_BY;
            }
            (RESIZE, i) => {
                if let Over::Resize { keep, smooth, .. } = &mut self.over {
                    let b = if i == 2 { keep } else { smooth };
                    *b = !*b;
                }
            }
            (FONT, 0) => {
                let v = FONTS
                    .iter()
                    .enumerate()
                    .map(|(i, f)| Entry::Rich {
                        id: C_FONT + i,
                        glyph: ' ',
                        picture: None,
                        label: (*f).into(),
                        checked: i == self.font,
                        enabled: true,
                    })
                    .collect();
                cx.menu(v, cx.at);
            }
            (FONT, i) => {
                match i {
                    1 => self.font_size = (self.font_size * 0.85).round().max(6.0),
                    2 => self.font_size = (self.font_size * 1.18).round().min(400.0),
                    _ => self.bold = !self.bold,
                }
                self.new_text(cx.r);
            }
            (ASK, b) => {
                let Some(then) = self.ask.take() else { return };
                match b {
                    0 => {
                        self.then = Some(then);
                        self.save(cx);
                    }
                    1 => self.do_then(cx, then),
                    _ => {}
                }
            }
            _ => {}
        }
        self.retitle(cx);
    }

    fn key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        let (ctrl, shift, alt) = (cx.mods.ctrl, cx.mods.shift, cx.mods.alt);
        if self.ask.is_some() {
            match vk {
                k if k == VK_ESCAPE.0 => self.ask = None,
                k if k == VK_RETURN.0 => self.click(cx, (ASK, 0)),
                _ => return false,
            }
            return true;
        }
        if alt {
            // Alt+F: the File menu, as in Windows' Paint.
            if vk == 0x46 && !ctrl && !shift {
                self.file_menu(cx);
                return true;
            }
            return false;
        }
        let typing = self.text_box().is_some();
        let letter = vk as u8 as char;
        let in_field = matches!(self.over, Over::Resize { .. })
            || matches!(self.over, Over::Colors(..)) && self.focus == 1;
        if ctrl && in_field && b"ACVXZ".contains(&(vk as u8)) {
            return false; // the field's
        }
        let card = !matches!(self.over, Over::None);
        if ctrl && typing && !card && self.text_key(cx, vk) {
            return true;
        }
        // Copy, paste and cut as they were before Ctrl+C, V and X, and still are.
        let old = match vk {
            k if k == VK_INSERT.0 && ctrl && !shift => Some(b'C'),
            k if k == VK_INSERT.0 && shift && !ctrl => Some(b'V'),
            k if k == VK_DELETE.0 && shift && !ctrl => Some(b'X'),
            _ => None,
        };
        if let Some(l) = old.filter(|_| !card) {
            match (l, typing) {
                (b'V', _) | (_, false) => self.command(
                    cx,
                    match l {
                        b'C' => C_COPY,
                        b'X' => C_CUT,
                        _ => C_PASTE,
                    },
                ),
                (_, true) => {
                    cx.mods.ctrl = true;
                    cx.mods.shift = false;
                    self.text_key(cx, l.into());
                }
            }
            return true;
        }
        if ctrl {
            let c = match (letter, shift) {
                ('W' | 'E', false) => C_RESIZE,
                ('X', true) => C_CROP,
                ('I', true) => C_INVERT,
                ('N', _) => C_NEW,
                ('O', _) => C_OPEN,
                ('S', false) => C_SAVE,
                ('S', true) => C_SAVE_AS,
                ('Z', false) => C_UNDO,
                ('Z', true) | ('Y', _) => C_REDO,
                ('X', _) if !typing => C_CUT,
                ('C', _) if !typing => C_COPY,
                ('V', _) => C_PASTE,
                ('A', _) => C_ALL,
                ('R', _) => C_ROTATE,
                ('P', _) => C_PRINT,
                _ => match vk {
                    0xBB | 0x6B | 0x21 => {
                        self.zoom_step(true, self.pointer);
                        return true;
                    }
                    0xBD | 0x6D | 0x22 => {
                        self.zoom_step(false, self.pointer);
                        return true;
                    }
                    0x30 | 0x60 => {
                        self.zoom_fit();
                        return true;
                    }
                    0x31 | 0x61 => {
                        self.zoom_to(1.0, self.pointer);
                        return true;
                    }
                    k if k == VK_RETURN.0 => {
                        self.settle(cx.r);
                        self.retitle(cx);
                        return true;
                    }
                    _ => return false,
                },
            };
            self.command(cx, c);
            return true;
        }
        // A card has the keyboard.
        if self.card_key(cx, vk) {
            return true;
        }
        if typing && self.text_key(cx, vk) {
            return true;
        }
        match vk {
            k if k == VK_ESCAPE.0 => {
                if matches!(self.drag, Drag::Stroke) {
                    // What is being drawn is taken back.
                    if let Some(s) = self.stroke.take()
                        && let Some(t) = s.touched
                    {
                        let t = self.img.within(t);
                        self.img.write(t, &part(&s.before, t));
                    }
                    self.drag = Drag::None;
                    cx.stop(T_SPRAY);
                } else if self.drag == Drag::Lasso {
                    // The outline being drawn goes.
                    self.drag = Drag::None;
                    self.drawing.clear();
                } else if self.float.is_some() {
                    self.drop_float(cx.r);
                } else {
                    (self.sel, self.lasso) = (None, None);
                }
            }
            k if k == VK_RETURN.0 && !typing => self.settle(cx.r),
            0x2E => self.delete(cx.r),
            0x7B => self.command(cx, C_SAVE_AS), // F12
            k if [VK_LEFT.0, VK_RIGHT.0, VK_UP.0, VK_DOWN.0].contains(&k) => {
                if self.sel.is_some() {
                    self.lift(cx.r);
                }
                let by = if shift { 10.0 } else { 1.0 };
                let (dx, dy) = match k {
                    k if k == VK_LEFT.0 => (-by, 0.0),
                    k if k == VK_RIGHT.0 => (by, 0.0),
                    k if k == VK_UP.0 => (0.0, -by),
                    _ => (0.0, by),
                };
                match &mut self.float {
                    Some(f) => {
                        f.a = (f.a.0 + dx, f.a.1 + dy);
                        f.b = (f.b.0 + dx, f.b.1 + dy);
                    }
                    None => {
                        self.pan = (self.pan.0 + dx * 30.0, self.pan.1 + dy * 30.0);
                        self.keep_pan();
                    }
                }
            }
            0x20 if !typing => self.space = true,
            _ => return false,
        }
        self.retitle(cx);
        true
    }

    /// A key for the card that is open.
    /// The File menu, below its button.
    fn file_menu(&mut self, cx: &mut Cx<'_>) {
        let mut v = vec![
            item(C_NEW, '\u{E710}', "New\tCtrl+N"),
            item(C_OPEN, '\u{E8E5}', "Open…\tCtrl+O"),
        ];
        self.recent = self.of_late();
        if !self.recent.is_empty() {
            let name = |p: &PathBuf| {
                let n = p.file_name().unwrap_or(p.as_os_str());
                n.to_string_lossy().into_owned()
            };
            let all = self.recent.iter().enumerate();
            v.push(Entry::Sub {
                glyph: '\u{E823}',
                picture: None,
                label: "Recent".into(),
                entries: all
                    .map(|(i, p)| item(C_RECENT + i, '\u{EB9F}', &name(p)))
                    .collect(),
            });
        }
        v.extend([
            Entry::Separator,
            item(C_SAVE, '\u{E74E}', "Save\tCtrl+S"),
            item(C_SAVE_AS, '\u{E792}', "Save as…\tCtrl+Shift+S"),
            Entry::Separator,
            item(C_PASTE, '\u{E77F}', "Paste\tCtrl+V"),
            item(C_COPY, '\u{E8C8}', "Copy\tCtrl+C"),
            item(C_PRINT, '\u{E749}', "Print…\tCtrl+P"),
            item(C_WALLPAPER, '\u{E771}', "Set as wallpaper"),
            Entry::Separator,
            item(C_EXIT, '\u{E711}', "Exit"),
        ]);
        cx.menu(v, (8.0, TITLE_H - 2.0));
    }

    fn card_key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        match &mut self.over {
            Over::None => false,
            _ if vk == VK_ESCAPE.0 => {
                self.over = Over::None;
                true
            }
            Over::Colors(.., f) => {
                if self.focus != 1 {
                    return false;
                }
                if vk == VK_RETURN.0 {
                    if let Some(c) = pixels::from_hex(&f.text) {
                        let i = self.color_on;
                        self.set_color(cx.r, i, c);
                    }
                    self.focus = 0;
                    return true;
                }
                f.key(vk, cx)
            }
            Over::Resize { .. } => {
                if vk == VK_RETURN.0 {
                    self.do_resize(cx.r);
                } else if vk == VK_TAB.0 {
                    // Percentage or pixels, the four lines of text, then the two check boxes.
                    let by = if cx.mods.shift { RESIZE_STOPS - 1 } else { 1 };
                    let now = RESIZE_ORDER.iter().position(|s| *s == self.focus);
                    self.focus = RESIZE_ORDER[(now.unwrap_or(0) + by) % RESIZE_STOPS];
                    if let Some(f) = self.over.resize_field(self.focus) {
                        f.select_all();
                    }
                } else if self.focus == RESIZE_BY {
                    // Space goes to the other; the arrows to the one they point at.
                    let Over::Resize { percent, .. } = self.over else {
                        return true;
                    };
                    match vk {
                        0x20 => self.resize_by(!percent),
                        k if k == VK_LEFT.0 || k == VK_UP.0 => self.resize_by(true),
                        k if k == VK_RIGHT.0 || k == VK_DOWN.0 => self.resize_by(false),
                        _ => {}
                    }
                } else if vk == 0x20 && self.focus >= 4 {
                    let at = (RESIZE, self.focus - 2);
                    self.click(cx, at);
                } else {
                    let Some(f) = self.over.resize_field(self.focus) else {
                        return true;
                    };
                    if !f.key(vk, cx) {
                        return true;
                    }
                    self.proportion();
                }
                true
            }
        }
    }

    fn char(&mut self, cx: &mut Cx<'_>, c: char) {
        if self.ask.is_some() {
            return;
        }
        match (&mut self.over, self.focus) {
            (Over::Colors(.., f), 1) => {
                f.char(c, cx.win);
                return;
            }
            (o @ Over::Resize { .. }, i) => {
                // Typed or pasted: digits.
                if c.is_ascii_digit() || c.is_control() || i > 1 && "-,.".contains(c) {
                    let Some(f) = o.resize_field(i) else {
                        return;
                    };
                    if f.char(c, cx.win) {
                        self.proportion();
                    }
                }
                return;
            }
            _ => {}
        }
        if self.text_box().is_some() {
            if !c.is_control() {
                self.type_text(cx, c.encode_utf8(&mut [0; 4]));
            }
            return;
        }
        let up = c.to_ascii_uppercase();
        match up {
            '[' | ']' => {
                let s = &mut self.sizes[self.tool.size_slot()];
                let by = (*s * 0.2).max(1.0);
                *s = (*s + if c == ']' { by } else { -by })
                    .round()
                    .clamp(1.0, 100.0);
                self.relook();
            }
            'X' => {
                self.colors.swap(0, 1);
                self.relook();
            }
            'L' | 'R' | 'O' => {
                self.set_tool(cx.r, Tool::Shape);
                self.shape = match up {
                    'L' => Shape::Line,
                    'R' => Shape::Rectangle,
                    _ => Shape::Ellipse,
                };
            }
            _ => {
                if let Some((t, ..)) = Tool::ALL.iter().find(|t| t.3 == up) {
                    self.set_tool(cx.r, *t);
                }
            }
        }
        self.retitle(cx);
    }
}

fn s_len(s: &Option<Stroke>) -> usize {
    s.as_ref().map_or(2, |s| s.points.len().max(2))
}

/// Adds the curve from `a` to `b` that bends towards `m`.
fn curve(v: &mut Vec<(f32, f32)>, a: (f32, f32), m: (f32, f32), b: (f32, f32)) {
    let d = (b.0 - a.0).abs() + (b.1 - a.1).abs();
    let n = (d / 3.0).ceil().clamp(2.0, 24.0) as usize;
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        let f = |a: f32, m: f32, b: f32| u * u * a + 2.0 * u * t * m + t * t * b;
        v.push((f(a.0, m.0, b.0), f(a.1, m.1, b.1)));
    }
}

/// A smooth line through (nearly) all the points.
fn smooth(p: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let Some((&first, rest)) = p.split_first() else {
        return Vec::new();
    };
    let mut v = vec![first];
    let mut at = first;
    for w in rest.windows(2) {
        let mid = ((w[0].0 + w[1].0) / 2.0, (w[0].1 + w[1].1) / 2.0);
        curve(&mut v, at, w[0], mid);
        at = mid;
    }
    if let Some(&last) = rest.last() {
        v.push(last);
    }
    v
}

/// Draws a text box's text into its picture; returns how tall the box must be.
fn render_text(
    r: &Renderer,
    t: &mut TextBox,
    at: Rect,
    color: Color,
    font: usize,
    size: f32,
    bold: bool,
) -> f32 {
    let weight = if bold { WEIGHT_BOLD } else { WEIGHT_NORMAL };
    let style = r
        .text_style(FONTS[font], size, weight, Align::Leading)
        .and_then(TextStyle::untrimmed)
        .and_then(TextStyle::wrapped);
    let Ok(style) = style else { return at.h };
    let w = at.w.round().max(8.0);
    let h = match r.layout(&utf16(&t.text), &style, Some(w)) {
        Ok(l) => l.size().1.max(size * 1.2).ceil(),
        Err(_) => at.h,
    };
    if let Ok(mut i) = r.raster(w as u32, h as u32) {
        let all = i.area();
        let text = utf16(&t.text);
        if let Ok(l) = r.layout(&text, &style, Some(w)) {
            i.draw(all, |c| {
                c.clear(Color::TRANSPARENT);
                c.text_layout(&l, 0.0, 0.0, color);
            });
        }
        t.raster = Some(i);
    }
    t.style = Some(style);
    h
}

/// The line that says a button is the one that is on.
fn mark(ui: &mut Ui<'_, '_>, r: Rect) {
    let at = Rect::new(r.x + r.w / 2.0 - 7.0, r.bottom() - 3.5, 14.0, 2.5);
    ui.c.fill_round_rect(at, 1.2, ACCENT);
}

fn slider(ui: &mut Ui<'_, '_>, r: Rect, t: f32, id: Id) {
    let y = r.y + r.h / 2.0;
    let x = r.x + r.w * t.clamp(0.0, 1.0);
    let white = |a| Color::rgba(255, 255, 255, a);
    ui.c.fill_round_rect(Rect::new(r.x, y - 1.5, r.w, 3.0), 1.5, white(0.16));
    ui.c.fill_round_rect(Rect::new(r.x, y - 1.5, x - r.x, 3.0), 1.5, ACCENT);
    let k = if ui.hot(id) { 7.0 } else { 6.0 };
    ui.c.fill_ellipse(x, y, k, k, white(0.95));
    ui.hit(r.inset(-8.0, 0.0), id);
}

/// One of a few choices, as a round button and its words.
fn radio(ui: &mut Ui<'_, '_>, r: Rect, label: &str, on: bool, id: Id) {
    let st = ui.st;
    ui.hit(r, id);
    let (cx, cy) = (r.x + 9.0, r.y + 15.0);
    if on {
        ui.c.fill_ellipse(cx, cy, 9.0, 9.0, ACCENT);
        ui.c.fill_ellipse(cx, cy, 4.0, 4.0, TEXT);
    } else {
        let a = if ui.hot(id) { 0.6 } else { 0.35 };
        ui.c.stroke_ellipse(cx, cy, 8.5, 8.5, Color::rgba(255, 255, 255, a), 1.0);
    }
    let t = Rect::new(r.x + 28.0, r.y, r.w - 28.0, r.h);
    ui.text(label, &st.body, t, TEXT);
}

fn check(ui: &mut Ui<'_, '_>, r: Rect, label: &str, on: bool, id: Id) {
    let st = ui.st;
    ui.hit(r, id);
    let b = Rect::new(r.x, r.y + 6.0, 18.0, 18.0);
    if on {
        ui.c.fill_round_rect(b, 5.0, ACCENT);
        ui.glyph('\u{E73E}', &st.glyph_small, b, TEXT);
    } else {
        let a = if ui.hot(id) { 0.6 } else { 0.35 };
        ui.c.stroke_round_rect(b.inset(0.5, 0.5), 4.5, Color::rgba(255, 255, 255, a), 1.0);
    }
    let t = Rect::new(r.x + 28.0, r.y, r.w - 28.0, r.h);
    ui.text(label, &st.body, t, TEXT);
}

/// A dashed outline that shows on light and on dark.
fn ants(ui: &mut Ui<'_, '_>, r: Rect) {
    let v = [
        (r.x, r.y),
        (r.right(), r.y),
        (r.right(), r.bottom()),
        (r.x, r.bottom()),
    ];
    ants_along(ui, &v, true);
}

/// The same along any line: a free-form selection's.
fn ants_along(ui: &mut Ui<'_, '_>, v: &[(f32, f32)], closed: bool) {
    if v.len() < 2 {
        return;
    }
    let pen = Pen {
        width: 1.0,
        closed,
        ..Pen::default()
    };
    ui.c.stroke(v, Color::rgba(255, 255, 255, 0.9), pen);
    let dash = Pen {
        dash: Some((4.0, 4.0)),
        ..pen
    };
    ui.c.stroke(v, Color::rgba(20, 110, 230, 1.0), dash);
}

/// The rectangle around a free-form selection, faint, for its grips.
fn frame(ui: &mut Ui<'_, '_>, r: Rect) {
    let c = Color::rgba(20, 110, 230, 0.45);
    ui.c.stroke_round_rect(r.inset(-0.5, -0.5), 0.0, c, 1.0);
}

fn eight(r: Rect) -> [(f32, f32); 8] {
    let (mx, my) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    [
        (r.x, r.y),
        (mx, r.y),
        (r.right(), r.y),
        (r.right(), my),
        (r.right(), r.bottom()),
        (mx, r.bottom()),
        (r.x, r.bottom()),
        (r.x, my),
    ]
}

fn grip(ui: &mut Ui<'_, '_>, x: f32, y: f32, id: Id) {
    let r = Rect::new(x - 4.0, y - 4.0, 8.0, 8.0);
    ui.c.fill_round_rect(r, 4.0, Color::rgba(255, 255, 255, 1.0));
    ui.c.stroke_round_rect(r.inset(0.5, 0.5), 3.5, Color::rgba(20, 110, 230, 1.0), 1.0);
    ui.hit(r.inset(-3.0, -3.0), id);
}

impl App for Paint {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let (w, h) = ui.size();
        let top = TITLE_H + RIBBON_H;
        let area = Rect::new(0.0, top, w, (h - top - STATUS_H).max(40.0));
        if area != self.area {
            self.area = area;
            if self.fit {
                self.zoom_fit();
            }
            self.keep_pan();
        }
        self.draw_sheet(ui);
        self.draw_title(ui);
        self.draw_ribbon(ui);
        self.draw_status(ui);
        self.draw_over(ui);
        if let Some(then) = &self.ask {
            let no = match then {
                Then::Close => "Don't save",
                _ => "Go on without",
            };
            let title = format!("Save \"{}\"?", self.name());
            ui.ask(
                &title,
                "The picture has changes that are not saved.",
                &[
                    ("Cancel", (ASK, 2), Kind::Normal),
                    (no, (ASK, 1), Kind::Normal),
                    ("Save", (ASK, 0), Kind::Primary),
                ],
            );
        }
    }

    /// Tab goes through the ribbon's tools, shapes and colors and the zoom's buttons, as
    /// in Windows 11's Paint; not while a card is open or text typed, which have their own.
    fn tabs(&self) -> bool {
        let typing = matches!(
            &self.float,
            Some(Float {
                kind: What::Text(_),
                ..
            })
        );
        matches!(self.over, Over::None) && !typing
    }

    /// Not the picture, its grips and the sliders: Enter would draw or drag there.
    fn stops(&self, id: Id) -> bool {
        !matches!(id, SHEET | SIZER | ZOOM | CARD | SV | HUE | (GRIP, _))
    }

    fn cursor(&self, x: f32, y: f32, over: Option<Id>) -> Cursor {
        let pan = matches!(self.drag, Drag::Pan(..)) || self.space;
        let way = |g: (u8, u8)| match g {
            (2, _) => Cursor::Vertical,
            (_, 2) => Cursor::Horizontal,
            (a, b) if a == b => Cursor::Falling,
            _ => Cursor::Rising,
        };
        match (self.drag, over) {
            _ if pan => Cursor::Move,
            (Drag::Grip(g), _) => way(g),
            (_, Some((GRIP, i))) => match i {
                100 => Cursor::Horizontal,
                101 => Cursor::Vertical,
                102 => Cursor::Falling,
                _ if i >= 200 => [
                    Cursor::Falling,
                    Cursor::Vertical,
                    Cursor::Rising,
                    Cursor::Horizontal,
                ][(i - 200) % 4],
                _ => self
                    .float
                    .as_ref()
                    .and_then(|f| f.grips().get(i).map(|g| way(g.1)))
                    .unwrap_or_default(),
            },
            (_, Some(SHEET)) => {
                if let Some(f) = self.float.as_ref().filter(|f| !f.unfinished()) {
                    let at = self.window_rect(f.rect());
                    if at.inset(-5.0, -5.0).contains(x, y) {
                        let text = matches!(f.kind, What::Text(_));
                        return if text && at.inset(5.0, 5.0).contains(x, y) {
                            Cursor::Text
                        } else {
                            Cursor::Move
                        };
                    }
                }
                let inside = self.hole().is_none()
                    && self.sel.is_some_and(|s| {
                        let (a, b) = self.to_picture(x, y);
                        (s.left..s.right).contains(&(a as i32))
                            && (s.top..s.bottom).contains(&(b as i32))
                    });
                match self.tool {
                    Tool::Select if inside => Cursor::Move,
                    Tool::Text => Cursor::Text,
                    _ => Cursor::Cross,
                }
            }
            (_, Some(SV | HUE)) => Cursor::Cross,
            (_, Some(HEX | (FIELD, _))) => Cursor::Text,
            _ => Cursor::Arrow,
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        if let Some(w) = cx.win {
            self.dip = 96.0 / w.dpi() as f32;
        }
        match ev {
            Ev::Start => {
                self.draft = self.dir.as_deref().and_then(|d| Draft::new(d, "png"));
                if let Some(p) = self.opening.take() {
                    self.open(cx, p);
                } else if let Some(d) = &self.draft {
                    let most = (MAX_SIDE, MAX_SIDE);
                    let read = |p: &Path| cx.r.decode_photo(&p.to_string_lossy(), most, 0).ok();
                    let left = d.take(read);
                    if let Some(i) = left.and_then(|p| cx.r.raster_from(&p.pixels).ok()) {
                        // Windows went off before it was saved.
                        self.fresh(i, None);
                        (self.saved, self.recovered) = (None, true);
                        self.drafted = Some(self.img.changes());
                    }
                }
                self.retitle(cx);
            }
            Ev::Timer(T_KEEP) => {
                if self.stroke.is_some() {
                    return false; // in the middle of it
                }
                self.keep_draft(cx, false);
                return false;
            }
            Ev::End => {
                // Windows goes; when it was closed, there is nothing left to keep.
                self.settle(cx.r);
                match self.dirty() {
                    true => self.keep_draft(cx, true),
                    false => self.forget(),
                }
                return false;
            }
            Ev::Ready => self.ready(cx),
            Ev::Picked(c) => self.command(cx, c),
            Ev::Dropped(files) => {
                // One far away is not looked at here: a share that is gone keeps whoever looks
                // waiting. Reading it says.
                let near = |p: &PathBuf| crow_win32::files::is_on_fixed_drive(&p.to_string_lossy());
                if let Some(p) = files.into_iter().find(|p| !near(p) || p.is_file()) {
                    self.first_save(cx, Then::Open(p));
                }
            }
            Ev::Timer(T_SPRAY) => {
                if self.stroke.is_none() {
                    cx.stop(T_SPRAY);
                    return false;
                }
                self.ink(Some(0));
            }
            Ev::Timer(T_NOTE) => {
                cx.stop(T_NOTE);
                self.note = None;
            }
            Ev::Down {
                x,
                y,
                id,
                button,
                clicks,
            } => {
                if self.ask.is_some() {
                    return id.is_none_or(|i| i.0 != ASK);
                }
                // A click elsewhere closes the color card.
                let on_card = matches!(id, Some(CARD | SV | HUE | HEX | EDIT));
                let on_colors = matches!(id, Some((PALETTE | COLOR, _)));
                if matches!(self.over, Over::Colors(..)) && !on_card && !on_colors {
                    self.over = Over::None;
                }
                match id {
                    Some(SHEET) => self.press(cx, x, y, button, clicks),
                    Some((GRIP, i)) if button == Button::Left => match i {
                        100..=102 => self.drag = Drag::Sheet(i != 101, i != 100),
                        _ => {
                            if i >= 200 {
                                self.lift(cx.r);
                            }
                            if let Some(f) = &self.float
                                && let Some(g) = f.grips().get(i % 100)
                            {
                                self.drag = Drag::Grip(g.1);
                            }
                        }
                    },
                    Some(SIZER) => {
                        self.drag = Drag::Sizer;
                        self.moved(cx, x, y);
                    }
                    Some(ZOOM) => {
                        self.drag = Drag::Zoom;
                        self.moved(cx, x, y);
                    }
                    Some(i @ (SV | HUE)) => {
                        self.drag = if i == SV { Drag::Sv } else { Drag::Hue };
                        self.focus = 0;
                        self.mix(x, y, cx.r);
                    }
                    Some(HEX) => {
                        self.focus = 1;
                        self.drag = Drag::Field;
                        if let Over::Colors(.., f) = &mut self.over {
                            f.press(x, clicks, cx);
                        }
                    }
                    Some((FIELD, i)) => {
                        self.focus = i;
                        self.drag = Drag::Field;
                        if let Some(f) = self.over.resize_field(i) {
                            f.press(x, clicks, cx);
                        }
                    }
                    Some((PALETTE, i)) => {
                        let (r, g, b) = COLORS[i];
                        let to = match button {
                            Button::Right => 1 - self.color_on,
                            _ => self.color_on,
                        };
                        self.set_color(cx.r, to, Color::rgba(r, g, b, 1.0));
                    }
                    Some(FILE) => self.file_menu(cx),
                    Some(SCRIM | CARD) => {}
                    _ => return false,
                }
            }
            Ev::Move { x, y } => return self.moved(cx, x, y),
            Ev::Up { .. } => {
                let was = self.drag;
                self.release(cx);
                return was != Drag::None;
            }
            Ev::Leave => {
                self.pointer = None;
                self.release(cx);
            }
            Ev::Click(id) => self.click(cx, id),
            Ev::Wheel {
                x,
                y,
                notches,
                across,
            } => {
                let ribbon = (TITLE_H..TITLE_H + RIBBON_H).contains(&y);
                if ribbon && cx.size.0 < RIBBON_W {
                    self.ribbon -= notches * 80.0;
                } else if cx.mods.ctrl {
                    self.zoom_step(notches > 0.0, Some((x, y)));
                } else if across || cx.mods.shift {
                    self.pan.0 -= notches * 60.0;
                    self.keep_pan();
                } else {
                    let page = cx.size.1 - TITLE_H - RIBBON_H - 40.0;
                    self.pan.1 -= crow_win32::wheel::by(notches, 60.0, page);
                    self.keep_pan();
                }
            }
            Ev::Key(vk) => return self.key(cx, vk),
            Ev::Char(c) => self.char(cx, c),
            Ev::Focus(false) => {
                self.space = false;
                return false;
            }
            Ev::KeyUp(vk) => {
                if vk != 0x20 || !self.space {
                    return false;
                }
                self.space = false;
            }
            Ev::Hidden => {
                self.img.release();
                self.small = None;
                return false;
            }
            Ev::Close => {
                if self.dirty() && !self.blank() {
                    self.ask = Some(Then::Close);
                    return true;
                }
                return false;
            }
            _ => return false,
        }
        true
    }
}

impl Paint {
    /// Nothing worth saving was ever there.
    fn blank(&self) -> bool {
        self.path.is_none() && self.undo.is_empty() && self.float.is_none() && !self.recovered
    }
}

fn snapshot(out: &str, file: Option<&String>) -> crow_win32::Result<()> {
    let r = Renderer::new()?;
    let mut p = Paint::new(&r, file.map(PathBuf::from))?;
    app::snapshot(out, SIZE, &r, &mut p, |d| {
        d.tell(Ev::Start);
        let _ = d.draw();
        let demo = std::env::var("CROWSHELL_SNAPSHOT_DEMO").unwrap_or_default();
        if demo.is_empty() {
            return;
        }
        let wave = |x0: f32, y: f32| -> Vec<(f32, f32)> {
            (0..40)
                .map(|i| (x0 + i as f32 * 8.0, y + (i as f32 * 0.45).sin() * 26.0))
                .collect()
        };
        let o = (d.app.area.x + 130.0, d.app.area.y + 60.0);
        for (i, t) in [
            Tool::Pencil,
            Tool::Brush,
            Tool::Pen,
            Tool::Marker,
            Tool::Eraser,
        ]
        .into_iter()
        .enumerate()
        {
            d.app.tool = t;
            let (cr, cg, cb) = COLORS[3 + i];
            d.app.colors[0] = Color::rgba(cr, cg, cb, 1.0);
            let y = if t == Tool::Eraser {
                o.1 + 135.0
            } else {
                o.1 + 20.0 + i as f32 * 62.0
            };
            d.drag(&wave(o.0 + 20.0, y));
        }
        for (i, s) in Shape::ALL.into_iter().enumerate() {
            d.app.tool = Tool::Shape;
            d.app.shape = s;
            d.app.filled = i % 2 == 0;
            let (x, y) = (
                o.0 + 420.0 + (i % 4) as f32 * 110.0,
                o.1 + 10.0 + (i / 4) as f32 * 92.0,
            );
            let a = [(x, y), (x + 40.0, y + 40.0), (x + 90.0, y + 72.0)];
            d.drag(&a);
            match s {
                Shape::Curve => {
                    let (a, b) = ((x + 10.0, y + 120.0), (x + 80.0, y - 40.0));
                    d.drag(&[a, a]);
                    d.drag(&[b, b]);
                }
                Shape::Polygon => {
                    for p in [(x + 20.0, y + 72.0), (x + 60.0, y + 20.0), (x, y)] {
                        d.drag(&[p, p]);
                    }
                }
                _ => {}
            }
        }
        d.app.tool = Tool::Fill;
        d.app.colors[0] = Color::rgba(255, 201, 14, 1.0);
        let at = (o.0 + 420.0 + 45.0 + 220.0, o.1 + 45.0);
        d.drag(&[at, at]);
        d.app.tool = Tool::Text;
        d.app.colors[0] = Color::rgba(63, 72, 204, 1.0);
        let at = (o.0 + 40.0, o.1 + 340.0);
        d.drag(&[at, at]);
        d.type_text("Hello from Paint");
        let _ = d.draw();
        match demo.as_str() {
            "colors" => {
                d.click(EDIT);
            }
            "inverted" => {
                // All but the yellow square, as "Invert selection" leaves it.
                d.app.tool = Tool::Select;
                let at = |x: f32, y: f32| d.app.to_window((x, y));
                let (a, b) = (at(670.0, 45.0), at(780.0, 135.0));
                d.drag(&[a, b]);
                d.tell(Ev::Picked(C_INVERT_SEL));
            }
            "freeform" | "freeform-moved" => {
                // Round the yellow shape and a part of its neighbours, as a hand would.
                d.tell(Ev::Picked(C_FREE_SEL));
                let round: Vec<_> = (0..90)
                    .map(|i| {
                        let a = i as f32 / 90.0 * std::f32::consts::TAU;
                        let k = 1.0 + 0.16 * (3.0 * a).sin() + 0.07 * (7.0 * a).cos();
                        d.app
                            .to_window((720.0 + a.cos() * 95.0 * k, 92.0 + a.sin() * 70.0 * k))
                    })
                    .collect();
                d.drag(&round);
                if demo == "freeform-moved" {
                    let from = d.app.to_window((720.0, 92.0));
                    d.drag(&[from, (from.0 + 60.0, from.1 + 150.0)]);
                }
            }
            "resize" | "resize-percent" => {
                d.tell(Ev::Picked(C_RESIZE));
                if demo == "resize-percent" {
                    let _ = d.draw();
                    d.click((RESIZE, 4));
                }
                // CROWSHELL_SNAPSHOT_TABS=n: Tab pressed so many times.
                let tabs = std::env::var("CROWSHELL_SNAPSHOT_TABS").ok();
                for _ in 0..tabs.and_then(|t| t.parse().ok()).unwrap_or(0) {
                    d.tell(Ev::Key(VK_TAB.0));
                }
            }
            _ => {}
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
    let result = match app::snapshot_arg(&mut args) {
        Some(out) => snapshot(&out, args.first()),
        None => (|| {
            let r = Renderer::new()?;
            let file = args
                .first()
                .map(|a| std::path::absolute(a).unwrap_or_else(|_| PathBuf::from(a)));
            let mut p = Paint::new(&r, file)?;
            p.dir = std::env::var_os("LOCALAPPDATA")
                .map(|d| PathBuf::from(d).join("CrowShell").join("paint"));
            let o = app::Options {
                class: CLASS,
                title: "Paint".into(),
                size: SIZE,
                min: (640.0, 440.0),
                caption: TITLE_H,
                backend: Backend::Software,
            };
            app::run(o, r, p)
        })(),
    };
    // A save that was asked for is written to its end, also after the window was closed.
    while crow_ui::doing::any() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    match result {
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

    fn with(f: impl FnOnce(&mut app::Driver<'_, Paint>)) {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut p = Paint::new(&r, None).unwrap();
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let out = std::env::temp_dir().join(format!("crow-paint-{}-{n}.png", std::process::id()));
        app::snapshot(&out.to_string_lossy(), SIZE, &r, &mut p, f).unwrap();
        let _ = std::fs::remove_file(out);
    }

    /// Where there is no room for the whole ribbon.
    #[test]
    fn a_small_window_has_everything() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut p = Paint::new(&r, None).unwrap();
        let out = std::env::temp_dir().join(format!("crow-paint-small-{}.png", std::process::id()));
        app::snapshot(&out.to_string_lossy(), (640.0, 440.0), &r, &mut p, |d| {
            d.click((TOOL, 3));
            assert_eq!(d.app.tool, Tool::ALL[3].0);
            d.click(EDIT); // not to be seen
            assert!(matches!(d.app.over, Over::None));
            d.click((RIBBON, 1));
            d.click((RIBBON, 1));
            d.click(EDIT);
            assert!(matches!(d.app.over, Over::Colors(..)));
            d.click((RIBBON, 0));
            d.click((RIBBON, 0));
            d.click((TOOL, 0));
            assert_eq!(d.app.tool, Tool::ALL[0].0);
            assert_eq!(d.app.ribbon, 0.0);
        })
        .unwrap();
        let _ = std::fs::remove_file(out);
    }

    /// Windows goes while something is not saved.
    #[test]
    fn pictures_of_late() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut p = Paint::new(&r, None).unwrap();
        assert!(p.of_late().is_empty());
        p.remember(Path::new("nowhere.png")); // there is no place for it
        let dir = std::env::temp_dir().join(format!("crow-paint-late-{}", std::process::id()));
        p.dir = Some(dir.clone());
        for i in 0..12 {
            p.remember(Path::new(&format!(r"C:\{i}.png")));
        }
        p.remember(Path::new(r"c:\5.PNG"));
        let all = p.of_late();
        assert_eq!(all.len(), RECENT);
        assert_eq!(all[..2], [r"c:\5.PNG", r"C:\11.png"].map(PathBuf::from));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_is_not_saved_comes_back() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let dir = std::env::temp_dir().join(format!("crow-paint-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("x.png");
        let out = out.to_string_lossy();
        for round in 0..3 {
            let mut p = Paint::new(&r, None).unwrap();
            p.dir = Some(dir.join("kept"));
            app::snapshot(&out, SIZE, &r, &mut p, |d| {
                d.tell(Ev::Start);
                match round {
                    0 => {
                        assert!(d.app.blank());
                        let a = d.app.area;
                        d.app.tool = Tool::Pencil;
                        d.app.colors[0] = Color::rgba(255, 0, 0, 1.0);
                        let (x, y) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
                        d.drag(&[(x, y), (x + 40.0, y)]);
                        assert!(d.app.dirty() && !d.app.blank());
                        d.tell(Ev::End);
                    }
                    1 => {
                        assert!(d.app.dirty() && !d.app.blank());
                        let p = all(d);
                        let reds = p.data.as_chunks::<4>().0.iter();
                        assert!(reds.filter(|c| c[2] == 255 && c[1] == 0).count() >= 20);
                        assert!(d.tell(Ev::Close));
                        let _ = d.draw();
                        d.click((ASK, 1)); // not wanted
                        d.tell(Ev::End);
                    }
                    _ => assert!(d.app.blank() && !d.app.dirty()),
                }
            })
            .unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn all(d: &app::Driver<'_, Paint>) -> Pixels {
        d.app.img.read(d.app.img.area())
    }

    /// A point of the picture, in the window.
    fn at(d: &app::Driver<'_, Paint>, x: f32, y: f32) -> (f32, f32) {
        d.app.to_window((x + 0.5, y + 0.5))
    }

    fn ctrl(d: &mut app::Driver<'_, Paint>, c: char) {
        d.mods.ctrl = true;
        d.tell(Ev::Key(c as u16));
        d.mods.ctrl = false;
    }

    const BLACK: pixels::Px = [0, 0, 0, 255];

    #[test]
    fn strokes_and_undo() {
        with(|d| {
            let blank = all(d).data;
            for t in [
                Tool::Pencil,
                Tool::Brush,
                Tool::Pen,
                Tool::Marker,
                Tool::Spray,
            ] {
                d.app.tool = t;
                let (a, b) = (at(d, 100.0, 100.0), at(d, 140.0, 120.0));
                d.drag(&[a, (a.0 + 10.0, a.1 + 9.0), b]);
                assert_ne!(all(d).data, blank, "{t:?}");
                assert!(d.app.dirty());
                ctrl(d, 'Z');
                assert_eq!(all(d).data, blank, "{t:?}");
                assert!(!d.app.dirty());
            }
            // A pencil one pixel wide draws whole pixels.
            d.app.tool = Tool::Pencil;
            let (a, b) = (at(d, 10.0, 10.0), at(d, 20.0, 10.0));
            d.drag(&[a, b]);
            let p = all(d);
            assert_eq!(pixels::at(&p, 15, 10), Some(BLACK));
            assert_eq!(pixels::at(&p, 15, 11), Some([255; 4]));
            ctrl(d, 'Z');
            ctrl(d, 'Y');
            assert_eq!(all(d).data, p.data);
        });
    }

    #[test]
    fn a_polygon_and_a_curve() {
        with(|d| {
            d.app.tool = Tool::Shape;
            d.app.shape = Shape::Polygon;
            let p = [(50.0, 50.0), (150.0, 50.0), (150.0, 150.0), (50.0, 150.0)];
            let p = p.map(|p| at(d, p.0, p.1));
            d.drag(&[p[0], p[1]]);
            d.drag(&[p[2], p[2]]);
            d.drag(&[p[3], p[3]]);
            assert!(d.app.float.as_ref().unwrap().unfinished());
            // On the first corner, and it is one that can be moved.
            d.drag(&[p[0], p[0]]);
            let f = d.app.float.as_ref().unwrap();
            assert!(!f.unfinished() && f.points().len() == 4);
            let (a, b) = (at(d, 100.0, 100.0), at(d, 110.0, 100.0));
            d.drag(&[a, b]);
            d.tell(Ev::Key(VK_RETURN.0));
            assert_eq!(pixels::at(&all(d), 60, 100), Some(BLACK));
            assert_eq!(pixels::at(&all(d), 100, 100), Some([255; 4]));
            ctrl(d, 'Z');
            assert_eq!(pixels::at(&all(d), 60, 100), Some([255; 4]));
            // A line from the left to the right, pulled down.
            d.app.shape = Shape::Curve;
            let (a, b) = (at(d, 20.0, 50.0), at(d, 220.0, 50.0));
            d.drag(&[a, b]);
            let c = at(d, 120.0, 150.0);
            d.drag(&[c, c]);
            assert!(d.app.float.as_ref().unwrap().unfinished());
            d.drag(&[c, c]);
            assert!(!d.app.float.as_ref().unwrap().unfinished());
            d.tell(Ev::Key(VK_RETURN.0));
            assert_eq!(pixels::at(&all(d), 120, 125), Some(BLACK));
            // What was begun goes with Esc.
            d.drag(&[a, b]);
            d.tell(Ev::Key(VK_ESCAPE.0));
            assert!(d.app.float.is_none());
        });
    }

    #[test]
    fn shapes_float_until_clicked_away() {
        with(|d| {
            d.app.tool = Tool::Shape;
            d.app.shape = Shape::Rectangle;
            let (a, b) = (at(d, 50.0, 50.0), at(d, 150.0, 120.0));
            d.drag(&[a, b]);
            assert!(d.app.float.is_some());
            assert_eq!(pixels::at(&all(d), 51, 80), Some([255; 4]));
            // Moved, then put down.
            let (a, b) = (at(d, 100.0, 80.0), at(d, 200.0, 80.0));
            d.drag(&[a, b]);
            d.tell(Ev::Key(VK_RETURN.0));
            assert!(d.app.float.is_none());
            assert_eq!(pixels::at(&all(d), 151, 80), Some(BLACK));
            assert_eq!(pixels::at(&all(d), 51, 80), Some([255; 4]));
            // Filled, then taken back step by step.
            d.app.tool = Tool::Fill;
            d.app.colors[0] = Color::rgba(255, 0, 0, 1.0);
            let a = at(d, 200.0, 80.0);
            d.drag(&[a, a]);
            assert_eq!(pixels::at(&all(d), 200, 80), Some([0, 0, 255, 255]));
            assert_eq!(pixels::at(&all(d), 10, 10), Some([255; 4]));
            d.tell(Ev::Picked(C_UNDO));
            assert_eq!(pixels::at(&all(d), 200, 80), Some([255; 4]));
            d.tell(Ev::Picked(C_UNDO));
            assert_eq!(pixels::at(&all(d), 151, 80), Some([255; 4]));
        });
    }

    #[test]
    fn a_selection_is_moved() {
        with(|d| {
            d.app.tool = Tool::Pencil;
            d.app.sizes[0] = 5.0;
            let (a, b) = (at(d, 20.0, 20.0), at(d, 30.0, 20.0));
            d.drag(&[a, b]);
            d.app.tool = Tool::Select;
            let (a, b) = (at(d, 10.0, 10.0), at(d, 60.0, 60.0));
            d.drag(&[a, b]);
            let s = d.app.sel.unwrap();
            assert_eq!((s.left, s.top), (10, 10));
            let (a, b) = (at(d, 45.0, 45.0), at(d, 145.0, 95.0));
            d.drag(&[a, b]);
            assert_eq!(pixels::at(&all(d), 25, 20), Some([255; 4])); // lifted
            d.tell(Ev::Key(VK_RETURN.0));
            assert_eq!(pixels::at(&all(d), 125, 70), Some(BLACK));
            // Lifting and putting down are one step.
            ctrl(d, 'Z');
            assert_eq!(pixels::at(&all(d), 125, 70), Some([255; 4]));
            assert_eq!(pixels::at(&all(d), 25, 20), Some(BLACK));
            ctrl(d, 'Y');
            assert_eq!(pixels::at(&all(d), 125, 70), Some(BLACK));
            assert_eq!(pixels::at(&all(d), 25, 20), Some([255; 4]));
            // Cropping.
            d.app.tool = Tool::Select;
            let (a, b) = (at(d, 100.0, 50.0), at(d, 150.0, 90.0));
            d.drag(&[a, b]);
            d.tell(Ev::Picked(C_CROP));
            assert_eq!(d.app.img.size(), (51, 41));
            d.tell(Ev::Picked(C_ROTATE));
            assert_eq!(d.app.img.size(), (41, 51));
            ctrl(d, 'Z');
            ctrl(d, 'Z');
            assert_eq!(d.app.img.size(), NEW);
            // Esc puts a lifted part back.
            let _ = d.draw();
            d.app.tool = Tool::Select;
            let (a, b) = (at(d, 100.0, 50.0), at(d, 150.0, 90.0));
            d.drag(&[a, b]);
            let (a, b) = (at(d, 125.0, 70.0), at(d, 300.0, 300.0));
            d.drag(&[a, b]);
            assert_eq!(pixels::at(&all(d), 125, 70), Some([255; 4]));
            d.tell(Ev::Key(VK_ESCAPE.0));
            assert_eq!(pixels::at(&all(d), 125, 70), Some(BLACK));
        });
    }

    #[test]
    fn dragging_with_ctrl_leaves_a_copy() {
        with(|d| {
            let r = Renderer::new().unwrap();
            let data = [0, 0, 0, 255].repeat(100);
            let (width, height) = (10, 10);
            let p = Pixels {
                width,
                height,
                data,
            };
            d.app.paste(&r, &p);
            let f = d.app.float.as_mut().unwrap();
            (f.a, f.b) = ((20.0, 20.0), (30.0, 30.0));
            d.mods.ctrl = true;
            let (from, to) = (at(d, 25.0, 25.0), at(d, 85.0, 25.0));
            d.drag(&[from, to]);
            d.mods.ctrl = false;
            d.app.settle(&r);
            let black = |d: &app::Driver<'_, Paint>, x| pixels::at(&all(d), x, 25);
            assert_eq!(black(d, 25), Some([0, 0, 0, 255]));
            assert_eq!(black(d, 85), Some([0, 0, 0, 255]));
            assert_eq!(black(d, 50), Some([255; 4]));
        });
    }

    #[test]
    fn pasting_makes_room() {
        with(|d| {
            let r = Renderer::new().unwrap();
            let p = Pixels {
                width: 1200,
                height: 20,
                data: [9, 9, 9, 255].repeat(1200 * 20),
            };
            d.app.paste(&r, &p);
            d.app.settle(&r);
            assert_eq!(d.app.img.size(), (1200, NEW.1));
            assert_eq!(pixels::at(&all(d), 1199, 5), Some([9, 9, 9, 255]));
            d.app.undo(&r);
            assert_eq!(d.app.img.size(), NEW);
            assert!(!d.app.dirty());
        });
    }

    #[test]
    fn alt_f_opens_the_file_menu() {
        with(|d| {
            d.mods.alt = true;
            let (wanted, menu) = d.tell_asking(Ev::Key(0x46));
            d.mods.alt = false;
            assert!(wanted);
            assert!(menu.is_some_and(|m| m.len() > 5));
            // Other letters with Alt are Windows'.
            d.mods.alt = true;
            assert!(!d.tell(Ev::Key(0x45)));
            d.mods.alt = false;
        });
    }

    #[test]
    fn tab_goes_through_the_ribbon_not_the_picture() {
        with(|d| {
            let _ = d.draw();
            let all = d.stops();
            for id in [FILE, (TOOL, 0), (SHAPE, 0), (COLOR, 1), (PALETTE, 0), EDIT] {
                assert!(all.contains(&id), "{id:?} in {all:?}");
            }
            let passed = |id: &Id| matches!(*id, SHEET | SIZER | ZOOM | (GRIP, _));
            assert!(!all.iter().any(passed), "{all:?}");
            // A card, and text being typed, have Tab to themselves.
            d.tell(Ev::Picked(C_RESIZE));
            let _ = d.draw();
            assert!(d.stops().is_empty());
            d.tell(Ev::Key(VK_ESCAPE.0));
            let _ = d.draw();
            assert!(!d.stops().is_empty());
            d.app.tool = Tool::Text;
            let a = at(d, 40.0, 40.0);
            d.drag(&[a, a]);
            let _ = d.draw();
            assert!(d.stops().is_empty());
        });
    }

    #[test]
    fn the_resize_cards_check_boxes_are_reached_by_tab() {
        with(|d| {
            d.tell(Ev::Picked(C_RESIZE));
            let _ = d.draw();
            let keep = |d: &app::Driver<'_, Paint>| match d.app.over {
                Over::Resize { keep, smooth, .. } => (keep, smooth),
                _ => panic!("the card is gone"),
            };
            // Past the four lines of text to "Keep its proportions": Space turns it off.
            for _ in 0..4 {
                d.tell(Ev::Key(VK_TAB.0));
            }
            assert_eq!(d.app.focus, 4);
            assert!(d.tell(Ev::Key(0x20)));
            d.tell(Ev::Char(' '));
            assert_eq!(keep(d), (false, true));
            // Then "Blend pixels", and round to the width again.
            d.tell(Ev::Key(VK_TAB.0));
            d.tell(Ev::Key(0x20));
            assert_eq!(keep(d), (false, false));
            // Then "By: Percentage / Pixels" at the top, and round to the width again.
            d.tell(Ev::Key(VK_TAB.0));
            assert_eq!(d.app.focus, RESIZE_BY);
            d.tell(Ev::Key(VK_TAB.0));
            assert_eq!(d.app.focus, 0);
            // Shift+Tab goes back through them.
            d.mods.shift = true;
            d.tell(Ev::Key(VK_TAB.0));
            assert_eq!(d.app.focus, RESIZE_BY);
            d.tell(Ev::Key(VK_TAB.0));
            d.mods.shift = false;
            assert_eq!(d.app.focus, 5);
            // The proportions are not kept: the height stays as it was.
            for _ in 0..2 {
                d.tell(Ev::Key(VK_TAB.0));
            }
            d.type_text("500");
            d.tell(Ev::Key(VK_RETURN.0));
            assert_eq!(d.app.img.size(), (500, NEW.1));
        });
    }

    #[test]
    fn a_selection_is_turned_inside_out() {
        with(|d| {
            let _ = d.draw();
            // Nothing is selected: there is nothing to turn.
            d.tell(Ev::Picked(C_INVERT_SEL));
            assert_eq!(d.app.hole(), None);
            d.app.tool = Tool::Select;
            let (a, b) = (at(d, 10.0, 10.0), at(d, 60.0, 60.0));
            d.drag(&[a, b]);
            let part = d.app.sel.unwrap();
            d.tell(Ev::Picked(C_INVERT_SEL));
            assert_eq!(d.app.hole(), Some(part));
            let _ = d.draw();
            // Delete makes all but the part the second color.
            let red = [0, 0, 255, 255];
            d.app.colors[1] = Color::rgba(255, 0, 0, 1.0);
            d.tell(Ev::Key(VK_DELETE.0));
            let p = all(d);
            assert_eq!(pixels::at(&p, 5, 5), Some(red));
            assert_eq!(pixels::at(&p, 900, 500), Some(red));
            assert_eq!(pixels::at(&p, 30, 30), Some([255; 4]));
            assert_eq!(d.app.sel, None);
            // One step to take back.
            ctrl(d, 'Z');
            assert_eq!(pixels::at(&all(d), 5, 5), Some([255; 4]));
            // Inverted colors, around it only; and back the other way round.
            d.app.sel = Some(part);
            d.tell(Ev::Picked(C_INVERT_SEL));
            d.tell(Ev::Picked(C_INVERT));
            assert_eq!(pixels::at(&all(d), 5, 5), Some(BLACK));
            assert_eq!(pixels::at(&all(d), 30, 30), Some([255; 4]));
            d.tell(Ev::Picked(C_INVERT_SEL));
            assert_eq!(d.app.hole(), None);
            assert_eq!(d.app.sel, Some(part));
            d.tell(Ev::Picked(C_INVERT));
            assert_eq!(pixels::at(&all(d), 30, 30), Some(BLACK));
            // A press begins a new selection; turning the picture turns all of it.
            d.tell(Ev::Picked(C_INVERT_SEL));
            let (a, b) = (at(d, 30.0, 30.0), at(d, 40.0, 40.0));
            d.drag(&[a, b]);
            assert_eq!(d.app.hole(), None);
            assert!(d.app.float.is_none());
            d.tell(Ev::Picked(C_INVERT_SEL));
            d.tell(Ev::Picked(C_ROTATE));
            assert_eq!(d.app.img.size(), (NEW.1, NEW.0));
        });
        let mut p = Pixels {
            width: 3,
            height: 2,
            data: vec![0; 24],
        };
        pixels::fill_rect(
            &mut p,
            PxRect {
                left: 1,
                top: -4,
                right: 9,
                bottom: 1,
            },
            [7; 4],
        );
        assert_eq!(pixels::at(&p, 0, 0), Some([0; 4]));
        assert_eq!(pixels::at(&p, 2, 0), Some([7; 4]));
        assert_eq!(pixels::at(&p, 2, 1), Some([0; 4]));
    }

    #[test]
    fn the_picture_is_resized_by_percent() {
        with(|d| {
            d.tell(Ev::Picked(C_RESIZE));
            let _ = d.draw();
            let sizes = |d: &app::Driver<'_, Paint>| match &d.app.over {
                Over::Resize { w, h, percent, .. } => (w.text.clone(), h.text.clone(), *percent),
                _ => panic!("the card is gone"),
            };
            assert_eq!(sizes(d), ("1000".into(), "600".into(), false));
            // Shift+Tab from the width to "By", and the Left arrow: Percentage.
            d.mods.shift = true;
            d.tell(Ev::Key(VK_TAB.0));
            d.mods.shift = false;
            assert_eq!(d.app.focus, RESIZE_BY);
            d.tell(Ev::Key(VK_LEFT.0));
            assert_eq!(sizes(d), ("100".into(), "100".into(), true));
            // Half as wide; the height follows, in percent too.
            d.tell(Ev::Key(VK_TAB.0));
            d.type_text("50");
            assert_eq!(sizes(d), ("50".into(), "50".into(), true));
            let _ = d.draw();
            d.tell(Ev::Key(VK_RETURN.0));
            assert_eq!(d.app.img.size(), (500, 300));
            ctrl(d, 'Z');
            assert_eq!(d.app.img.size(), NEW);
            // Clicked: Percentage, then back to Pixels, with what was typed turned into pixels.
            d.tell(Ev::Picked(C_RESIZE));
            let _ = d.draw();
            d.click((RESIZE, 4));
            d.tell(Ev::Key(VK_TAB.0));
            d.type_text("150");
            d.click((RESIZE, 5));
            assert_eq!(sizes(d), ("1500".into(), "900".into(), false));
            d.tell(Ev::Key(VK_ESCAPE.0));
        });
        // Too large, nothing, or not a number: no size.
        let f = |t: &str| Field::with(t);
        assert_eq!(
            resized_to(&f("10"), &f("200"), true, (101, 3)),
            Some((10, 6))
        );
        assert_eq!(resized_to(&f("0"), &f("50"), true, (100, 100)), None);
        assert_eq!(resized_to(&f("x"), &f("50"), true, (100, 100)), None);
        assert_eq!(resized_to(&f("2000"), &f("1"), true, (10_000, 10)), None);
        assert_eq!(resized_to(&f("1"), &f("1"), true, (10, 10)), Some((1, 1)));
        assert_eq!(rewritten(&f("333"), 1000, true).as_deref(), Some("33"));
        assert_eq!(rewritten(&f("1"), 1000, true).as_deref(), Some("1"));
        assert_eq!(rewritten(&f("50"), 7, false).as_deref(), Some("4"));
        assert_eq!(rewritten(&f(""), 7, false), None);
    }

    #[test]
    fn slanting_replacing_and_seeing_through() {
        with(|d| {
            let r = Renderer::new().unwrap();
            // The whole picture, 45 degrees.
            d.tell(Ev::Picked(C_RESIZE));
            let _ = d.draw();
            for _ in 0..2 {
                d.tell(Ev::Key(VK_TAB.0));
            }
            d.type_text("45");
            d.tell(Ev::Key(VK_RETURN.0));
            assert_eq!(d.app.img.size(), (NEW.0 + NEW.1 - 1, NEW.1));
            ctrl(d, 'Z');
            assert_eq!(d.app.img.size(), NEW);
            // A black dot in white, pasted where the second color (white) can be seen through.
            let mut data = [255u8; 3 * 3 * 4];
            data[16..20].copy_from_slice(&BLACK);
            let p = Pixels {
                width: 3,
                height: 3,
                data: data.to_vec(),
            };
            d.app.colors[0] = Color::rgba(0, 0, 255, 1.0);
            d.tell(Ev::Picked(C_SEE));
            d.app.paste(&r, &p);
            assert_eq!(pixels::at(&d.app.chosen(), 0, 0), Some([0; 4]));
            d.tell(Ev::Picked(C_SEE));
            assert_eq!(pixels::at(&d.app.chosen(), 0, 0), Some([255; 4]));
            d.app.undo(&r);
            // White (the second color) becomes nothing, and blue goes white.
            d.tell(Ev::Picked(C_NOTHING));
            assert_eq!(pixels::at(&all(d), 5, 5), Some([0; 4]));
            ctrl(d, 'Z');
            d.app.colors = [Color::rgba(255, 255, 255, 1.0), Color::rgba(255, 0, 0, 1.0)];
            d.tell(Ev::Picked(C_REPLACE));
            assert_eq!(pixels::at(&all(d), 5, 5), Some([0, 0, 255, 255]));
        });
    }

    #[test]
    fn text_is_drawn() {
        with(|d| {
            d.app.tool = Tool::Text;
            let a = at(d, 40.0, 40.0);
            d.drag(&[a, a]);
            let _ = d.draw();
            d.type_text("Hi");
            d.tell(Ev::Key(VK_RETURN.0));
            d.type_text("there");
            let text = |d: &mut app::Driver<'_, Paint>| d.app.text_box().unwrap().text.clone();
            assert_eq!(text(d), "Hi\nthere");
            // It is edited as any text is.
            d.mods.shift = true;
            d.tell(Ev::Key(VK_HOME.0));
            d.mods.shift = false;
            d.type_text("you");
            assert_eq!(text(d), "Hi\nyou");
            ctrl(d, 'A');
            d.tell(Ev::Key(VK_DELETE.0));
            assert_eq!(text(d), "");
            ctrl(d, 'Z');
            assert_eq!(text(d), "Hi\nyou");
            d.mods.ctrl = true;
            d.tell(Ev::Key(VK_BACK.0));
            d.mods.ctrl = false;
            assert_eq!(text(d), "Hi\n");
            ctrl(d, 'Z');
            let blank = all(d).data;
            let away = at(d, 600.0, 400.0);
            d.drag(&[away, away]);
            assert!(d.app.float.is_none());
            assert_ne!(all(d).data, blank);
        });
    }

    const RED: pixels::Px = [0, 0, 255, 255];
    const BLUE: pixels::Px = [255, 0, 0, 255];
    const WHITE: pixels::Px = [255; 4];

    /// The picture's part from 0, 0 to 120, 120 is red.
    fn red_square(d: &mut app::Driver<'_, Paint>) {
        let at = PxRect {
            left: 0,
            top: 0,
            right: 120,
            bottom: 120,
        };
        d.app.img.write(at, &RED.repeat(120 * 120));
    }

    /// Goes round the corners with the mouse (in pixels of the picture), a point every two.
    fn lasso(d: &mut app::Driver<'_, Paint>, corners: &[(f32, f32)]) {
        let _ = d.draw(); // where the grips of what was selected before are no more
        let mut v = Vec::new();
        for (i, a) in corners.iter().enumerate() {
            let b = corners[(i + 1) % corners.len()];
            let n = ((b.0 - a.0).abs().max((b.1 - a.1).abs()) / 2.0)
                .ceil()
                .max(1.0) as usize;
            for k in 0..n {
                let t = k as f32 / n as f32;
                v.push(at(d, a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            }
        }
        d.drag(&v);
    }

    /// From the top left corner, along the top and down the left side.
    const TRIANGLE: [(f32, f32); 3] = [(10.0, 10.0), (110.0, 10.0), (10.0, 110.0)];

    #[test]
    fn a_free_form_selection_is_moved_and_taken_back() {
        with(|d| {
            let _ = d.draw();
            red_square(d);
            d.tell(Ev::Picked(C_FREE_SEL));
            assert!(d.app.tool == Tool::Select && d.app.free);
            lasso(d, &TRIANGLE);
            let l = d.app.lasso().expect("selected");
            assert!(l.contains(20, 20) && !l.contains(100, 100));
            assert_eq!(d.app.sel, Some(l.at));
            // Only what is inside goes, and leaves the second color.
            let (a, b) = (at(d, 20.0, 20.0), at(d, 220.0, 20.0));
            d.drag(&[a, b]);
            assert!(d.app.free_float());
            let p = all(d);
            assert_eq!(pixels::at(&p, 20, 20), Some(WHITE));
            assert_eq!(pixels::at(&p, 100, 100), Some(RED));
            d.tell(Ev::Key(VK_RETURN.0));
            let p = all(d);
            assert_eq!(pixels::at(&p, 220, 20), Some(RED));
            // The corner of its rectangle that was outside the shape left nothing.
            assert_eq!(pixels::at(&p, 300, 100), Some(WHITE));
            assert_eq!(pixels::at(&p, 100, 100), Some(RED));
            // Lifting and putting down are one step, back and forth.
            let moved = p.data;
            ctrl(d, 'Z');
            let p = all(d);
            assert_eq!(pixels::at(&p, 20, 20), Some(RED));
            assert_eq!(pixels::at(&p, 220, 20), Some(WHITE));
            ctrl(d, 'Y');
            assert_eq!(all(d).data, moved);
            ctrl(d, 'Z');
            // Esc puts it back where it was.
            lasso(d, &TRIANGLE);
            let (a, b) = (at(d, 20.0, 20.0), at(d, 220.0, 20.0));
            d.drag(&[a, b]);
            d.tell(Ev::Key(VK_ESCAPE.0));
            assert_eq!(pixels::at(&all(d), 20, 20), Some(RED));
            assert!(d.app.float.is_none());
            // Esc while it is drawn: nothing is selected.
            let a = at(d, 10.0, 10.0);
            d.tell(Ev::Down {
                x: a.0,
                y: a.1,
                id: Some(SHEET),
                button: Button::Left,
                clicks: 1,
            });
            let b = at(d, 90.0, 60.0);
            d.tell(Ev::Move { x: b.0, y: b.1 });
            assert_eq!(d.app.drawing.len(), 2);
            d.tell(Ev::Key(VK_ESCAPE.0));
            d.tell(Ev::Up {
                x: b.0,
                y: b.1,
                button: Button::Left,
            });
            assert!(d.app.sel.is_none() && d.app.drawing.is_empty());
            // A click selects nothing.
            d.drag(&[a, a]);
            assert!(d.app.sel.is_none() && d.app.lasso().is_none());
            // Drawn past the picture's edges: along them.
            lasso(
                d,
                &[(60.0, 60.0), (-30.0, 60.0), (-30.0, -30.0), (60.0, -30.0)],
            );
            let l = d.app.lasso().expect("selected");
            assert_eq!((l.at.left, l.at.top), (0, 0));
            assert!(l.contains(0, 0) && l.contains(59, 59) && !l.contains(61, 30));
            assert!(l.points.iter().all(|p| p.0 >= 0.0 && p.1 >= 0.0));
            d.tell(Ev::Key(VK_DELETE.0));
            assert_eq!(pixels::at(&all(d), 0, 0), Some(WHITE));
            assert!(d.app.lasso.is_none());
            ctrl(d, 'Z');
            assert_eq!(pixels::at(&all(d), 0, 0), Some(RED));
        });
    }

    #[test]
    fn what_is_done_to_a_free_form_selection() {
        with(|d| {
            let _ = d.draw();
            red_square(d);
            d.tell(Ev::Picked(C_FREE_SEL));
            let original = all(d).data;
            d.app.colors[1] = Color::rgba(0, 0, 255, 1.0);
            // Delete: the shape becomes the second color, the rest of its rectangle stays.
            lasso(d, &TRIANGLE);
            d.tell(Ev::Key(VK_DELETE.0));
            let p = all(d);
            assert_eq!(pixels::at(&p, 20, 20), Some(BLUE));
            assert_eq!(pixels::at(&p, 100, 100), Some(RED));
            ctrl(d, 'Z');
            assert_eq!(all(d).data, original);
            // Invert colors: inside only.
            lasso(d, &TRIANGLE);
            d.tell(Ev::Picked(C_INVERT));
            let p = all(d);
            assert_eq!(pixels::at(&p, 20, 20), Some([255, 255, 0, 255]));
            assert_eq!(pixels::at(&p, 100, 100), Some(RED));
            ctrl(d, 'Z');
            assert_eq!(all(d).data, original);
            // What is copied or cropped: its rectangle, the second color around the shape.
            lasso(d, &TRIANGLE);
            let c = d.app.chosen();
            let s = d.app.sel.unwrap();
            assert_eq!((c.width, c.height), (s.width() as u32, s.height() as u32));
            assert_eq!(pixels::at(&c, 2, 2), Some(RED));
            let corner = (c.width as i32 - 2, c.height as i32 - 2);
            assert_eq!(pixels::at(&c, corner.0, corner.1), Some(BLUE));
            d.tell(Ev::Picked(C_CROP));
            assert_eq!(d.app.img.size(), (c.width, c.height));
            assert_eq!(pixels::at(&all(d), corner.0, corner.1), Some(BLUE));
            ctrl(d, 'Z');
            assert_eq!(all(d).data, original);
            // Mirrored, the outline with it: the shape's corner is at the right now.
            lasso(d, &TRIANGLE);
            d.tell(Ev::Picked(C_TURN + 3));
            let f = d.app.float.as_ref().unwrap();
            let What::Pixels {
                outline: Some(o), ..
            } = &f.kind
            else {
                panic!("not free-form");
            };
            assert!(o[0].0 > 0.9 && o[0].1 < 0.1, "{:?}", o[0]);
            d.tell(Ev::Key(VK_RETURN.0));
            let p = all(d);
            assert_eq!(pixels::at(&p, 100, 15), Some(RED));
            assert_eq!(pixels::at(&p, 15, 100), Some(BLUE)); // where it was
            ctrl(d, 'Z');
            assert_eq!(all(d).data, original);
            // Inside out: all but the shape.
            lasso(d, &TRIANGLE);
            let s = d.app.sel;
            d.tell(Ev::Picked(C_INVERT_SEL));
            assert_eq!(d.app.hole(), s);
            d.tell(Ev::Key(VK_DELETE.0));
            let p = all(d);
            assert_eq!(pixels::at(&p, 20, 20), Some(RED));
            assert_eq!(pixels::at(&p, 100, 100), Some(BLUE));
            assert_eq!(pixels::at(&p, 500, 300), Some(BLUE));
            ctrl(d, 'Z');
            assert_eq!(all(d).data, original);
            // A free-form selection that floats is turned inside out where it was put down.
            lasso(d, &TRIANGLE);
            let (a, b) = (at(d, 20.0, 20.0), at(d, 320.0, 220.0));
            d.drag(&[a, b]);
            d.tell(Ev::Picked(C_INVERT_SEL));
            let l = d.app.lasso().expect("still free-form");
            assert!(l.contains(320, 220) && !l.contains(400, 300));
            assert_eq!(d.app.hole(), Some(l.at));
            ctrl(d, 'Z');
            assert_eq!(all(d).data, original);
            // See-through: the second color inside it shows what is below too.
            d.app.colors[1] = Color::rgba(255, 0, 0, 1.0); // red
            d.tell(Ev::Picked(C_SEE));
            lasso(d, &TRIANGLE);
            let (a, b) = (at(d, 20.0, 20.0), at(d, 520.0, 20.0));
            d.drag(&[a, b]);
            d.tell(Ev::Key(VK_RETURN.0));
            assert_eq!(pixels::at(&all(d), 520, 20), Some(WHITE));
            d.tell(Ev::Picked(C_SEE));
            ctrl(d, 'Z');
            assert_eq!(all(d).data, original);
            // Made larger, it keeps its shape.
            d.app.colors[1] = Color::rgba(255, 255, 255, 1.0);
            lasso(d, &TRIANGLE);
            d.tell(Ev::Picked(C_RESIZE));
            let _ = d.draw();
            // Round to the width again, which is then all selected.
            for _ in 0..RESIZE_STOPS {
                d.tell(Ev::Key(VK_TAB.0));
            }
            d.type_text("200");
            d.tell(Ev::Key(VK_RETURN.0));
            assert!(d.app.free_float());
            assert!(d.app.float.as_ref().unwrap().rect().w >= 199.0);
            d.tell(Ev::Key(VK_RETURN.0));
            // Inside the shape made larger, where the picture was white; outside it.
            let p = all(d);
            assert_eq!(pixels::at(&p, 150, 30), Some(RED));
            assert_eq!(pixels::at(&p, 190, 190), Some(WHITE));
            ctrl(d, 'Z');
            assert_eq!(all(d).data, original);
        });
    }

    /// Drawing round a large picture does nothing to its pixels until the mouse is let go,
    /// and moving what was lifted from it does nothing to them either.
    #[test]
    fn a_large_picture_stays_quick() {
        with(|d| {
            let r = Renderer::new().unwrap();
            let p = Pixels {
                width: 4000,
                height: 3000,
                data: [200, 100, 50, 255].repeat(4000 * 3000),
            };
            let img = r.raster_from(&p).unwrap();
            drop(p);
            d.app.fresh(img, None);
            d.app.zoom_fit();
            let _ = d.draw();
            d.tell(Ev::Picked(C_FREE_SEL));
            let o = d.app.to_window((2000.0, 1500.0));
            let round: Vec<_> = (0..2000)
                .map(|i| {
                    let a = i as f32 / 2000.0 * std::f32::consts::TAU * 1.05;
                    (o.0 + a.cos() * 200.0, o.1 + a.sin() * 150.0)
                })
                .collect();
            let (x, y) = round[0];
            let (id, button) = (Some(SHEET), Button::Left);
            d.tell(Ev::Down {
                x,
                y,
                id,
                button,
                clicks: 1,
            });
            let t = std::time::Instant::now();
            for &(x, y) in &round[1..] {
                d.tell(Ev::Move { x, y });
            }
            let moving = t.elapsed();
            let _ = d.draw();
            let t = std::time::Instant::now();
            d.tell(Ev::Up { x, y, button });
            let let_go = t.elapsed();
            let at = d.app.lasso().expect("selected").at;
            assert!(at.width() > 2000 && at.height() > 1500, "{at:?}");
            // A move is a point added: far less than a millisecond, even in a debug build.
            let each = moving / round.len() as u32;
            eprintln!("free-form on 4000 x 3000: {each:?} a move, {let_go:?} to let go");
            assert!(
                each < std::time::Duration::from_millis(2),
                "{each:?} a move"
            );
            // Lifted once, then moved about.
            let (x, y) = o;
            d.tell(Ev::Down {
                x,
                y,
                id,
                button,
                clicks: 1,
            });
            assert!(d.app.free_float());
            let t = std::time::Instant::now();
            for i in 0..500 {
                let k = i as f32;
                d.tell(Ev::Move {
                    x: x + k * 0.3,
                    y: y + k * 0.2,
                });
            }
            let each = t.elapsed() / 500;
            eprintln!("moving it: {each:?} a move");
            assert!(
                each < std::time::Duration::from_millis(2),
                "{each:?} a move"
            );
            d.tell(Ev::Up { x, y, button });
            let _ = d.draw();
        });
    }
}
