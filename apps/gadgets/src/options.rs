//! A gadget's options: what can be set ([`Control`]s, which a gadget lists), and the small
//! window to set it in. The window is on a thread of its own, so that all of it is gone when
//! it closes; it shows the gadget as it will look, and tells the one on the desktop of every
//! change at once.

use std::path::PathBuf;
use std::sync::Mutex;

use crow_render::{Align, Rect, TextStyle, WEIGHT_NORMAL};
use crow_theme::{ACCENT, FAINT, MUTED, TEXT};
use crow_ui::field::{Field, Typed};
use crow_ui::kit::{Cx, Kind as Look, Ui, button, utf16};
use crow_ui::view::{self, Host, View};
use crow_win32::msg::{self, *};
use crow_win32::{Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowOptions, monitor};

use crate::designs;
use crate::gadget::{Gadget, Kind, Kit, white};
use crate::store::Opts;
use crate::style::parse_color;

/// A setting. `key` is its name among the gadget's ([`Opts`]).
#[derive(Clone, Debug)]
pub enum Control {
    Head(&'static str),
    /// One of several values; the first of `(value, name)` that is "" is the usual one.
    Choice {
        key: &'static str,
        label: &'static str,
        list: Vec<(String, String)>,
    },
    /// One of so many that they need a list of their own.
    List {
        key: &'static str,
        label: &'static str,
        list: fn() -> Vec<(String, String)>,
        /// Where the chosen one's name is kept, too.
        name: &'static str,
    },
    Switch {
        key: &'static str,
        label: &'static str,
        usual: bool,
    },
    Slider {
        key: &'static str,
        label: &'static str,
        /// From, to, in steps of.
        range: (f32, f32, f32),
        usual: f32,
        unit: &'static str,
    },
    Color {
        key: &'static str,
        label: &'static str,
        default: &'static str,
        /// What having none is called, if one can.
        none: Option<&'static str>,
    },
    Font {
        key: &'static str,
        label: &'static str,
    },
    Text {
        key: &'static str,
        label: &'static str,
        hint: &'static str,
    },
    /// A picture, or a folder.
    File {
        key: &'static str,
        label: &'static str,
        kinds: &'static [(&'static str, &'static str)],
    },
}

impl Control {
    pub fn choice(
        key: &'static str,
        label: &'static str,
        list: &[(&'static str, &'static str)],
    ) -> Self {
        let own = |(a, b): &(&str, &str)| (a.to_string(), b.to_string());
        Control::Choice {
            key,
            label,
            list: list.iter().map(own).collect(),
        }
    }

    pub fn switch(key: &'static str, label: &'static str, usual: bool) -> Self {
        Control::Switch { key, label, usual }
    }
}

/// The gadget whose options are shown.
pub struct Target {
    /// Its window; none in a snapshot.
    pub win: Option<Win>,
    pub id: u32,
    pub kind: Kind,
    pub opts: Opts,
    pub size: u32,
    pub opacity: u8,
    pub top: bool,
    /// Where it is, in pixels.
    pub body: PxRect,
}

/// Posted to a gadget's window: [`changes`] has news for it.
pub const CHANGED: u32 = WM_APP + 60;
/// Keys of changes that are not the gadget's own.
pub const SIZE: &str = "\u{1}size";
pub const OPACITY: &str = "\u{1}opacity";
pub const TOP: &str = "\u{1}top";

const CLASS: &str = "CrowShell.GadgetOptions";
/// Another gadget's options are wanted.
const NEXT: u32 = WM_APP + 70;
/// A file was chosen.
const CHOSEN: u32 = WM_APP + 71;

/// A setting's new value, or that it has none any more.
type Change = (u32, String, Option<String>);

static WANTED: Mutex<Option<Target>> = Mutex::new(None);
static CHANGES: Mutex<Vec<Change>> = Mutex::new(Vec::new());
static FILES: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());

fn lock<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What was changed for a gadget since it last asked.
pub fn changes(id: u32) -> Vec<(String, Option<String>)> {
    let mut all = lock(&CHANGES);
    let (its, rest) = std::mem::take(&mut *all)
        .into_iter()
        .partition(|(i, ..)| *i == id);
    *all = rest;
    let its: Vec<Change> = its;
    its.into_iter().map(|(_, k, v)| (k, v)).collect()
}

/// Shows a gadget's options.
pub fn open(t: Target) {
    *lock(&WANTED) = Some(t);
    let ours = Hwnd::find_by_class(CLASS).filter(|h| h.process_id() == Some(std::process::id()));
    if let Some(h) = ours {
        h.post(NEXT, 0, 0);
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("options".into())
        .spawn(|| {
            let _com = crow_win32::com::init_sta();
            if let Err(e) = run() {
                eprintln!("options not shown: {e}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("options not shown: {e}");
    }
}

/// Where a window of `size` goes to be beside a gadget.
fn beside(body: PxRect, (w, h): (i32, i32)) -> (i32, i32) {
    const GAP: i32 = 24;
    let mid = ((body.left + body.right) / 2, (body.top + body.bottom) / 2);
    let Some(m) = monitor::containing(mid.0, mid.1) else {
        return (body.right + GAP, body.top);
    };
    let a = m.work;
    let x = if body.right + GAP + w <= a.right {
        body.right + GAP
    } else if body.left - GAP - w >= a.left {
        body.left - GAP - w
    } else {
        a.right - w - GAP
    };
    let y = (mid.1 - h / 2).min(a.bottom - h - GAP).max(a.top + GAP);
    (x.max(a.left), y)
}

fn run() -> crow_win32::Result<()> {
    let Some(t) = lock(&WANTED).take() else {
        return Ok(());
    };
    let body = t.body;
    let class = WindowClass::register_with(CLASS, true)?;
    let opts = WindowOptions {
        title: "Gadget options".into(),
        kind: Default::default(),
        width_dips: WIDTH,
        height_dips: HEIGHT,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(Host::new(Panel::new(t)?)?))?;
    let w = window.win();
    // First onto its display, which may have another scale.
    for _ in 0..2 {
        if let Some(r) = w.hwnd().rect() {
            let (x, y) = beside(body, (r.width(), r.height()));
            w.set_rect_px(x, y, x + r.width(), y + r.height());
        }
    }
    window.show();
    msg::run_message_loop();
    drop(window);
    Ok(())
}

pub const WIDTH: f32 = 400.0;
pub const HEIGHT: f32 = 660.0;
const PAD: f32 = 20.0;
const PREVIEW: Rect = Rect {
    x: PAD,
    y: 46.0,
    w: WIDTH - 2.0 * PAD,
    h: 150.0,
};
const TOP_Y: f32 = 208.0;
const PALETTE: [&str; 11] = [
    "white", "black", "accent", "#ff5a5f", "#ff9f43", "#ffd166", "#5be49b", "#36d6e7", "#5aa9ff",
    "#a78bfa", "#ff7ac6",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Choice(usize, usize),
    Switch(usize),
    Slide(usize),
    Swatch(usize, usize),
    Text(usize),
    /// Opens the list of fonts, or of something else.
    Open(usize),
    File(usize),
    NoFile(usize),
    /// Of the open list.
    Item(usize),
    Search,
    Back,
    Reset,
}

/// A list that is open: of which control, its entries (value and name), and what is typed.
struct List {
    of: usize,
    all: Vec<(String, String)>,
    fonts: bool,
    query: Field,
    scroll: f32,
}

pub struct Panel {
    t: Target,
    kit: Kit,
    sample: Box<dyn Gadget>,
    controls: Vec<Control>,
    fields: Vec<(usize, Field)>,
    focus: Option<usize>,
    /// Where the sliders are.
    tracks: Vec<(usize, Rect)>,
    sliding: Option<usize>,
    scroll: f32,
    content: f32,
    list: Option<List>,
    win: Option<Win>,
}

fn controls_of(t: &Target, sample: &dyn Gadget) -> Vec<Control> {
    let mut v = Vec::new();
    let list = designs::of_kind(t.kind);
    if list.len() > 1 {
        v.push(Control::Choice {
            key: "design",
            label: "Design",
            list: list
                .iter()
                .map(|d| (d.design.to_string(), d.name().to_string()))
                .collect(),
        });
    }
    v.extend(sample.controls(&t.opts));
    v.push(Control::Head("On the desktop"));
    if !sample.own_buttons() {
        v.push(Control::Slider {
            key: SIZE,
            label: "Size",
            range: (50.0, 300.0, 5.0),
            usual: 100.0,
            unit: " %",
        });
    }
    v.push(Control::Slider {
        key: OPACITY,
        label: "Opacity",
        range: (10.0, 100.0, 5.0),
        usual: 100.0,
        unit: " %",
    });
    v.push(Control::switch(TOP, "Always on top", false));
    v.push(Control::switch("through", "Clicks go through it", false));
    v
}

impl Panel {
    pub fn new(t: Target) -> crow_render::Result<Self> {
        let kit = Kit::new()?;
        let sample = t.kind.sample(&kit, &t.opts);
        let controls = controls_of(&t, &*sample);
        let mut p = Self {
            t,
            kit,
            sample,
            controls,
            fields: Vec::new(),
            focus: None,
            tracks: Vec::new(),
            sliding: None,
            scroll: 0.0,
            content: 0.0,
            list: None,
            win: None,
        };
        p.refill();
        Ok(p)
    }

    /// Makes the text fields.
    fn refill(&mut self) {
        self.fields.clear();
        for (i, c) in self.controls.iter().enumerate() {
            let text = match c {
                Control::Text { key, .. } => self.t.opts.get(key).unwrap_or(""),
                Control::Color { key, .. } => self
                    .t
                    .opts
                    .get(key)
                    .filter(|c| c.starts_with('#'))
                    .unwrap_or(""),
                _ => continue,
            };
            self.fields.push((i, Field::with(text)));
        }
    }

    fn value(&self, key: &str) -> Option<String> {
        match key {
            SIZE => Some(self.t.size.to_string()),
            OPACITY => Some(self.t.opacity.to_string()),
            TOP => Some(if self.t.top { "yes" } else { "no" }.into()),
            k => self.t.opts.get(k).map(String::from),
        }
    }

    /// Changes a setting, here and on the desktop.
    fn set(&mut self, key: &str, value: Option<String>) {
        match (key, &value) {
            (SIZE, Some(v)) => self.t.size = v.parse().unwrap_or(100),
            (OPACITY, Some(v)) => self.t.opacity = v.parse().unwrap_or(100),
            (TOP, Some(v)) => self.t.top = v == "yes",
            (k, Some(v)) => self.t.opts.set(k, v),
            (k, None) => self.t.opts.remove(k),
        }
        lock(&CHANGES).push((self.t.id, key.into(), value));
        if let Some(w) = self.t.win {
            w.post(CHANGED, 0, 0);
        }
        if !key.starts_with('\u{1}') {
            self.sample = self.t.kind.sample(&self.kit, &self.t.opts);
            if key == "design" {
                self.controls = controls_of(&self.t, &*self.sample);
                self.refill();
                self.focus = None;
            }
        }
    }

    fn field(&mut self, i: usize) -> Option<&mut Field> {
        let f = self.fields.iter_mut().find(|(at, _)| *at == i)?;
        Some(&mut f.1)
    }

    /// The text of the field with the caret changed.
    fn typed(&mut self) {
        let Some(i) = self.focus else { return };
        let Some(text) = self.field(i).map(|f| f.text.trim_end().to_string()) else {
            return;
        };
        match self.controls.get(i) {
            Some(Control::Text { key, .. }) => {
                let key = *key;
                self.set(key, (!text.is_empty()).then_some(text));
            }
            Some(Control::Color { key, .. }) => {
                let key = *key;
                let c = format!("#{}", text.trim_start_matches('#').to_lowercase());
                if parse_color(&c).is_some() {
                    self.set(key, Some(c));
                }
            }
            _ => {}
        }
    }

    fn slide(&mut self, x: f32) {
        let Some(i) = self.sliding else { return };
        let track = self.tracks.iter().find(|(at, _)| *at == i).map(|t| t.1);
        let (Some(r), Some(Control::Slider { key, range, .. })) = (track, self.controls.get(i))
        else {
            return;
        };
        let (from, to, step) = *range;
        let key = *key;
        let part = ((x - r.x) / r.w).clamp(0.0, 1.0);
        let v = from + (((to - from) * part) / step).round() * step;
        let text = number(v);
        if self.value(key).as_deref() != Some(&text) {
            self.set(key, Some(text));
        }
    }

    fn open_list(&mut self, i: usize) {
        let (all, fonts) = match self.controls.get(i) {
            Some(Control::Font { .. }) => {
                let mut v: Vec<(String, String)> = self
                    .kit
                    .r
                    .font_families()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(n, _)| (n.clone(), n))
                    .collect();
                v.sort_by_key(|a| a.0.to_lowercase());
                v.insert(0, (String::new(), "As designed".into()));
                (v, true)
            }
            Some(Control::List { list, .. }) => (list(), false),
            _ => return,
        };
        self.focus = None;
        self.list = Some(List {
            of: i,
            all,
            fonts,
            query: Field::default(),
            scroll: 0.0,
        });
    }

    fn choose(&mut self, at: usize) {
        let Some(l) = &self.list else { return };
        let Some((value, name)) = l.all.get(at).cloned() else {
            return;
        };
        let (key, name_key) = match &self.controls[l.of] {
            Control::Font { key, .. } => (*key, ""),
            Control::List { key, name, .. } => (*key, *name),
            _ => return,
        };
        self.set(key, (!value.is_empty()).then_some(value));
        if !name_key.is_empty() {
            self.set(name_key, Some(name));
        }
        if name_key.is_empty() {
            return; // fonts are tried one after the other
        }
        self.list = None;
    }

    fn pick_file(&mut self, i: usize) {
        let (Some(Control::File { key, kinds, .. }), Some(win)) = (self.controls.get(i), self.win)
        else {
            return;
        };
        let (key, kinds) = (key.to_string(), *kinds);
        let spawned = std::thread::Builder::new()
            .name("choose".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                let path = if kinds.is_empty() {
                    crow_win32::files::pick_folder("A folder").map(PathBuf::from)
                } else {
                    let v = crow_win32::pick::open(None, kinds, None, false);
                    v.into_iter().next()
                };
                if let Some(p) = path {
                    lock(&FILES).push((key, p));
                    win.post(CHOSEN, 0, 0);
                }
            });
        if let Err(e) = spawned {
            eprintln!("no file chosen: {e}");
        }
    }

    fn draw_preview(&self, ui: &mut Ui<'_, '_, Id>) {
        let r = PREVIEW;
        ui.clip(r, |ui| {
            let (a, b) = (
                crow_render::Color::rgba(58, 66, 110, 1.0),
                crow_render::Color::rgba(28, 84, 104, 1.0),
            );
            ui.c.fill_round_rects_linear(&[r], 12.0, (r.x, r.y), (r.right(), r.bottom()), a, b);
            let (w, h) = self.sample.size();
            let s = ((r.w - 28.0) / w).min((r.h - 24.0) / h).min(1.0);
            let x = r.x + (r.w - w * s) / 2.0;
            let y = r.y + (r.h - h * s) / 2.0;
            ui.c.set_origin(x, y);
            ui.c.scaled((0.0, 0.0), (s, s), |c| {
                self.sample.draw(c, &self.kit, Default::default())
            });
            ui.c.set_origin(0.0, 0.0);
        });
    }

    fn draw_swatches(&mut self, ui: &mut Ui<'_, '_, Id>, i: usize, y: f32) -> f32 {
        let Some(Control::Color {
            key, default, none, ..
        }) = self.controls.get(i).cloned()
        else {
            return 0.0;
        };
        let now = self.t.opts.get(key).unwrap_or(default).to_string();
        let mut x = PAD;
        let mut one = |ui: &mut Ui<'_, '_, Id>, at: usize, value: &str| {
            let (cx, cy, r) = (x + 10.0, y + 13.0, 9.0);
            let chosen = value == now;
            if chosen {
                ui.c.stroke_ellipse(cx, cy, 11.5, 11.5, ACCENT, 2.0);
            } else if ui.hot(Id::Swatch(i, at)) {
                ui.c.stroke_ellipse(cx, cy, 11.5, 11.5, white(0.35), 1.5);
            }
            match parse_color(value) {
                Some(c) => {
                    ui.c.fill_ellipse(cx, cy, r, r, c);
                    ui.c.stroke_ellipse(cx, cy, r - 0.5, r - 0.5, white(0.22), 1.0);
                }
                None => {
                    ui.c.stroke_ellipse(cx, cy, r - 0.5, r - 0.5, white(0.4), 1.0);
                    ui.c.line((cx - 6.0, cy + 6.0), (cx + 6.0, cy - 6.0), white(0.5), 1.0);
                }
            }
            ui.hit(Rect::new(x - 1.0, y, 22.0, 26.0), Id::Swatch(i, at));
            x += 24.0;
        };
        if none.is_some() {
            one(ui, usize::MAX, "");
        }
        for (at, c) in PALETTE.iter().enumerate() {
            one(ui, at, c);
        }
        let focused = self.focus == Some(i);
        let room = Rect::new(x + 4.0, y - 1.0, WIDTH - PAD - x - 4.0, 28.0);
        if let Some(f) = self.field(i) {
            f.draw(ui, room, Id::Text(i), focused, None, "#rrggbb");
        }
        30.0
    }

    fn draw_controls(&mut self, ui: &mut Ui<'_, '_, Id>, area: Rect) {
        let body = |r: &crow_render::Renderer, s: &str, st: &TextStyle| r.measure(&utf16(s), st);
        let mut y = area.y + 8.0 - self.scroll;
        let start = y;
        self.tracks.clear();
        let wide = WIDTH - 2.0 * PAD;
        for i in 0..self.controls.len() {
            let label_at = |y: f32| Rect::new(PAD, y, wide, 22.0);
            match self.controls[i].clone() {
                Control::Head(s) => {
                    y += 8.0;
                    ui.text(s, &ui.st.strong, label_at(y), TEXT);
                    y += 28.0;
                }
                Control::Choice { key, label, list } => {
                    ui.text(label, &ui.st.body, label_at(y), MUTED);
                    y += 25.0;
                    let now = self.value(key).unwrap_or_default();
                    let known = list.iter().any(|(v, _)| *v == now);
                    let mut x = PAD;
                    for (at, (v, name)) in list.iter().enumerate() {
                        let on = *v == now || (!known && at == 0);
                        let b = button(
                            None,
                            name.as_str(),
                            Id::Choice(i, at),
                            if on { Look::On } else { Look::Normal },
                        );
                        let w = body(ui.r, name, &ui.st.button) + 22.0;
                        if x + w > PAD + wide {
                            x = PAD;
                            y += 34.0;
                        }
                        ui.button(Rect::new(x, y, w, 28.0), &b);
                        x += w + 6.0;
                    }
                    y += 38.0;
                }
                Control::Switch { key, label, usual } => {
                    let on = self.value(key).map_or(usual, |v| v == "yes");
                    ui.text(label, &ui.st.body, label_at(y + 2.0), TEXT);
                    let r = Rect::new(PAD + wide - 38.0, y + 3.0, 38.0, 20.0);
                    let back = if on { ACCENT } else { white(0.16) };
                    ui.c.fill_round_rect(r, 10.0, back);
                    let x = if on { r.right() - 10.0 } else { r.x + 10.0 };
                    ui.c.fill_ellipse(x, r.y + 10.0, 7.0, 7.0, white(1.0));
                    ui.hit(Rect::new(PAD, y, wide, 26.0), Id::Switch(i));
                    y += 34.0;
                }
                Control::Slider {
                    key,
                    label,
                    range: (from, to, _),
                    usual,
                    unit,
                } => {
                    let v = self
                        .value(key)
                        .and_then(|v| v.parse::<f32>().ok())
                        .unwrap_or(usual);
                    ui.text(label, &ui.st.body, label_at(y + 2.0), TEXT);
                    let said = format!("{}{unit}", number(v));
                    ui.text(&said, &ui.st.small_r, label_at(y + 2.0), MUTED);
                    let r = Rect::new(PAD + 130.0, y + 2.0, wide - 190.0, 22.0);
                    let part = ((v - from) / (to - from)).clamp(0.0, 1.0);
                    let line = Rect::new(r.x, r.y + 9.0, r.w, 4.0);
                    ui.bar(line, part, ACCENT);
                    let x = r.x + r.w * part;
                    let big = ui.hot(Id::Slide(i)) || self.sliding == Some(i);
                    let k = if big { 8.5 } else { 7.5 };
                    ui.c.fill_ellipse(x, r.y + 11.0, k, k, white(1.0));
                    ui.hit(
                        Rect::new(r.x - 8.0, r.y - 3.0, r.w + 16.0, 28.0),
                        Id::Slide(i),
                    );
                    self.tracks.push((i, r));
                    y += 34.0;
                }
                Control::Color { label, .. } => {
                    ui.text(label, &ui.st.body, label_at(y), MUTED);
                    y += 24.0;
                    y += self.draw_swatches(ui, i, y) + 6.0;
                }
                Control::Font { key, label } | Control::List { key, label, .. } => {
                    let now = match &self.controls[i] {
                        Control::List { name, .. } => self.value(name),
                        _ => self.value(key),
                    };
                    let now = now.unwrap_or_else(|| "As designed".into());
                    ui.text(label, &ui.st.body, label_at(y + 4.0), TEXT);
                    let r = Rect::new(PAD + 130.0, y, wide - 130.0, 30.0);
                    let b = button(None, "", Id::Open(i), Look::Normal);
                    ui.button(r, &b);
                    let at = Rect::new(r.x + 12.0, r.y, r.w - 40.0, r.h);
                    ui.text(&now, &ui.st.body, at, TEXT);
                    let arrow = Rect::new(r.right() - 28.0, r.y, 20.0, r.h);
                    ui.glyph('\u{E76C}', &ui.st.glyph_small, arrow, MUTED);
                    y += 40.0;
                }
                Control::Text { label, hint, .. } => {
                    ui.text(label, &ui.st.body, label_at(y), MUTED);
                    y += 24.0;
                    let focused = self.focus == Some(i);
                    let r = Rect::new(PAD, y, wide, 32.0);
                    if let Some(f) = self.field(i) {
                        f.draw(ui, r, Id::Text(i), focused, None, hint);
                    }
                    y += 42.0;
                }
                Control::File { key, label, .. } => {
                    ui.text(label, &ui.st.body, label_at(y + 4.0), TEXT);
                    let now = self.value(key);
                    let name = now
                        .as_deref()
                        .and_then(|p| std::path::Path::new(p).file_name())
                        .map_or("None".to_string(), |n| n.to_string_lossy().into_owned());
                    let mut list = vec![button(None, "Choose", Id::File(i), Look::Normal)];
                    if now.is_some() {
                        list.insert(0, button(None, "None", Id::NoFile(i), Look::Quiet));
                    }
                    let x = ui.buttons_right(PAD + wide, y, 30.0, &list);
                    let at = Rect::new(PAD + 90.0, y, (x - PAD - 100.0).max(10.0), 30.0);
                    ui.text(&name, &ui.st.small, at, MUTED);
                    y += 40.0;
                }
            }
        }
        self.content = y - start + 16.0;
    }

    /// The entries of the open list that match, by their place.
    fn listed(&self) -> Vec<usize> {
        let Some(l) = &self.list else {
            return Vec::new();
        };
        let q = l.query.text.trim().to_lowercase();
        (0..l.all.len())
            .filter(|i| q.is_empty() || l.all[*i].1.to_lowercase().contains(&q))
            .collect()
    }

    fn list_area(size: (f32, f32)) -> Rect {
        Rect::new(0.0, TOP_Y + 46.0, size.0, size.1 - TOP_Y - 46.0)
    }

    fn draw_list(&mut self, ui: &mut Ui<'_, '_, Id>) {
        let size = ui.size();
        let rows = self.listed();
        let area = Self::list_area(size);
        const ROW: f32 = 34.0;
        let back = button(Some('\u{E72B}'), "", Id::Back, Look::Quiet);
        ui.button(Rect::new(PAD - 6.0, TOP_Y + 6.0, 34.0, 32.0), &back);
        let chosen = self.list.as_ref().and_then(|l| match &self.controls[l.of] {
            Control::Font { key, .. } | Control::List { key, .. } => {
                Some(self.value(key).unwrap_or_default())
            }
            _ => None,
        });
        let Some(l) = &mut self.list else { return };
        let r = Rect::new(PAD + 34.0, TOP_Y + 6.0, size.0 - 2.0 * PAD - 34.0, 32.0);
        l.query
            .draw(ui, r, Id::Search, true, Some('\u{E721}'), "Search");
        let content = rows.len() as f32 * ROW + 12.0;
        l.scroll = l.scroll.clamp(0.0, (content - area.h).max(0.0));
        let (fonts, scroll) = (l.fonts, l.scroll);
        let all = &l.all;
        ui.clip(area, |ui| {
            for (at, i) in rows.iter().enumerate() {
                let r = Rect::new(
                    PAD - 8.0,
                    area.y + at as f32 * ROW - scroll,
                    size.0 - 2.0 * PAD + 16.0,
                    ROW - 2.0,
                );
                if r.bottom() < area.y || r.y > area.bottom() {
                    continue;
                }
                let (value, name) = &all[*i];
                if Some(value) == chosen.as_ref() {
                    ui.c.fill_round_rect(r, 8.0, ACCENT.with_alpha(0.28));
                } else if ui.hot(Id::Item(*i)) {
                    ui.c.fill_round_rect(r, 8.0, white(0.08));
                }
                let inside = Rect::new(r.x + 12.0, r.y, r.w - 24.0, r.h);
                let own = (fonts && !value.is_empty())
                    .then(|| ui.r.text_style(value, 15.0, WEIGHT_NORMAL, Align::Leading));
                match own {
                    Some(Ok(st)) => ui.text(name, &st, inside, TEXT),
                    _ => ui.text(name, &ui.st.body, inside, TEXT),
                }
                ui.hit(r, Id::Item(*i));
            }
        });
        ui.scrollbar(area, scroll, content);
    }

    fn show(&mut self, t: Target) {
        let win = self.win;
        match Panel::new(t) {
            Ok(p) => *self = Panel { win, ..p },
            Err(e) => eprintln!("options: {e}"),
        }
    }
}

/// "12", "0.5".
fn number(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl View for Panel {
    type Id = Id;

    fn start(&mut self, cx: &Cx<'_>) {
        self.win = cx.win;
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_, Id>) {
        let (w, h) = ui.size();
        let title = designs::find(self.t.kind, self.t.opts.get("design"))
            .map_or(self.t.kind.name(), |d| d.name());
        ui.text(
            title,
            &ui.st.heading,
            Rect::new(PAD, 0.0, w - 180.0, 44.0),
            TEXT,
        );
        self.draw_preview(ui);
        if self.list.is_some() {
            return self.draw_list(ui);
        }
        let foot = 52.0;
        let area = Rect::new(0.0, TOP_Y, w, h - TOP_Y - foot);
        self.scroll = self.scroll.clamp(0.0, (self.content - area.h).max(0.0));
        ui.clip(area, |ui| self.draw_controls(ui, area));
        ui.scrollbar(area, self.scroll, self.content);
        ui.c.fill_rect(Rect::new(0.0, h - foot, w, 1.0), white(0.08));
        let reset = button(None, "Reset", Id::Reset, Look::Quiet);
        ui.buttons_left(PAD - 8.0, h - foot + 11.0, 30.0, &[reset]);
        let at = Rect::new(w - PAD - 200.0, h - foot + 11.0, 200.0, 30.0);
        ui.text("Changes show at once", &ui.st.small_r, at, FAINT);
    }

    fn press(&mut self, id: Option<Id>, double: bool, cx: &Cx<'_>) {
        self.focus = None;
        match id {
            Some(Id::Slide(i)) => {
                self.sliding = Some(i);
                self.slide(cx.at.0);
            }
            Some(Id::Text(i)) => {
                self.focus = Some(i);
                if let Some(f) = self.field(i) {
                    f.press(cx, double);
                }
            }
            Some(Id::Search) => {
                if let Some(l) = &mut self.list {
                    l.query.press(cx, double);
                }
            }
            _ => {}
        }
    }

    fn drag(&mut self, cx: &Cx<'_>) {
        self.slide(cx.at.0);
        if let Some(i) = self.focus
            && let Some(f) = self.field(i)
        {
            f.click(cx, true);
        }
    }

    fn release(&mut self, _cx: &Cx<'_>) {
        self.sliding = None;
    }

    fn click(&mut self, id: Id, _cx: &Cx<'_>) {
        match id {
            Id::Choice(i, at) => {
                if let Some(Control::Choice { key, list, .. }) = self.controls.get(i) {
                    let (key, v) = (*key, list[at].0.clone());
                    self.set(key, (!v.is_empty()).then_some(v));
                }
            }
            Id::Switch(i) => {
                if let Some(Control::Switch { key, usual, .. }) = self.controls.get(i) {
                    let key = *key;
                    let on = self.value(key).map_or(*usual, |v| v == "yes");
                    self.set(key, Some(if on { "no" } else { "yes" }.into()));
                }
            }
            Id::Swatch(i, at) => {
                if let Some(Control::Color { key, .. }) = self.controls.get(i) {
                    let key = *key;
                    let c = PALETTE.get(at).map(|c| c.to_string());
                    if let Some(f) = self.field(i) {
                        f.set(c.as_deref().filter(|c| c.starts_with('#')).unwrap_or(""));
                    }
                    self.set(key, c);
                }
            }
            Id::Open(i) => self.open_list(i),
            Id::Item(at) => self.choose(at),
            Id::Back => self.list = None,
            Id::File(i) => self.pick_file(i),
            Id::NoFile(i) => {
                if let Some(Control::File { key, .. }) = self.controls.get(i) {
                    let key = *key;
                    self.set(key, None);
                }
            }
            Id::Reset => {
                // What it says stays; how it looks goes back.
                let keep = [
                    "design", "text", "name", "path", "items", "date", "zone", "city",
                ];
                let usual = designs::find(self.t.kind, self.t.opts.get("design"));
                let keys: Vec<String> = self.t.opts.keys().map(String::from).collect();
                for k in keys {
                    let designed = usual.and_then(|d| d.opts.iter().find(|o| o.0 == k));
                    match designed {
                        Some((_, v)) => self.set(&k, Some(v.to_string())),
                        None if keep.iter().any(|p| k.starts_with(p)) => {}
                        None => self.set(&k, None),
                    }
                }
                self.refill();
            }
            Id::Slide(_) | Id::Text(_) | Id::Search => {}
        }
    }

    fn wheel(&mut self, notches: f32, cx: &Cx<'_>) {
        let page = cx.size.1 - 120.0;
        match &mut self.list {
            Some(l) => l.scroll -= crow_win32::wheel::by(notches, 68.0, page),
            None => self.scroll -= crow_win32::wheel::by(notches, 60.0, page),
        }
    }

    /// Not a slider: a press puts it where the pointer is. Nor the items of a list, which
    /// are many.
    fn stops(&self, id: Id) -> bool {
        !matches!(id, Id::Slide(_) | Id::Item(_))
    }

    fn tabbed(&mut self, id: Id, _cx: &Cx<'_>) -> bool {
        self.focus = None;
        match id {
            Id::Text(i) => {
                self.focus = Some(i);
                if let Some(f) = self.field(i) {
                    f.select_all();
                }
                true
            }
            Id::Search => self.list.is_some(),
            _ => false,
        }
    }

    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool {
        if vk == VK_ESCAPE.0 {
            if self.list.take().is_some() {
                return true;
            }
            if self.focus.take().is_none()
                && let Some(w) = cx.win
            {
                w.close();
            }
            return true;
        }
        if let Some(l) = &mut self.list {
            return l.query.key(vk, ctrl, shift) != Typed::No;
        }
        let Some(i) = self.focus else { return false };
        let typed = self.field(i).map(|f| f.key(vk, ctrl, shift));
        if typed == Some(Typed::Changed) {
            self.typed();
        }
        typed.is_some_and(|t| t != Typed::No)
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) {
        if let Some(l) = &mut self.list {
            l.query.char(c, cx.win);
            return;
        }
        let Some(i) = self.focus else { return };
        let win = cx.win;
        if self.field(i).map(|f| f.char(c, win)) == Some(Typed::Changed) {
            self.typed();
        }
    }

    fn message(&mut self, m: &Msg, cx: &Cx<'_>) -> Option<isize> {
        let win = cx.win?;
        match m.id {
            NEXT => {
                let t = lock(&WANTED).take()?;
                let body = t.body;
                self.show(t);
                if let Some(r) = win.hwnd().rect() {
                    let (x, y) = beside(body, (r.width(), r.height()));
                    win.set_rect_px(x, y, x + r.width(), y + r.height());
                }
                win.hwnd().activate();
            }
            CHOSEN => {
                let all = std::mem::take(&mut *lock(&FILES));
                for (key, path) in all {
                    self.set(&key, Some(path.to_string_lossy().into_owned()));
                }
            }
            _ => return None,
        }
        win.invalidate();
        Some(0)
    }
}

/// Draws the options of a gadget into a file. `CROWSHELL_SNAPSHOT_SCROLL`: scrolled so far;
/// `CROWSHELL_SNAPSHOT_LIST`: with the list of the control of that number.
pub fn snapshot(path: &str, kind: Kind, opts: Opts) -> crow_win32::Result<()> {
    let t = Target {
        win: None,
        id: 0,
        kind,
        opts,
        size: 100,
        opacity: 100,
        top: false,
        body: PxRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
    };
    let mut p = Panel::new(t)?;
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok());
    p.scroll = env("CROWSHELL_SNAPSHOT_SCROLL").unwrap_or(0.0);
    p.content = 10_000.0;
    if let Some(i) = env("CROWSHELL_SNAPSHOT_LIST") {
        p.open_list(i as usize);
    }
    view::snapshot(path, (WIDTH, HEIGHT), p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short() {
        assert_eq!(number(100.0), "100");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(-2.25), "-2.25");
    }

    /// Clicks in the panel change the gadget, here and on the desktop.
    #[test]
    fn clicks_change_settings() {
        let r = crow_render::Renderer::new().unwrap();
        let st = crow_ui::kit::Styles::new(&r).unwrap();
        let mut cx = Cx {
            win: None,
            r: &r,
            st: &st,
            at: (0.0, 0.0),
            size: (WIDTH, HEIGHT),
        };
        let mut p = Panel::new(Target {
            win: None,
            id: 950,
            kind: Kind::Time,
            opts: Opts::default(),
            size: 100,
            opacity: 100,
            top: false,
            body: PxRect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
        })
        .unwrap();
        let find = |p: &Panel, k: &str| {
            p.controls.iter().position(|c| match c {
                Control::Choice { key, .. }
                | Control::Switch { key, .. }
                | Control::Slider { key, .. }
                | Control::Color { key, .. } => *key == k,
                _ => false,
            })
        };
        let i = find(&p, "seconds").unwrap();
        p.click(Id::Switch(i), &cx);
        assert_eq!(p.t.opts.get("seconds"), Some("yes"));
        let i = find(&p, "color").unwrap();
        p.click(Id::Swatch(i, 3), &cx);
        assert_eq!(p.t.opts.get("color"), Some(PALETTE[3]));
        let i = find(&p, SIZE).unwrap();
        p.tracks = vec![(i, Rect::new(100.0, 0.0, 100.0, 20.0))];
        cx.at = (150.0, 5.0);
        p.press(Some(Id::Slide(i)), false, &cx);
        assert_eq!(p.t.size, 175);
        p.release(&cx);
        // Another design has other settings.
        let neon = designs::of_kind(Kind::Time)
            .iter()
            .position(|d| d.design == "neon")
            .unwrap();
        p.click(Id::Choice(0, neon), &cx);
        assert_eq!(p.t.opts.get("design"), Some("neon"));
        assert!(find(&p, "seconds").is_none());
        p.click(Id::Reset, &cx);
        assert_eq!(p.t.opts.get("color"), None);
        assert_eq!(p.t.opts.get("design"), Some("neon"));
        let told: Vec<String> = changes(950).into_iter().map(|c| c.0).collect();
        assert!(told.contains(&"seconds".to_string()) && told.contains(&SIZE.to_string()));
    }

    #[test]
    fn changes_go_to_their_gadget() {
        lock(&CHANGES).extend([
            (901, "a".to_string(), Some("1".to_string())),
            (902, "b".to_string(), None),
            (901, "c".to_string(), None),
        ]);
        let its: Vec<String> = changes(901).into_iter().map(|c| c.0).collect();
        assert_eq!(its, ["a", "c"]);
        assert!(changes(901).is_empty());
        assert_eq!(changes(902).len(), 1);
    }
}
